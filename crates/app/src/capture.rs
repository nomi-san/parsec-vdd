//! A display's picture as Windows hands it over, by desktop duplication: each
//! change as a texture on the GPU the display is on, and the pointer, which
//! Windows draws over the picture and not into it, beside it.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11ShaderResourceView,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_NOT_CURRENTLY_AVAILABLE,
    DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1,
    IDXGIOutput1, IDXGIOutput5, IDXGIOutput6, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::{Interface, Result};

use crate::wide::wide;

/// How long a display has to hand over its first picture: it comes within
/// tens of milliseconds, on a still display too.
const FIRST_PICTURE: Duration = Duration::from_secs(2);
/// How often a display with HDR on is asked again how it lights its picture:
/// Settings' SDR brightness moves it, and nothing says so.
const LIGHT_CHECK: Duration = Duration::from_secs(2);

/// A display's output and the GPU Windows lists it under, the only one that
/// can duplicate it.
#[derive(Clone)]
pub struct Output {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput1,
    /// The GPU, by its LUID.
    pub gpu: i64,
    /// `\\.\DISPLAYn`.
    device_name: String,
}

impl Output {
    /// The output named `device_name`, as in `\\.\DISPLAY3`, while it's part
    /// of the desktop.
    pub fn find(device_name: &str) -> Option<Self> {
        let name = wide(device_name);
        // SAFETY: plain COM calls on live objects; a list's end is an error.
        unsafe {
            // A factory lists what was there when it was made.
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for adapter in (0..).map_while(|at| factory.EnumAdapters1(at).ok()) {
                for output in (0..).map_while(|at| adapter.EnumOutputs(at).ok()) {
                    let Ok(desc) = output.GetDesc() else {
                        continue;
                    };
                    if desc.AttachedToDesktop.as_bool() && desc.DeviceName.starts_with(&name) {
                        let gpu = adapter.GetDesc1().ok()?.AdapterLuid;
                        return Some(Self {
                            output: output.cast().ok()?,
                            adapter,
                            gpu: (i64::from(gpu.HighPart) << 32) | i64::from(gpu.LowPart),
                            device_name: device_name.to_string(),
                        });
                    }
                }
            }
        }
        None
    }

    /// How the display lights a picture composed for HDR or wide colour.
    fn light(&self) -> Light {
        let white = vdd_core::display::sdr_white(&self.device_name).unwrap_or(1.0);
        // SAFETY: plain queries of a live output.
        let desc = unsafe {
            self.output
                .cast::<IDXGIOutput6>()
                .and_then(|six| six.GetDesc1())
        };
        // Nothing is brighter than SDR white but with HDR on.
        let peak = match desc {
            Ok(desc)
                if desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
                    && desc.MaxLuminance > 0.0 =>
            {
                desc.MaxLuminance / 80.0
            }
            _ => white,
        };
        Light { white, peak }
    }
}

/// How a display lights a picture composed for HDR or wide colour, in
/// scRGB's units, 80 nits: the white of SDR content, and the brightest it
/// shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    pub white: f32,
    pub peak: f32,
}

/// The last picture a display handed over.
pub struct Picture {
    texture: ID3D11Texture2D,
    pub view: ID3D11ShaderResourceView,
    /// The display's size, upright.
    pub width: u32,
    pub height: u32,
    /// The display's quarter turns: the picture comes as the panel has it.
    pub turn: i32,
    format: DXGI_FORMAT,
    /// A picture in scRGB, linear, to tone-map: a display with HDR or wide
    /// colour on. None for eight-bit sRGB.
    pub light: Option<Light>,
}

impl Picture {
    fn new(
        device: &ID3D11Device,
        panel: (u32, u32),
        format: DXGI_FORMAT,
        turn: i32,
    ) -> Result<Self> {
        let texture = texture(device, panel, format, None)?;
        let (width, height) = if turn % 2 == 1 {
            (panel.1, panel.0)
        } else {
            panel
        };
        Ok(Self {
            view: view(device, &texture)?,
            texture,
            width,
            height,
            turn,
            format,
            light: None,
        })
    }

    /// One with these pixels, for tests.
    #[cfg(test)]
    pub fn from_bgra(device: &ID3D11Device, panel: (u32, u32), turn: i32, bgra: &[u8]) -> Self {
        let mut picture = Self::new(device, panel, DXGI_FORMAT_B8G8R8A8_UNORM, turn).unwrap();
        picture.texture = texture(device, panel, DXGI_FORMAT_B8G8R8A8_UNORM, Some(bgra)).unwrap();
        picture.view = view(device, &picture.texture).unwrap();
        picture
    }

    /// One in scRGB with these RGBA pixels, upright, for tests.
    #[cfg(test)]
    pub fn from_scrgb(device: &ID3D11Device, size: (u32, u32), light: Light, rgba: &[f32]) -> Self {
        let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let bytes: Vec<u8> = rgba.iter().flat_map(|value| value.to_ne_bytes()).collect();
        let mut picture = Self::new(device, size, format, 0).unwrap();
        picture.texture = texture(device, size, format, Some(&bytes)).unwrap();
        picture.view = view(device, &picture.texture).unwrap();
        picture.light = Some(light);
        picture
    }
}

/// The pointer, as the display's last picture has it.
#[derive(Default)]
pub struct Pointer {
    /// Over this display, and not in the picture already: Windows draws it
    /// into the picture itself while a window is dragged.
    pub shown: bool,
    /// Its picture's corner on the display, upright.
    pub corner: (i32, i32),
    pub shape: Option<Shape>,
}

/// A pointer's picture.
pub struct Shape {
    pub view: ID3D11ShaderResourceView,
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
}

impl Shape {
    pub fn new(device: &ID3D11Device, pixels: &Pixels) -> Result<Self> {
        let size = (pixels.width, pixels.height);
        let texture = texture(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, Some(&pixels.bgra))?;
        Ok(Self {
            view: view(device, &texture)?,
            kind: pixels.kind,
            width: pixels.width,
            height: pixels.height,
        })
    }
}

/// How a pointer's pixels go over the display's, numbered as the shader has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Blended, the colour already multiplied by the alpha.
    Colour = 1,
    /// In the display's place where the alpha is 0, else inverting it.
    Masked = 2,
}

/// A pointer's pixels, rows of BGRA with nothing between them.
#[derive(Debug, PartialEq, Eq)]
pub struct Pixels {
    pub kind: Kind,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Pixels {
    /// From the shape Windows hands over; none when it's shorter than it says.
    fn read(info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, bytes: &[u8]) -> Option<Self> {
        let (width, pitch) = (info.Width as usize, info.Pitch as usize);
        let mut height = info.Height as usize;
        let mut bgra = Vec::with_capacity(width * height * 4);
        let kind = if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
            // Two masks of one bit a pixel, one above the other: where the
            // display shows through, then white or, there, inverting.
            height /= 2;
            let bit = |row: usize, x: usize| {
                let byte = bytes.get(row * pitch + x / 8)?;
                Some(if byte & (0x80 >> (x % 8)) != 0 {
                    0xFF
                } else {
                    0
                })
            };
            for y in 0..height {
                for x in 0..width {
                    let colour = bit(height + y, x)?;
                    bgra.extend([colour, colour, colour, bit(y, x)?]);
                }
            }
            Kind::Masked
        } else {
            for y in 0..height {
                bgra.extend_from_slice(bytes.get(y * pitch..y * pitch + width * 4)?);
            }
            if info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
                Kind::Colour
            } else {
                Kind::Masked
            }
        };
        (width > 0 && height > 0).then_some(Self {
            kind,
            width: width as u32,
            height: height as u32,
            bgra,
        })
    }
}

/// A display as it's being watched, on its own GPU's device.
pub struct Screen {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// The GPU, by its LUID.
    pub gpu: i64,
    duplication: Option<IDXGIOutputDuplication>,
    /// Kept while the display can't be watched, as behind an elevation prompt.
    pub picture: Option<Picture>,
    pub pointer: Pointer,
    /// This duplication handed over a picture.
    fresh: bool,
    /// Where a pointer's shape is read into.
    bytes: Vec<u8>,
    /// The output watched, and how it lit a picture in scRGB when last asked.
    watched: Option<(Output, Light, Instant)>,
}

impl Screen {
    pub fn open(output: &Output) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: a live adapter; the out parameters take the new device and
        // context.
        unsafe {
            D3D11CreateDevice(
                &output.adapter.cast::<IDXGIAdapter>()?,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[
                    D3D_FEATURE_LEVEL_11_0,
                    D3D_FEATURE_LEVEL_10_1,
                    D3D_FEATURE_LEVEL_10_0,
                ]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        Ok(Self {
            device: some(device)?,
            context: some(context)?,
            gpu: output.gpu,
            duplication: None,
            picture: None,
            pointer: Pointer::default(),
            fresh: false,
            bytes: Vec::new(),
            watched: None,
        })
    }

    /// Start watching. A process may watch a display once at a time.
    pub fn connect(&mut self, output: &Output) -> Result<()> {
        // A display with HDR or wide colour on in scRGB, 16-bit float, which
        // the painter tone-maps; any other in eight-bit BGRA. The older call
        // takes eight bits of everything, an HDR display's highlights cut.
        let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
        // SAFETY: a live output, and a device on its adapter.
        let duplication = unsafe {
            match output.output.cast::<IDXGIOutput5>() {
                Ok(five) => match five.DuplicateOutput1(&self.device, 0, &formats) {
                    Err(error) if error.code() == DXGI_ERROR_UNSUPPORTED => {
                        output.output.DuplicateOutput(&self.device)
                    }
                    other => other,
                },
                Err(_) => output.output.DuplicateOutput(&self.device),
            }
        }?;
        self.duplication = Some(duplication);
        self.watched = Some((output.clone(), output.light(), Instant::now()));
        self.fresh = false;
        // Its first frame says where the pointer is, if it's there.
        self.pointer.shown = false;
        Ok(())
    }

    pub fn is_connected(&self) -> bool {
        self.duplication.is_some()
    }

    /// Stop watching; the last picture stays.
    pub fn disconnect(&mut self) {
        self.duplication = None;
    }

    /// The GPU is gone, to a driver update or a reset, and the device with it.
    pub fn is_lost(&self) -> bool {
        // SAFETY: a plain query of a live device.
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }

    /// Wait up to `timeout` milliseconds for a change, and take it in:
    /// whether anything a viewer sees changed. An error ends the watch.
    pub fn next(&mut self, timeout: u32) -> Result<bool> {
        let Some(duplication) = self.duplication.clone() else {
            return Ok(false);
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: a live duplication with no frame held.
        match unsafe { duplication.AcquireNextFrame(timeout, &mut info, &mut resource) } {
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            other => other?,
        }
        let pointer = self.follow_pointer(&duplication, &info);
        // A frame with no time is about the pointer alone, and its texture
        // isn't the picture.
        let picture = match resource {
            Some(resource) if info.LastPresentTime != 0 => {
                self.keep(&duplication, &resource).map(|()| true)
            }
            _ => Ok(false),
        };
        // Back at once: Windows holds its next picture until then.
        // SAFETY: the frame taken above, its copy queued.
        unsafe { duplication.ReleaseFrame() }?;
        Ok(picture? || pointer)
    }

    /// Wait for the display's picture as it is now, after connecting or not.
    pub fn settle(&mut self) -> std::result::Result<(), String> {
        let until = Instant::now() + FIRST_PICTURE;
        while !self.fresh {
            if Instant::now() > until || !self.is_connected() {
                return Err("the display gave no picture".into());
            }
            self.next(100).map_err(|error| why(&error))?;
        }
        // Then what came since.
        self.next(0).map_err(|error| why(&error))?;
        Ok(())
    }

    /// Copy the picture Windows lent.
    fn keep(
        &mut self,
        duplication: &IDXGIOutputDuplication,
        resource: &IDXGIResource,
    ) -> Result<()> {
        let frame: ID3D11Texture2D = resource.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: live objects; `desc` takes the answer.
        let turn = unsafe {
            frame.GetDesc(&mut desc);
            // Windows numbers the turns from 1; 0 says nothing of one.
            (duplication.GetDesc().Rotation.0 - 1).max(0)
        };
        let panel = (desc.Width, desc.Height);
        let mut picture = match self.picture.take() {
            Some(kept) if kept.is(panel, turn, desc.Format) => kept,
            _ => Picture::new(&self.device, panel, desc.Format, turn)?,
        };
        // SAFETY: both textures are this device's, of one size and format.
        unsafe { self.context.CopyResource(&picture.texture, &frame) };
        picture.light = (desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT).then(|| self.light());
        self.picture = Some(picture);
        self.fresh = true;
        Ok(())
    }

    /// How the display watched lights a picture in scRGB, asked again when
    /// the answer is old.
    fn light(&mut self) -> Light {
        match &mut self.watched {
            Some((output, light, asked)) => {
                if asked.elapsed() > LIGHT_CHECK {
                    *light = output.light();
                    *asked = Instant::now();
                }
                *light
            }
            None => Light {
                white: 1.0,
                peak: 1.0,
            },
        }
    }

    /// Take in what a frame says of the pointer; whether it shows.
    fn follow_pointer(
        &mut self,
        duplication: &IDXGIOutputDuplication,
        info: &DXGI_OUTDUPL_FRAME_INFO,
    ) -> bool {
        if info.LastMouseUpdateTime == 0 {
            return false;
        }
        let shown = self.pointer.shown;
        self.pointer.shown = info.PointerPosition.Visible.as_bool();
        if self.pointer.shown {
            let corner = info.PointerPosition.Position;
            self.pointer.corner = (corner.x, corner.y);
        }
        // One that can't be read leaves the one before.
        if info.PointerShapeBufferSize > 0
            && let Some(shape) = self.read_shape(duplication, info.PointerShapeBufferSize)
        {
            self.pointer.shape = Some(shape);
        }
        shown || self.pointer.shown
    }

    fn read_shape(&mut self, duplication: &IDXGIOutputDuplication, size: u32) -> Option<Shape> {
        self.bytes.resize(size as usize, 0);
        let mut needed = 0;
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        // SAFETY: the frame that has the shape is held; the buffer is as long
        // as said.
        unsafe {
            duplication.GetFramePointerShape(
                size,
                self.bytes.as_mut_ptr().cast(),
                &mut needed,
                &mut info,
            )
        }
        .ok()?;
        Shape::new(&self.device, &Pixels::read(&info, &self.bytes)?).ok()
    }
}

impl Picture {
    fn is(&self, panel: (u32, u32), turn: i32, format: DXGI_FORMAT) -> bool {
        let size = if turn % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        size == panel && self.turn == turn && self.format == format
    }
}

/// A texture a shader reads: to copy into, or with these pixels, rows of the
/// format's with nothing between them.
fn texture(
    device: &ID3D11Device,
    (width, height): (u32, u32),
    format: DXGI_FORMAT,
    pixels: Option<&[u8]>,
) -> Result<ID3D11Texture2D> {
    // Four bytes a pixel but in 32-bit float, which tests give.
    let pixel = if format == DXGI_FORMAT_R32G32B32A32_FLOAT {
        16
    } else {
        4
    };
    assert!(pixels.is_none_or(|pixels| pixels.len() == (width * height * pixel) as usize));
    let data = pixels.map(|pixels| D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: width * pixel,
        SysMemSlicePitch: 0,
    });
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if data.is_some() {
            D3D11_USAGE_IMMUTABLE
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: a filled-in description, and as many pixels as it says.
    unsafe {
        device.CreateTexture2D(
            &desc,
            data.as_ref().map(std::ptr::from_ref),
            Some(&mut texture),
        )
    }?;
    some(texture)
}

fn view(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
    let mut view = None;
    // SAFETY: a live texture a shader may read.
    unsafe { device.CreateShaderResourceView(texture, None, Some(&mut view)) }?;
    some(view)
}

/// Why a display can't be watched, for a person, with no full stop.
pub fn why(error: &windows::core::Error) -> String {
    match error.code() {
        DXGI_ERROR_NOT_CURRENTLY_AVAILABLE => {
            "other programs are capturing it, as many as Windows allows".into()
        }
        E_ACCESSDENIED => "Windows is showing a secure screen".into(),
        DXGI_ERROR_ACCESS_LOST => "the display is changing".into(),
        code => match error.message().trim_end_matches(['.', ' ']) {
            "" => format!("error 0x{:08X}", code.0),
            text => text.to_string(),
        },
    }
}

/// What a call that succeeded handed over.
fn some<T>(made: Option<T>) -> Result<T> {
    made.ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dxgi::DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR;

    use super::*;

    fn info(kind: i32, width: u32, height: u32, pitch: u32) -> DXGI_OUTDUPL_POINTER_SHAPE_INFO {
        DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: kind as u32,
            Width: width,
            Height: height,
            Pitch: pitch,
            ..Default::default()
        }
    }

    #[test]
    fn reads_a_pointer_of_two_masks() {
        // Ten wide, one high: two bytes a row, the first mask over the second.
        // Black, white, clear, inverting, then clear to the end.
        let info = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0, 10, 2, 2);
        let pixels = Pixels::read(&info, &[0b0011_1111, 0xFF, 0b0101_0000, 0]).unwrap();
        assert_eq!((pixels.width, pixels.height), (10, 1));
        assert_eq!(pixels.kind, Kind::Masked);
        let (black, white) = ([0, 0, 0, 0], [255, 255, 255, 0]);
        let (clear, inverting) = ([0, 0, 0, 255], [255, 255, 255, 255]);
        let mut expected = [black, white, clear, inverting].concat();
        expected.extend(clear.repeat(6));
        assert_eq!(pixels.bgra, expected);
    }

    #[test]
    fn reads_a_colour_pointer_by_its_pitch() {
        // Two pixels a row and four bytes of padding.
        let rows = [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 9, 9, 11, 12, 13, 14, 15, 16, 17, 18, 9, 9, 9, 9,
        ];
        let colour = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0, 2, 2, 12);
        let pixels = Pixels::read(&colour, &rows).unwrap();
        assert_eq!(pixels.kind, Kind::Colour);
        assert_eq!(
            pixels.bgra,
            [1, 2, 3, 4, 5, 6, 7, 8, 11, 12, 13, 14, 15, 16, 17, 18]
        );
        let masked = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0, 2, 2, 12);
        assert_eq!(Pixels::read(&masked, &rows).unwrap().kind, Kind::Masked);
    }

    #[test]
    fn says_why_in_words() {
        let said = |code: windows::core::HRESULT| why(&code.into());
        assert!(said(DXGI_ERROR_NOT_CURRENTLY_AVAILABLE).starts_with("other programs"));
        // Windows' own words, without their full stop.
        let refused = said(windows::Win32::Foundation::E_INVALIDARG);
        assert!(!refused.is_empty() && !refused.ends_with('.'), "{refused}");
        // A code Windows has no words for.
        assert_eq!(
            said(windows::core::HRESULT(0x8BAD_F00D_u32 as i32)),
            "error 0x8BADF00D"
        );
    }

    #[test]
    fn refuses_a_pointer_shorter_than_it_says() {
        let colour = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0, 4, 4, 16);
        assert_eq!(Pixels::read(&colour, &[0; 63]), None);
        let masks = info(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0, 8, 4, 1);
        assert_eq!(Pixels::read(&masks, &[0; 3]), None);
        assert_eq!(Pixels::read(&info(2, 0, 0, 0), &[]), None);
    }
}

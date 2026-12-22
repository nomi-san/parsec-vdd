//! What a reader of the driver's frames goes through, on Windows' software
//! GPU: **the driver's own half runs here**, and the reader is ours in Rust or
//! `core/parsec-idd.h`'s in C, which so keep the same promises.
//!
//! Each scene has a slot of its own, as the driver keeps a slot's section for
//! as long as it runs. The last one's have to take turns ([`LAST_SLOT`]).

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use parsec_idd_proto::control::Channel;
use parsec_idd_proto::frames::{self as page, Monitor, Picture, Pointer, ShapeKind, Snapshot};
use windows::Win32::Foundation::{E_INVALIDARG, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_FENCE_FLAG_SHARED, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11Device5, ID3D11DeviceContext4, ID3D11Fence,
    ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::{IUnknown, Interface, PCWSTR};
use windows_sys::Win32::Foundation::{GENERIC_ALL, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, DuplicateTokenEx, SID_AND_ATTRIBUTES, SecurityImpersonation,
    SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_DUPLICATE, TOKEN_IMPERSONATE,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenImpersonation, TokenIntegrityLevel, WinLowLabelSid,
};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcessToken, SetEvent, SetThreadToken,
    WaitForSingleObject,
};

use super::driver::{self, Meta, Readers, Sharing, Source};
use super::{NoFrames, Waited};

/// A reader, and what the scenes ask of it.
pub(super) trait Reader: Sized + Send + 'static {
    type Taken;

    fn open(channel: &Channel, device: &ID3D11Device) -> Result<Self, NoFrames>;
    /// For a picture, or a change of the pointer.
    fn wait(&mut self, timeout: Duration) -> Waited;
    fn take(&mut self) -> Result<Option<Self::Taken>, NoFrames>;
    /// What it was told of the picture.
    fn picture(taken: &Self::Taken) -> Picture;
    fn is_whole(&mut self, taken: &Self::Taken) -> bool;
    fn copy(&mut self, taken: &Self::Taken, into: &ID3D11Texture2D) -> Result<bool, NoFrames>;
    fn pointer(&mut self) -> Option<Pointer>;
    fn shape(&self, pointer: &Pointer) -> Option<Vec<u8>>;

    // Its insides, for what can't be brought about from outside.

    /// How many of the driver's buffers it has open.
    fn buffers(&self) -> usize;
    /// Put another mutex in place of the driver's.
    fn swap_driver(&mut self, mutex: OwnedHandle) -> OwnedHandle;
    /// Put another view in place of the section's.
    fn swap_page(&mut self, page: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    /// The driver's fence, as it opened it.
    fn fence(&self) -> ID3D11Fence;
    /// The event the GPU's end of work sets.
    fn done_event(&self) -> HANDLE;
}

/// Held by who plays in the last slot, with the monitor numbered 17: the header
/// has more to try than there are slots.
pub(super) static LAST_SLOT: Mutex<()> = Mutex::new(());

pub(super) const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
pub(super) const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
/// Past white, and out of sRGB.
const BRIGHT: [f32; 4] = [12.5, 0.5, -0.25, 1.0];

/// A device on Windows' software GPU.
pub(super) fn warp() -> ID3D11Device {
    let mut device = None;
    // SAFETY: a plain call; the out parameter takes the device.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }
    .unwrap();
    device.unwrap()
}

fn luid(device: &ID3D11Device) -> u64 {
    // SAFETY: plain queries of a live device.
    let luid = unsafe {
        let dxgi: IDXGIDevice = device.cast().unwrap();
        dxgi.GetAdapter().unwrap().GetDesc().unwrap().AdapterLuid
    };
    (u64::from(luid.HighPart.cast_unsigned()) << 32) | u64::from(luid.LowPart)
}

pub(super) fn texture(device: &ID3D11Device, format: DXGI_FORMAT, shared: bool) -> ID3D11Texture2D {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: 8,
        Height: 4,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        // As Windows makes a swapchain's buffers.
        MiscFlags: if shared {
            (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0) as u32
        } else {
            0
        },
    };
    let mut texture = None;
    // SAFETY: a filled-in description.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.unwrap();
    texture.unwrap()
}

/// Windows' side: a swapchain's buffers and what it says of a picture.
pub(super) struct Swapchain {
    device: ID3D11Device,
    buffers: Vec<ID3D11Texture2D>,
    format: DXGI_FORMAT,
    drawn: usize,
    frame: u32,
}

impl Swapchain {
    pub(super) fn new(device: &ID3D11Device, format: DXGI_FORMAT) -> Self {
        Self::of(
            device,
            (0..3).map(|_| texture(device, format, true)).collect(),
        )
    }

    fn of(device: &ID3D11Device, buffers: Vec<ID3D11Texture2D>) -> Self {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a live texture, and room for the answer.
        unsafe { buffers[0].GetDesc(&mut desc) };
        Self {
            device: device.clone(),
            buffers,
            format: desc.Format,
            drawn: 0,
            frame: 0,
        }
    }

    /// Draw the next picture in `colour`, all over the next buffer.
    fn draw(&mut self, colour: [f32; 4]) -> (IUnknown, Meta) {
        let buffer = &self.buffers[self.drawn % self.buffers.len()];
        self.drawn += 1;
        self.frame += 1;
        let mut view: Option<ID3D11RenderTargetView> = None;
        // SAFETY: a live texture of this device's, one to draw on.
        unsafe {
            self.device
                .CreateRenderTargetView(buffer, None, Some(&mut view))
                .unwrap();
            let context = self.device.GetImmediateContext().unwrap();
            context.ClearRenderTargetView(view.as_ref().unwrap(), &colour);
        }
        let hdr = self.format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let taken = driver::counter();
        let meta = Meta {
            taken,
            frame: self.frame,
            due: taken + 1_000,
            colour_space: u32::from(hdr),
            sdr_white: if hdr { 240 } else { 80 },
            hdr10: hdr.then_some([
                35_400, 14_600, 8_500, 39_850, 6_550, 2_300, 15_635, 16_450, 1_000, 50, 900, 400,
            ]),
            ..Default::default()
        };
        (buffer.cast().unwrap(), meta)
    }

    /// Draw the next picture, and have the driver share it.
    pub(super) fn show(&mut self, sharing: &mut Sharing, colour: [f32; 4]) -> Meta {
        let (surface, meta) = self.draw(colour);
        sharing.picture(&surface, &meta);
        meta
    }
}

/// The first pixel of `texture`, as its bytes.
fn pixel(device: &ID3D11Device, texture: &ID3D11Texture2D) -> [u8; 8] {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a live texture copied into one the processor may read.
    unsafe {
        texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        device
            .CreateTexture2D(&desc, None, Some(&mut staging))
            .unwrap();
        let staging = staging.unwrap();
        let context = device.GetImmediateContext().unwrap();
        context.CopyResource(&staging, texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .unwrap();
        let bytes = *mapped.pData.cast::<[u8; 8]>();
        context.Unmap(&staging, 0);
        bytes
    }
}

fn halves(bytes: [u8; 8]) -> [u16; 4] {
    std::array::from_fn(|at| u16::from_le_bytes([bytes[2 * at], bytes[2 * at + 1]]))
}

/// The monitor numbered `number`.
pub(super) fn monitor(number: u64) -> Monitor {
    Monitor {
        number,
        os_target_id: 256,
        os_adapter_luid: 9,
    }
}

/// The monitor numbered `number` in `slot`, on `device`.
pub(super) fn source(slot: usize, number: u64, device: &ID3D11Device) -> Source {
    Source {
        slot,
        monitor: number,
        render_luid: luid(device),
        refresh: (120, 1),
    }
}

/// A swapchain's sharing on `device`, any program let in.
pub(super) fn share(source: Source, device: &ID3D11Device) -> Sharing {
    Sharing::new(source, device, || Readers::Users)
}

/// A monitor in `slot`, its frames asked for and read.
fn begin<R: Reader>(slot: usize, number: u64) -> (ID3D11Device, Sharing, ID3D11Device, R) {
    let (theirs, ours) = (warp(), warp());
    let channel = driver::ask(slot, &monitor(number), Readers::Users).unwrap();
    let sharing = share(source(slot, number, &theirs), &theirs);
    let frames = R::open(&channel, &ours).unwrap();
    (theirs, sharing, ours, frames)
}

pub(super) fn pictures_come_as_windows_drew_them<R: Reader>() {
    let (theirs, mut sharing, ours, mut frames) = begin::<R>(0, 1);
    assert_eq!(frames.wait(Duration::ZERO), Waited::Dark);
    assert!(frames.take().unwrap().is_none(), "none yet");
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    let kept = texture(&ours, DXGI_FORMAT_B8G8R8A8_UNORM, false);
    for (at, colour) in [RED, GREEN, RED, GREEN, GREEN, RED].iter().enumerate() {
        let meta = windows.show(&mut sharing, *colour);
        assert_eq!(frames.wait(Duration::ZERO), Waited::Published);
        let taken = frames.take().unwrap().unwrap();
        let picture = R::picture(&taken);
        assert_eq!(picture.sequence, at as u64 + 1);
        assert_eq!(picture.frame, meta.frame);
        assert_eq!((picture.taken, picture.due), (meta.taken, meta.due));
        assert_eq!((picture.width, picture.height), (8, 4));
        assert_eq!((picture.format, picture.colour_space), (87, 0), "BGRA");
        assert_eq!((picture.sdr_white, picture.hdr10), (80, None));
        assert!(frames.copy(&taken, &kept).unwrap(), "whole");
        let [b, g, r, a, ..] = pixel(&ours, &kept);
        let want = colour.map(|part| (part * 255.0) as u8);
        assert_eq!([r, g, b, a], want, "picture {at}");
        assert!(frames.take().unwrap().is_none(), "taken once");
        assert_eq!(frames.wait(Duration::ZERO), Waited::Nothing);
    }
    assert_eq!(frames.buffers(), 3, "each buffer opened once");
}

/// Windows turning HDR on and off under a reader: another format from one
/// picture to the next, its values as drawn.
pub(super) fn hdr_comes_and_goes_from_one_picture_to_the_next<R: Reader>() {
    let (theirs, mut sharing, ours, mut frames) = begin::<R>(1, 2);
    let mut sdr = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    let mut hdr = Swapchain::new(&theirs, DXGI_FORMAT_R16G16B16A16_FLOAT);
    let kept = texture(&ours, DXGI_FORMAT_R16G16B16A16_FLOAT, false);
    for round in 0..6 {
        hdr.frame = sdr.frame;
        let meta = hdr.show(&mut sharing, BRIGHT);
        let taken = frames.take().unwrap().unwrap();
        let picture = R::picture(&taken);
        assert_eq!(
            (picture.format, picture.colour_space),
            (10, 1),
            "scRGB in 16-bit float"
        );
        assert_eq!(picture.sdr_white, 240);
        assert_eq!(picture.hdr10, meta.hdr10);
        assert!(frames.copy(&taken, &kept).unwrap(), "round {round}");
        // 12.5, 0.5, -0.25 and 1 in half floats.
        assert_eq!(
            halves(pixel(&ours, &kept)),
            [0x4a40, 0x3800, 0xb400, 0x3c00]
        );
        sdr.frame = hdr.frame;
        sdr.show(&mut sharing, GREEN);
        let taken = frames.take().unwrap().unwrap();
        let picture = R::picture(&taken);
        assert_eq!((picture.format, picture.colour_space), (87, 0));
        assert_eq!(picture.hdr10, None);
        // A reader that didn't look: Direct3D would copy nothing, in silence.
        let refused = NoFrames::Failed(E_INVALIDARG.into());
        assert_eq!(frames.copy(&taken, &kept), Err(refused));
    }
    // HDR off for good: its buffers are let go, by the reader too.
    for _ in 0..140 {
        sdr.show(&mut sharing, RED);
    }
    frames.take().unwrap().unwrap();
    assert_eq!(frames.buffers(), 3);
}

pub(super) fn a_picture_taken_too_late_is_told<R: Reader>() {
    let (theirs, mut sharing, ours, mut frames) = begin::<R>(2, 3);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    for _ in 0..4 {
        windows.show(&mut sharing, RED);
    }
    let taken = frames.take().unwrap().unwrap();
    assert!(frames.is_whole(&taken));
    windows.show(&mut sharing, GREEN);
    assert!(frames.is_whole(&taken), "one newer, in another buffer");
    windows.show(&mut sharing, GREEN);
    assert!(!frames.is_whole(&taken), "the next goes in its buffer");
    windows.show(&mut sharing, GREEN);
    // Drawn by now, not only asked for.
    pixel(&theirs, &windows.buffers[0]);
    let kept = texture(&ours, DXGI_FORMAT_B8G8R8A8_UNORM, false);
    assert!(!frames.copy(&taken, &kept).unwrap());
    let [_, g, r, ..] = pixel(&ours, &kept);
    assert_eq!((g, r), (255, 0), "written over, as told");
}

/// Into a texture of another size or shape Direct3D copies nothing, in silence:
/// the reader says it.
pub(super) fn a_texture_unlike_the_picture_is_refused<R: Reader>() {
    let _turn = LAST_SLOT.lock();
    let (theirs, mut sharing, ours, mut frames) = begin::<R>(15, 17);
    Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM).show(&mut sharing, RED);
    let taken = frames.take().unwrap().unwrap();
    let alike = texture(&ours, DXGI_FORMAT_B8G8R8A8_UNORM, false);
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a live texture, and room for the answer.
    unsafe { alike.GetDesc(&mut desc) };
    let samples = DXGI_SAMPLE_DESC {
        Count: 4,
        Quality: 0,
    };
    for (what, desc) in [
        ("wider", D3D11_TEXTURE2D_DESC { Width: 9, ..desc }),
        ("higher", D3D11_TEXTURE2D_DESC { Height: 5, ..desc }),
        (
            "two mips",
            D3D11_TEXTURE2D_DESC {
                MipLevels: 2,
                ..desc
            },
        ),
        (
            "an array",
            D3D11_TEXTURE2D_DESC {
                ArraySize: 2,
                ..desc
            },
        ),
        (
            "four samples",
            D3D11_TEXTURE2D_DESC {
                SampleDesc: samples,
                ..desc
            },
        ),
    ] {
        let mut into = None;
        // SAFETY: a filled-in description.
        unsafe { ours.CreateTexture2D(&desc, None, Some(&mut into)) }.unwrap();
        let refused = NoFrames::Failed(E_INVALIDARG.into());
        assert_eq!(frames.copy(&taken, &into.unwrap()), Err(refused), "{what}");
    }
    assert!(frames.copy(&taken, &alike).unwrap(), "the picture's own");
}

pub(super) fn a_still_desktops_picture_is_given_to_who_asks_later<R: Reader>() {
    let (theirs, slot, number) = (warp(), 3, 4);
    let mut sharing = share(source(slot, number, &theirs), &theirs);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    let held = windows.draw(GREEN);
    sharing.picture(&held.0, &held.1);
    sharing.rest(Some(&held));
    let channel = driver::ask(slot, &monitor(number), Readers::Users).unwrap();
    let mut frames = R::open(&channel, &warp()).unwrap();
    assert!(frames.take().unwrap().is_none(), "nobody had asked");
    sharing.rest(Some(&held));
    let taken = frames.take().unwrap().unwrap();
    let picture = R::picture(&taken);
    assert_eq!(picture.taken, held.1.taken, "timed when it came");
    // Windows hands the same picture over once more as the desktop stills.
    let (again, meta) = windows.draw(GREEN);
    let meta = Meta {
        frame: held.1.frame,
        ..meta
    };
    sharing.picture(&again, &meta);
    assert!(frames.take().unwrap().is_none(), "the same picture");
    // One buffer seen before it says little of when the first is written
    // again, so the reader is sent to the latest: the same picture, which it
    // must get, as no other comes.
    assert!(!frames.is_whole(&taken));
    let latest = frames.take().unwrap().unwrap();
    assert_eq!(R::picture(&latest).frame, picture.frame);
    assert!(frames.is_whole(&latest));
    assert!(frames.take().unwrap().is_none());
}

pub(super) fn the_end_of_a_swapchain_and_of_its_monitor_are_told<R: Reader>() {
    let (theirs, mut sharing, _ours, mut frames) = begin::<R>(4, 5);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    windows.show(&mut sharing, RED);
    let taken = frames.take().unwrap().unwrap();
    drop(sharing);
    assert!(!frames.is_whole(&taken), "nothing says it is any more");
    assert_eq!(frames.wait(Duration::ZERO), Waited::Published);
    assert!(frames.take().unwrap().is_none(), "no swapchain, no picture");
    // Not as on a still desktop: the display may be off, its picture old.
    assert_eq!(frames.wait(Duration::from_millis(5)), Waited::Dark);
    // Another of the same monitor's goes on where it left off.
    let mut sharing = share(source(4, 5, &theirs), &theirs);
    windows.show(&mut sharing, GREEN);
    assert!(frames.take().unwrap().is_some());
    drop(sharing);
    // The next monitor in its slot isn't the one asked for, nor its pictures,
    // even where they're there before the reader hears of it.
    let mut sharing = share(source(4, 6, &theirs), &theirs);
    windows.show(&mut sharing, RED);
    assert!(frames.take().unwrap().is_none());
    driver::say(4, &monitor(6));
    assert_eq!(frames.wait(Duration::ZERO), Waited::Gone);
    assert_eq!(frames.take().err(), Some(NoFrames::Gone));
}

pub(super) fn protected_content_is_told<R: Reader>() {
    let (theirs, mut sharing, _ours, mut frames) = begin::<R>(5, 7);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    let (surface, meta) = windows.draw(RED);
    let meta = Meta {
        protected: true,
        ..meta
    };
    sharing.picture(&surface, &meta);
    assert_eq!(frames.take().err(), Some(NoFrames::Protected));
    assert!(frames.take().unwrap().is_none(), "told once");
    assert_eq!(frames.wait(Duration::ZERO), Waited::Nothing);
    windows.show(&mut sharing, GREEN);
    let taken = frames.take().unwrap().unwrap();
    assert_eq!(R::picture(&taken).sequence, 2);
}

/// A GPU whose driver won't have a swapchain's buffers shared: the reader is
/// told, to duplicate the display instead of waiting for what never comes.
pub(super) fn pictures_that_cant_be_shared_are_told<R: Reader>() {
    let (theirs, mut sharing, _ours, mut frames) = begin::<R>(6, 8);
    let closed = (0..3)
        .map(|_| texture(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM, false))
        .collect();
    let mut windows = Swapchain::of(&theirs, closed);
    windows.show(&mut sharing, RED);
    assert_eq!(frames.wait(Duration::ZERO), Waited::Published);
    assert_eq!(frames.take().err(), Some(NoFrames::NotShared));
    assert_eq!(frames.wait(Duration::ZERO), Waited::Nothing, "said once");
    // To one that comes later as well.
    let channel = driver::ask(6, &monitor(8), Readers::Users).unwrap();
    let mut another = R::open(&channel, &warp()).unwrap();
    assert_eq!(another.take().err(), Some(NoFrames::NotShared));
    // The next swapchain's may be.
    drop(sharing);
    assert!(frames.take().unwrap().is_none());
    let mut sharing = share(source(6, 8, &theirs), &theirs);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    windows.show(&mut sharing, GREEN);
    assert!(frames.take().unwrap().is_some());
}

pub(super) fn a_device_on_another_gpu_is_told<R: Reader>() {
    let (theirs, _, _ours, mut frames) = begin::<R>(7, 9);
    let elsewhere = Source {
        render_luid: luid(&theirs) + 1,
        ..source(7, 9, &theirs)
    };
    let mut sharing = share(elsewhere, &theirs);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    windows.show(&mut sharing, RED);
    assert_eq!(frames.take().err(), Some(NoFrames::OtherGpu));
}

pub(super) fn the_pointer_comes_beside_the_pictures<R: Reader>() {
    let (_theirs, mut sharing, _ours, mut frames) = begin::<R>(8, 10);
    let mut pointer = Pointer {
        hardware: true,
        visible: true,
        place: Some((-3, 700)),
        shape: 5,
        kind: Some(ShapeKind::Colour),
        width: 2,
        height: 2,
        pitch: 10,
        hot: (1, 0),
        sdr_white: 240,
        ..Default::default()
    };
    // Not whole words: the last one's rest isn't written.
    let pixels: Vec<u8> = (1..=20).collect();
    sharing.pointer(&pointer, &pixels);
    assert_eq!(frames.wait(Duration::ZERO), Waited::Published);
    let now = frames.pointer().unwrap();
    let said = Pointer {
        published: now.published,
        ..pointer
    };
    assert_eq!(now, said);
    assert_eq!(frames.shape(&now), Some(pixels.clone()));
    assert!(frames.pointer().is_none(), "nothing more said");
    sharing.pointer(&pointer, &pixels);
    assert_ne!(
        frames.wait(Duration::ZERO),
        Waited::Published,
        "nothing new"
    );
    pointer.place = Some((40, 41));
    sharing.pointer(&pointer, &pixels);
    assert_eq!(frames.pointer().unwrap().place, Some((40, 41)));
    // Another shape: the one before can't be had any more.
    pointer.shape = 6;
    pointer.kind = Some(ShapeKind::MaskedColour);
    sharing.pointer(&pointer, &[9; 20]);
    assert_eq!(frames.shape(&now), None);
    let now = frames.pointer().unwrap();
    assert_eq!(now.kind, Some(ShapeKind::MaskedColour));
    assert_eq!(frames.shape(&now), Some(vec![9; 20]));
    // One too large to be told of, which Windows draws itself.
    pointer.visible = false;
    pointer.hardware = false;
    sharing.pointer(&pointer, &[9; 20]);
    let now = frames.pointer().unwrap();
    assert_eq!((now.hardware, now.visible), (false, false));
}

/// A program that has no use for the pointer never takes it. Told of it again
/// and again, it would never wait, nor hear that the driver ended.
pub(super) fn what_is_not_taken_is_told_once<R: Reader>() {
    let _turn = LAST_SLOT.lock();
    let (theirs, mut sharing, _ours, mut frames) = begin::<R>(15, 17);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    windows.show(&mut sharing, RED);
    let pointer = Pointer {
        hardware: true,
        ..Default::default()
    };
    sharing.pointer(&pointer, &[]);
    assert_eq!(frames.wait(Duration::ZERO), Waited::Published);
    let began = Instant::now();
    assert_eq!(frames.wait(Duration::from_millis(30)), Waited::Nothing);
    assert!(began.elapsed() >= Duration::from_millis(25), "waited");
    // Told of or not, they're there to take.
    assert!(frames.take().unwrap().is_some());
    assert!(frames.pointer().is_some());
    sharing.pointer(
        &Pointer {
            place: Some((1, 1)),
            ..pointer
        },
        &[],
    );
    assert_eq!(frames.wait(Duration::ZERO), Waited::Published);
    let mutex = frames.swap_driver(abandoned());
    assert_eq!(frames.wait(Duration::from_secs(5)), Waited::Gone);
    frames.swap_driver(mutex);
}

/// Two readers at once, each waiting: both wake at every picture, and at once,
/// not at their next look.
pub(super) fn every_reader_wakes<R: Reader>() {
    let (theirs, mut sharing, _ours, one) = begin::<R>(9, 11);
    let channel = driver::ask(9, &monitor(11), Readers::Users).unwrap();
    let another = R::open(&channel, &warp()).unwrap();
    let readers = [one, another].map(|mut frames| {
        let (ready, waits) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut woke = Vec::new();
            for frame in 1..=20 {
                ready.send(()).unwrap();
                assert_eq!(frames.wait(Duration::from_secs(5)), Waited::Published);
                woke.push(Instant::now());
                let taken = frames.take().unwrap().unwrap();
                assert_eq!(R::picture(&taken).frame, frame);
            }
            woke
        });
        (waits, thread)
    });
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    let mut published = Vec::new();
    for _ in 1..=20 {
        readers.iter().for_each(|(waits, _)| waits.recv().unwrap());
        // Into their waits.
        std::thread::sleep(Duration::from_millis(5));
        let (surface, meta) = windows.draw(RED);
        published.push(Instant::now());
        sharing.picture(&surface, &meta);
    }
    for (_, thread) in readers {
        let late = published
            .iter()
            .zip(thread.join().unwrap())
            .filter(|(published, woke)| *woke - **published > Duration::from_millis(50))
            .count();
        assert_eq!(late, 0, "woken by a look");
    }
}

/// Whether the tests run as administrator, as on GitHub's machines.
fn is_admin() -> bool {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

pub(super) fn who_may_read_is_the_drivers_to_say<R: Reader>() {
    let (theirs, ours, slot) = (warp(), warp(), 10);
    let for_all = Arc::new(AtomicBool::new(false));
    let ask = || driver::ask(slot, &monitor(12), who(&for_all)).unwrap();
    let share = || {
        let for_all = Arc::clone(&for_all);
        Sharing::new(source(slot, 12, &theirs), &theirs, move || who(&for_all))
    };
    let closed = R::open(&ask(), &ours).err();
    assert_eq!(closed, (!is_admin()).then_some(NoFrames::Denied));
    // The administrator turns the switch.
    for_all.store(true, Ordering::Relaxed);
    let mut frames = R::open(&ask(), &ours).unwrap();
    let mut sharing = share();
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    windows.show(&mut sharing, RED);
    assert!(frames.take().unwrap().is_some());
    // To read is all it may: the fence every reader goes by isn't its to
    // move.
    // SAFETY: a live fence, and this reader's own context.
    let signalled = unsafe {
        let context = ours.GetImmediateContext().unwrap();
        let context: ID3D11DeviceContext4 = context.cast().unwrap();
        context.Signal(&frames.fence(), 1_000)
    };
    assert!(signalled.is_err());
    // Nor is a program in a sandbox let in.
    assert_eq!(
        in_a_sandbox(|| R::open(&ask(), &ours).err()),
        Some(NoFrames::Denied)
    );
    let pointer = Pointer {
        hardware: true,
        ..Default::default()
    };
    sharing.pointer(&pointer, &[]);
    assert!(frames.pointer().is_some());
    assert!(sharing.open_to_all(), "as the controller is told");
    let look = || std::thread::sleep(Duration::from_millis(15));
    look();
    sharing.rest(None);
    assert_ne!(
        frames.wait(Duration::ZERO),
        Waited::Gone,
        "it still may read"
    );
    // Turned back: it's told that the frames are gone, and is refused when it
    // asks for them anew.
    for_all.store(false, Ordering::Relaxed);
    look();
    sharing.rest(None);
    assert!(!sharing.open_to_all());
    assert_eq!(frames.wait(Duration::ZERO), Waited::Gone);
    assert_eq!(frames.take().err(), Some(NoFrames::Gone));
    let closed = R::open(&ask(), &ours).err();
    assert_eq!(closed, (!is_admin()).then_some(NoFrames::Denied));
    // Turned on again, all there is to know is told anew.
    for_all.store(true, Ordering::Relaxed);
    let mut frames = R::open(&ask(), &ours).unwrap();
    sharing.pointer(&pointer, &[]);
    assert!(frames.pointer().is_some_and(|pointer| pointer.hardware));
    let held = windows.draw(RED);
    sharing.rest(Some(&held));
    assert!(frames.take().unwrap().is_some());
}

/// The switch turned back before anything was drawn: nothing is shared after.
/// And where all that read are gone the sharing ends, till one asks anew.
pub(super) fn the_sharing_ends_when_it_should<R: Reader>() {
    let (theirs, ours, slot) = (warp(), warp(), 14);
    let for_all = Arc::new(AtomicBool::new(true));
    let ask = || driver::ask(slot, &monitor(16), Readers::Users).unwrap();
    let mut frames = R::open(&ask(), &ours).unwrap();
    let mut sharing = {
        let for_all = Arc::clone(&for_all);
        Sharing::new(source(slot, 16, &theirs), &theirs, move || who(&for_all))
    };
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    for_all.store(false, Ordering::Relaxed);
    windows.show(&mut sharing, RED);
    assert_eq!(frames.take().err(), Some(NoFrames::Gone));
    assert!(!sharing.open_to_all(), "nobody was shown a buffer");
    for_all.store(true, Ordering::Relaxed);
    let channel = ask();
    let mut frames = R::open(&channel, &ours).unwrap();
    windows.show(&mut sharing, GREEN);
    assert!(frames.take().unwrap().is_some());
    drop(frames);
    let until = Instant::now() + Duration::from_secs(3);
    while sharing.open_to_all() {
        assert!(
            Instant::now() < until,
            "nobody reads, and it's still shared"
        );
        std::thread::sleep(Duration::from_millis(15));
        sharing.rest(None);
    }
    let mut frames = R::open(&ask(), &ours).unwrap();
    windows.show(&mut sharing, GREEN);
    assert!(frames.take().unwrap().is_some(), "for the next that asks");
}

/// Who may read, as the switch has it.
fn who(for_all: &AtomicBool) -> Readers {
    if for_all.load(Ordering::Relaxed) {
        Readers::Users
    } else {
        Readers::Administrators
    }
}

/// Run `what` as a program in a sandbox would, at the low integrity of a
/// browser's pages.
fn in_a_sandbox<T>(what: impl FnOnce() -> T) -> T {
    // SAFETY: this thread's own token, a copy of the process's, put back after.
    unsafe {
        let (mut own, mut low) = (std::ptr::null_mut(), std::ptr::null_mut());
        assert_ne!(
            OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &mut own),
            0
        );
        let own = OwnedHandle::from_raw_handle(own);
        let access = TOKEN_IMPERSONATE | TOKEN_ADJUST_DEFAULT | TOKEN_QUERY;
        assert_ne!(
            DuplicateTokenEx(
                own.as_raw_handle(),
                access,
                std::ptr::null(),
                SecurityImpersonation,
                TokenImpersonation,
                &mut low,
            ),
            0
        );
        let low = OwnedHandle::from_raw_handle(low);
        let (mut sid, mut size) = ([0u8; 16], 16);
        assert_ne!(
            CreateWellKnownSid(
                WinLowLabelSid,
                std::ptr::null_mut(),
                sid.as_mut_ptr().cast(),
                &mut size,
            ),
            0
        );
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid.as_mut_ptr().cast(),
                Attributes: SE_GROUP_INTEGRITY as u32,
            },
        };
        assert_ne!(
            SetTokenInformation(
                low.as_raw_handle(),
                TokenIntegrityLevel,
                (&raw const label).cast(),
                size_of_val(&label) as u32,
            ),
            0
        );
        assert_ne!(SetThreadToken(std::ptr::null(), low.as_raw_handle()), 0);
        let done = what();
        assert_ne!(SetThreadToken(std::ptr::null(), std::ptr::null_mut()), 0);
        done
    }
}

/// A mutex whose owner has ended, as the driver's when it does.
fn abandoned() -> OwnedHandle {
    std::thread::spawn(|| {
        // SAFETY: no attributes and no name; a handle nothing else owns.
        unsafe { OwnedHandle::from_raw_handle(CreateMutexW(std::ptr::null(), 1, std::ptr::null())) }
    })
    .join()
    .unwrap()
}

pub(super) fn the_drivers_end_is_told_to_every_reader<R: Reader>() {
    let (_theirs, _sharing, _ours, mut frames) = begin::<R>(11, 13);
    assert_eq!(frames.wait(Duration::from_millis(5)), Waited::Dark);
    let mutex = abandoned();
    let another = mutex.try_clone().unwrap();
    frames.swap_driver(mutex);
    // Each time it's asked, and to a reader on another thread after.
    assert_eq!(frames.wait(Duration::from_secs(5)), Waited::Gone);
    assert_eq!(frames.wait(Duration::from_secs(5)), Waited::Gone);
    let woke = std::thread::spawn(move || {
        // SAFETY: a live mutex.
        unsafe { WaitForSingleObject(another.as_raw_handle(), 0) }
    })
    .join()
    .unwrap();
    assert_eq!(woke, WAIT_OBJECT_0);
}

/// The driver killed between two words of the pictures' part, which stays half
/// written: a reader must hear that it ended, not take the half for news.
pub(super) fn a_driver_that_ends_as_it_writes_is_told<R: Reader>() {
    let (theirs, mut sharing, _ours, mut frames) = begin::<R>(12, 14);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    windows.show(&mut sharing, RED);
    assert!(frames.take().unwrap().is_some());
    // SAFETY: a section of the page's size with no name, mapped whole; the
    // view keeps it, and is a slice of atomics that zero is a value for.
    let half = unsafe {
        let section = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            std::ptr::null(),
            PAGE_READWRITE,
            0,
            page::SIZE as u32,
            std::ptr::null(),
        );
        let section = OwnedHandle::from_raw_handle(section);
        let view = MapViewOfFile(section.as_raw_handle(), FILE_MAP_WRITE, 0, 0, page::SIZE);
        std::slice::from_raw_parts(view.Value.cast::<AtomicU64>(), page::WORDS)
    };
    assert!(page::prepare(half));
    page::publish_monitor(half, &monitor(14));
    page::publish(
        half,
        &Snapshot {
            published: 1,
            ..Default::default()
        },
    );
    half[page::W_PICTURE].fetch_add(1, Ordering::Relaxed);
    let whole = frames.swap_page(half.as_ptr().cast_mut().cast());
    let began = Instant::now();
    assert_eq!(frames.wait(Duration::from_millis(30)), Waited::Nothing);
    assert!(
        began.elapsed() >= Duration::from_millis(25),
        "waited, not spun"
    );
    let mutex = frames.swap_driver(abandoned());
    assert_eq!(frames.wait(Duration::from_secs(5)), Waited::Gone);
    frames.swap_driver(mutex);
    frames.swap_page(whole);
}

/// Work on the GPU that takes longer than it's waited for: the reader hears
/// so, and the end of that wait isn't taken for the end of the next.
pub(super) fn a_slow_gpu_is_waited_for<R: Reader>() {
    let (theirs, mut sharing, ours, mut frames) = begin::<R>(13, 15);
    let mut windows = Swapchain::new(&theirs, DXGI_FORMAT_B8G8R8A8_UNORM);
    windows.show(&mut sharing, RED);
    let taken = frames.take().unwrap().unwrap();
    let kept = texture(&ours, DXGI_FORMAT_B8G8R8A8_UNORM, false);
    // A fence only `theirs` moves, for `ours` to wait on.
    // SAFETY: live devices; the handle is this process's own, closed once.
    let (blocks, lets_go) = unsafe {
        let device: ID3D11Device5 = theirs.cast().unwrap();
        let mut lets_go: Option<ID3D11Fence> = None;
        device
            .CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut lets_go)
            .unwrap();
        let lets_go = lets_go.unwrap();
        let shared = lets_go
            .CreateSharedHandle(None, GENERIC_ALL, PCWSTR::null())
            .unwrap();
        let shared = OwnedHandle::from_raw_handle(shared.0);
        let device: ID3D11Device5 = ours.cast().unwrap();
        let mut blocks: Option<ID3D11Fence> = None;
        device
            .OpenSharedFence(
                windows::Win32::Foundation::HANDLE(shared.as_raw_handle()),
                &mut blocks,
            )
            .unwrap();
        (blocks.unwrap(), lets_go)
    };
    let context = |device: &ID3D11Device| -> ID3D11DeviceContext4 {
        // SAFETY: a live device.
        unsafe { device.GetImmediateContext() }
            .unwrap()
            .cast()
            .unwrap()
    };
    // SAFETY: this reader's own context, and its event, set as by a wait that
    // ran out before.
    unsafe {
        context(&ours).Wait(&blocks, 1).unwrap();
        SetEvent(frames.done_event());
    }
    let began = Instant::now();
    assert!(frames.copy(&taken, &kept).is_err(), "still at it");
    assert!(began.elapsed() >= Duration::from_millis(900));
    // SAFETY: the fence's own device.
    unsafe {
        context(&theirs).Signal(&lets_go, 1).unwrap();
        context(&theirs).Flush();
    }
    assert!(frames.copy(&taken, &kept).unwrap());
    let [_, _, r, ..] = pixel(&ours, &kept);
    assert_eq!(r, 255);
}

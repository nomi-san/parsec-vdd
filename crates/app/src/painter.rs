//! Draws a display's picture at any size, the pointer over it: a mirror's
//! window, and a screenshot at 1 to 1. One pass, `shaders/mirror.hlsl`.

use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BUFFER_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11VertexShader,
};
use windows::core::Result;

use crate::capture::{Picture, Pointer};

const VERTEX: &[u8] = include_bytes!("../shaders/vs_mirror.bin");
const PIXEL: &[u8] = include_bytes!("../shaders/ps_mirror.bin");

/// The shader's constants, as it lays them out.
#[repr(C)]
struct Constants {
    origin: [f32; 2],
    scale: [f32; 2],
    size: [i32; 2],
    turn: i32,
    kind: i32,
    corner: [i32; 2],
    extent: [i32; 2],
    light: i32,
    white: f32,
    peak: f32,
    /// To the buffer's sixteen-byte step.
    pad: f32,
}

pub struct Painter {
    vertex: Option<ID3D11VertexShader>,
    pixel: Option<ID3D11PixelShader>,
    constants: Option<ID3D11Buffer>,
}

impl Painter {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let mut painter = Self {
            vertex: None,
            pixel: None,
            constants: None,
        };
        let buffer = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Constants>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        // SAFETY: compiled shaders, and a filled-in description.
        unsafe {
            device.CreateVertexShader(VERTEX, None, Some(&mut painter.vertex))?;
            device.CreatePixelShader(PIXEL, None, Some(&mut painter.pixel))?;
            device.CreateBuffer(&buffer, None, Some(&mut painter.constants))?;
        }
        Ok(painter)
    }

    /// Draw `picture` as large as it fits in the middle of `target`, `size`
    /// pixels, black round it; with none, black alone.
    pub fn draw(
        &self,
        context: &ID3D11DeviceContext,
        target: &ID3D11RenderTargetView,
        size: (u32, u32),
        picture: Option<&Picture>,
        pointer: Option<&Pointer>,
    ) {
        // SAFETY: a target on the context's device.
        unsafe { context.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0]) };
        let (Some(picture), Some(constants)) = (picture, &self.constants) else {
            return;
        };
        let (x, y, width, height) = fit((picture.width, picture.height), size);
        let shape = pointer
            .filter(|pointer| pointer.shown)
            .and_then(|pointer| Some((pointer.corner, pointer.shape.as_ref()?)));
        let mut values = Constants {
            origin: [x as f32, y as f32],
            scale: [
                picture.width as f32 / width as f32,
                picture.height as f32 / height as f32,
            ],
            size: [picture.width as i32, picture.height as i32],
            turn: picture.turn,
            kind: 0,
            corner: [0; 2],
            extent: [0; 2],
            light: 0,
            white: 1.0,
            peak: 1.0,
            pad: 0.0,
        };
        if let Some(light) = picture.light {
            values.light = 1;
            values.white = light.white;
            values.peak = light.peak;
        }
        if let Some((corner, shape)) = shape {
            values.kind = shape.kind as i32;
            values.corner = [corner.0, corner.1];
            values.extent = [shape.width as i32, shape.height as i32];
        }
        let viewport = D3D11_VIEWPORT {
            TopLeftX: x as f32,
            TopLeftY: y as f32,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let views = [
            Some(picture.view.clone()),
            shape.map(|(_, shape)| shape.view.clone()),
        ];
        // SAFETY: everything bound is the context's device's own, alive for
        // the draw; `values` is as long as the buffer.
        unsafe {
            context.UpdateSubresource(constants, 0, None, (&raw const values).cast(), 0, 0);
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.RSSetViewports(Some(&[viewport]));
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.IASetInputLayout(None);
            context.VSSetShader(self.vertex.as_ref(), None);
            context.PSSetShader(self.pixel.as_ref(), None);
            context.PSSetConstantBuffers(0, Some(&[Some(constants.clone())]));
            context.PSSetShaderResources(0, Some(&views));
            context.Draw(3, 0);
            // Let go of both, so the picture can be copied into and the
            // buffers resized.
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

/// Where a picture goes on a target: as large as it fits, in the middle.
pub fn fit(picture: (u32, u32), target: (u32, u32)) -> (u32, u32, u32, u32) {
    let (pw, ph) = (u64::from(picture.0.max(1)), u64::from(picture.1.max(1)));
    let (tw, th) = (u64::from(target.0), u64::from(target.1));
    let rounded = |a: u64, b: u64| ((a + b / 2) / b).max(1);
    let (width, height) = if tw * ph > th * pw {
        (rounded(pw * th, ph), th)
    } else {
        (tw, rounded(ph * tw, pw))
    };
    (
        ((tw - width.min(tw)) / 2) as u32,
        ((th - height.min(th)) / 2) as u32,
        width as u32,
        height as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{Kind, Light, Pixels, Shape};
    use crate::gfx::Offscreen;

    #[test]
    fn fits_a_picture_in_the_middle() {
        assert_eq!(fit((1920, 1080), (960, 540)), (0, 0, 960, 540));
        // Wider than the picture: bars at its sides.
        assert_eq!(fit((1920, 1080), (1000, 540)), (20, 0, 960, 540));
        // Taller: above and below.
        assert_eq!(fit((1920, 1080), (960, 600)), (0, 30, 960, 540));
        assert_eq!(fit((1080, 1920), (960, 540)), (328, 0, 304, 540));
        assert_eq!(fit((1366, 768), (1366, 768)), (0, 0, 1366, 768));
        // Never nothing, however thin the window.
        assert_eq!(fit((1920, 1080), (1, 540)), (0, 269, 1, 1));
    }

    /// The tone map worked out apart from the shader: a colour in scRGB as
    /// sRGB, 0 to 1.
    fn toned(scrgb: [f32; 3], light: Light) -> [f32; 3] {
        const KNEE: f32 = 0.8;
        let mut c = scrgb.map(|v| (v / light.white).max(0.0));
        let top = c[0].max(c[1]).max(c[2]);
        if top > KNEE {
            let room = 1.0 - KNEE;
            let most = (light.peak / light.white - KNEE).max(room);
            let over = top - KNEE;
            let eased = KNEE + over / (1.0 + over * (1.0 / room - 1.0 / most));
            c = c.map(|v| v * eased / top);
        }
        c.map(|v| {
            let v = v.clamp(0.0, 1.0);
            if v < 0.003_130_8 {
                v * 12.92
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            }
        })
    }

    #[test]
    fn tone_maps_a_picture_in_scrgb() {
        // As this PC's display with HDR on: SDR white at 240 nits, 993 at most.
        let light = Light {
            white: 3.0,
            peak: 993.0 / 80.0,
        };
        let peak = light.peak / light.white;
        // In SDR whites: black, a step above sRGB's toe, mid grey, the knee,
        // SDR white, twice it, the peak, past it, out of sRGB, and colours.
        let shades: [[f32; 3]; 12] = [
            [0.0; 3],
            [0.002; 3],
            [0.18; 3],
            [0.8; 3],
            [1.0; 3],
            [2.0; 3],
            [peak; 3],
            [10.0; 3],
            [-0.1, 0.5, 1.2],
            [3.0, 0.5, 0.1],
            [0.2, 0.6, 0.9],
            [1.5, 1.5, 0.2],
        ];
        let width = shades.len() as u32;
        let rgba: Vec<f32> = shades
            .iter()
            .flat_map(|[r, g, b]| [r * light.white, g * light.white, b * light.white, 1.0])
            .collect();
        let gfx = Offscreen::on_warp(width, 1).unwrap();
        let painter = Painter::new(&gfx.device).unwrap();
        let picture = Picture::from_scrgb(&gfx.device, (width, 1), light, &rgba);
        painter.draw(
            &gfx.context,
            &gfx.target,
            (gfx.width, gfx.height),
            Some(&picture),
            None,
        );
        let drawn = gfx.read().unwrap();
        let at = |x: usize, channel: usize| f32::from(drawn[x * 4 + channel]);
        for (x, shade) in shades.iter().enumerate() {
            let expected = toned(shade.map(|v| v * light.white), light);
            for (channel, want) in expected.iter().enumerate() {
                let want = want * 255.0;
                assert!(
                    (at(x, channel) - want).abs() < 0.75,
                    "shade {x} {shade:?}, channel {channel}: {} for {want}",
                    at(x, channel)
                );
            }
        }
        // As SDR shows it below the knee; SDR white a little under full, as
        // what's brighter takes the room above it; the peak at full.
        assert_eq!(at(2, 0), 118.0, "mid grey");
        assert!(
            (240.0..250.0).contains(&at(4, 0)),
            "SDR white: {}",
            at(4, 0)
        );
        assert!(
            at(4, 0) < at(5, 0) && at(5, 0) < at(6, 0),
            "brighter stays brighter"
        );
        assert_eq!(at(6, 0), 255.0, "the peak");
    }

    /// A display's pixels, different everywhere, so any slip shows.
    fn display(width: usize, height: usize) -> Vec<[u8; 3]> {
        let mut seed = 7u32;
        (0..width * height)
            .map(|_| {
                std::array::from_fn(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
            })
            .collect()
    }

    /// The picture Windows hands over for an upright display turned by
    /// quarters: where each of the panel's pixels lies on the display is the
    /// mapping of Microsoft's own duplication sample.
    fn panel(upright: &[[u8; 3]], (width, height): (usize, usize), turn: i32) -> (usize, Vec<u8>) {
        let (across, down) = if turn % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        };
        let mut bgra = Vec::new();
        for ty in 0..down {
            for tx in 0..across {
                let (x, y) = match turn {
                    1 => (width - 1 - ty, tx),
                    2 => (width - 1 - tx, height - 1 - ty),
                    3 => (ty, height - 1 - tx),
                    _ => (tx, ty),
                };
                bgra.extend(upright[y * width + x]);
                bgra.push(255);
            }
        }
        (across, bgra)
    }

    /// The pointer over the display's pixels, worked out apart from the shader.
    fn under_pointer(
        upright: &[[u8; 3]],
        (width, height): (usize, usize),
        pixels: &Pixels,
        corner: (i32, i32),
    ) -> Vec<[f32; 3]> {
        let mut out: Vec<[f32; 3]> = upright.iter().map(|p| p.map(f32::from)).collect();
        for (at, over) in pixels.bgra.as_chunks::<4>().0.iter().enumerate() {
            let x = corner.0 + (at as u32 % pixels.width) as i32;
            let y = corner.1 + (at as u32 / pixels.width) as i32;
            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                continue;
            }
            let at = y as usize * width + x as usize;
            for channel in 0..3 {
                let (old, new) = (upright[at][channel], over[channel]);
                out[at][channel] = match pixels.kind {
                    Kind::Colour => {
                        f32::from(new) + f32::from(old) * (1.0 - f32::from(over[3]) / 255.0)
                    }
                    Kind::Masked if over[3] == 0 => f32::from(new),
                    Kind::Masked => f32::from(old ^ new),
                };
            }
        }
        out
    }

    #[test]
    fn draws_as_reckoned_on_the_side() {
        let (width, height) = (48usize, 32usize);
        let upright = display(width, height);
        let noise = display(12, 10);
        let soft = Pixels {
            kind: Kind::Colour,
            width: 12,
            height: 10,
            // Colour never above its alpha, as it's multiplied by it.
            bgra: noise
                .iter()
                .flat_map(|[a, b, c]| [a.min(b) / 2, a.min(c) / 3, *a, *a])
                .collect(),
        };
        let masked = Pixels {
            kind: Kind::Masked,
            width: 12,
            height: 10,
            bgra: noise
                .iter()
                .flat_map(|[a, b, c]| [*a, *b, *c, if a & 1 == 0 { 0 } else { 255 }])
                .collect(),
        };
        // At 1 to 1, then halved.
        for shrunk in [1usize, 2] {
            let (out_w, out_h) = (width / shrunk, height / shrunk);
            let gfx = Offscreen::on_warp(out_w as u32, out_h as u32).unwrap();
            let painter = Painter::new(&gfx.device).unwrap();
            for turn in 0..4 {
                let (across, bgra) = panel(&upright, (width, height), turn);
                let size = (across as u32, (width * height / across) as u32);
                let picture = Picture::from_bgra(&gfx.device, size, turn, &bgra);
                // Inside, then over each edge.
                for (pixels, corner) in [(&soft, (9, 7)), (&masked, (-5, -4)), (&masked, (40, 27))]
                {
                    let expected = under_pointer(&upright, (width, height), pixels, corner);
                    let pointer = Pointer {
                        shown: true,
                        corner,
                        shape: Some(Shape::new(&gfx.device, pixels).unwrap()),
                    };
                    painter.draw(
                        &gfx.context,
                        &gfx.target,
                        (gfx.width, gfx.height),
                        Some(&picture),
                        Some(&pointer),
                    );
                    let rgba = gfx.read().unwrap();
                    for y in 0..out_h {
                        for x in 0..out_w {
                            for channel in 0..3 {
                                let mut sum = 0.0;
                                for down in 0..shrunk {
                                    for across in 0..shrunk {
                                        let at = (y * shrunk + down) * width + x * shrunk + across;
                                        // BGR there, RGB here.
                                        sum += expected[at][2 - channel];
                                    }
                                }
                                let mean = sum / (shrunk * shrunk) as f32;
                                let drawn = f32::from(rgba[(y * out_w + x) * 4 + channel]);
                                assert!(
                                    (drawn - mean).abs() < 0.75,
                                    "turn {turn}, 1 of {shrunk}, {corner:?}, pixel {x},{y}: \
                                     {drawn} for {mean}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

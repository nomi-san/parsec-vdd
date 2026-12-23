//! v1's images, built into the exe and made textures of the window's egui.

use egui::{ColorImage, Context, TextureHandle, TextureOptions};

pub struct Textures {
    #[cfg(windows)]
    pub admin: TextureHandle,
    pub background: TextureHandle,
    pub icon: TextureHandle,
    pub github: TextureHandle,
    pub settings: TextureHandle,
    pub sync: TextureHandle,
}

impl Textures {
    pub fn load(ctx: &Context) -> Self {
        let load = |name: &str, bytes: &[u8]| {
            ctx.load_texture(name, decode(bytes), TextureOptions::LINEAR)
        };
        Self {
            #[cfg(windows)]
            admin: load("admin", include_bytes!("../assets/admin.png")),
            background: load("background", include_bytes!("../assets/background.png")),
            icon: load("icon", include_bytes!("../assets/icon.png")),
            github: load("github", include_bytes!("../assets/github.png")),
            settings: load("settings", include_bytes!("../assets/settings.png")),
            sync: load("sync", include_bytes!("../assets/sync.png")),
        }
    }
}

/// The app's icon at 256 pixels.
#[cfg(target_os = "linux")]
pub fn icon() -> ColorImage {
    decode(icon_png())
}

/// The same as a PNG, from the file that has it at every size.
#[cfg(target_os = "linux")]
pub fn icon_png() -> &'static [u8] {
    const SIZES: &[u8] = include_bytes!("../assets/icon.ico");
    // The largest is the only one, and the last in it.
    let starts = SIZES
        .windows(8)
        .position(|bytes| bytes == b"\x89PNG\r\n\x1a\n");
    &SIZES[starts.unwrap_or(0)..]
}

/// A PNG as RGBA; an empty image when it won't decode, which is a build's
/// fault, not a person's.
fn decode(bytes: &[u8]) -> ColorImage {
    let decoded = (|| {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut buffer = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buffer).ok()?;
        let size = [info.width as usize, info.height as usize];
        let pixels = &buffer[..info.buffer_size()];
        Some(match info.color_type {
            png::ColorType::Rgba => ColorImage::from_rgba_unmultiplied(size, pixels),
            png::ColorType::Rgb => ColorImage::from_rgb(size, pixels),
            png::ColorType::GrayscaleAlpha => {
                let rgba: Vec<u8> = pixels
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .flat_map(|[gray, alpha]| [*gray, *gray, *gray, *alpha])
                    .collect();
                ColorImage::from_rgba_unmultiplied(size, &rgba)
            }
            png::ColorType::Grayscale => {
                let rgb: Vec<u8> = pixels.iter().flat_map(|gray| [*gray; 3]).collect();
                ColorImage::from_rgb(size, &rgb)
            }
            png::ColorType::Indexed => return None,
        })
    })();
    decoded.unwrap_or_else(|| ColorImage::new([1, 1], vec![egui::Color32::TRANSPARENT]))
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_every_image() {
        for (bytes, size) in [
            (&include_bytes!("../assets/admin.png")[..], [16, 16]),
            (&include_bytes!("../assets/background.png")[..], [1120, 630]),
            (&include_bytes!("../assets/icon.png")[..], [32, 32]),
            (&include_bytes!("../assets/github.png")[..], [24, 24]),
            (&include_bytes!("../assets/settings.png")[..], [24, 24]),
            (&include_bytes!("../assets/sync.png")[..], [24, 24]),
        ] {
            assert_eq!(super::decode(bytes).resolution(), size);
        }
        #[cfg(target_os = "linux")]
        assert_eq!(super::icon().resolution(), [256, 256]);
    }
}

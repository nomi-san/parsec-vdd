//! A screenshot of a display: a PNG in the temporary folder, opened with the
//! person's own viewer.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::process::Command;

use vdd_core::VirtualDisplay;
use vdd_session::Picture;

pub fn take(display: &VirtualDisplay) -> Result<PathBuf, String> {
    let picture = vdd_kwin::capture(&display.device_name).map_err(|error| error.to_string())?;
    let path = std::env::temp_dir().join(format!("display{}_{}.png", display.number, now()));
    save(&path, &picture).map_err(|error| error.to_string())?;
    super::open(&path);
    Ok(path)
}

/// The time here as `yymmdd_hhmmss`. The system's own tool knows the person's
/// time zone.
fn now() -> String {
    let date = Command::new("date").arg("+%y%m%d_%H%M%S").output();
    let date = date.map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
    date.unwrap_or_default()
}

fn save(path: &Path, picture: &Picture) -> Result<(), png::EncodingError> {
    let file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(file, picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(&picture.rgba)
}

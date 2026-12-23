//! A screenshot of a display: a PNG in the temporary folder, opened with the
//! person's own viewer.

use std::fs::OpenOptions;
use std::io::BufWriter;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use vdd_core::VirtualDisplay;
use vdd_desktop::Desktop;
use vdd_session::Picture;

pub fn take(display: &VirtualDisplay) -> Result<PathBuf, String> {
    let picture = Desktop
        .capture(display)
        .map_err(|error| error.to_string())?;
    let path = std::env::temp_dir().join(format!("display{}_{}.png", display.number, now()));
    save(&path, &picture).map_err(|error| error.to_string())?;
    super::open(&path);
    Ok(path)
}

/// The time here as `yymmdd_hhmmssff`, down to a hundredth of a second. The
/// system's own tool knows the person's time zone.
fn now() -> String {
    let date = Command::new("date").arg("+%y%m%d_%H%M%S").output();
    let date = date.map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let part = since.unwrap_or_default().subsec_millis() / 10;
    format!("{}{part:02}", date.unwrap_or_default())
}

/// Save a picture for this person alone: the temporary folder is everybody's,
/// so it's a new file, and nothing that another put there.
fn save(path: &Path, picture: &Picture) -> Result<(), png::EncodingError> {
    let mut file = OpenOptions::new();
    let file = file.write(true).create_new(true).mode(0o600).open(path)?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(&picture.rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn keeps_a_screenshot_to_who_took_it() {
        let path = std::env::temp_dir().join(format!("pd-shot-{}.png", std::process::id()));
        let picture = Picture {
            width: 2,
            height: 1,
            rgba: vec![255; 8],
        };
        save(&path, &picture).unwrap();
        let mode = path.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        // Whatever is there by that name is left as it is.
        assert!(save(&path, &picture).is_err());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(now().len(), "261223_14050907".len());
    }
}

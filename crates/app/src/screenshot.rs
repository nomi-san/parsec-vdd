//! A screenshot: a display's picture as a PNG in the temp folder, for the
//! default viewer to open, the pointer left out, as v1's.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::capture::{self, Output, Screen};
use crate::gfx::Offscreen;
use crate::painter::Painter;

/// How long to ask for a display that can't be watched now, as while another
/// screenshot of it is taken or its mode changes.
const PATIENCE: Duration = Duration::from_secs(1);

/// Where a screenshot taken now goes, the display named by its tile's number.
pub fn path(number: u32) -> PathBuf {
    let mut now = SYSTEMTIME::default();
    // SAFETY: `now` takes the answer.
    unsafe { GetLocalTime(&mut now) };
    std::env::temp_dir().join(name(number, &now))
}

/// `display3_yyMMdd_hhmmssff.png`, down to a hundredth of a second.
fn name(number: u32, time: &SYSTEMTIME) -> String {
    format!(
        "display{number}_{:02}{:02}{:02}_{:02}{:02}{:02}{:02}.png",
        time.wYear % 100,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        time.wMilliseconds / 10
    )
}

/// Take one of the display named `device_name`, which no mirror here shows.
pub fn take(device_name: &str, path: &Path) -> Result<(), String> {
    let output = Output::find(device_name).ok_or("the display is not on the desktop")?;
    let failed = |error| capture::why(&error);
    let mut screen = Screen::open(&output).map_err(failed)?;
    let until = Instant::now() + PATIENCE;
    while let Err(error) = screen.connect(&output) {
        if Instant::now() > until {
            return Err(failed(error));
        }
        thread::sleep(Duration::from_millis(50));
    }
    screen.settle()?;
    let painter = Painter::new(&screen.device).map_err(failed)?;
    let (width, height, rgba) = develop(&screen, &painter)?;
    save(path, width, height, &rgba)
}

/// The screen's picture, upright, as RGBA rows.
pub fn develop(screen: &Screen, painter: &Painter) -> Result<(u32, u32, Vec<u8>), String> {
    let picture = screen.picture.as_ref().ok_or("there is no picture yet")?;
    let size = (picture.width, picture.height);
    let paper = Offscreen::on(
        screen.device.clone(),
        screen.context.clone(),
        size.0,
        size.1,
    )?;
    painter.draw(&paper.context, &paper.target, size, Some(picture), None);
    Ok((size.0, size.1, paper.read()?))
}

/// Save RGBA rows as a PNG.
pub fn save(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder
        .write_header()
        .and_then(|mut writer| {
            writer.write_image_data(rgba)?;
            writer.finish()
        })
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_file_by_its_display_and_time() {
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDayOfWeek: 3,
            wDay: 6,
            wHour: 15,
            wMinute: 4,
            wSecond: 9,
            wMilliseconds: 78,
        };
        assert_eq!(name(3, &time), "display3_261206_15040907.png");
        let path = path(12);
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("display12_") && name.ends_with(".png"));
        assert!(!name.contains(char::is_whitespace));
    }
}

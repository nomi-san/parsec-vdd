//! A picture of a display. KWin takes it itself (`org.kde.KWin.ScreenShot2`)
//! and writes its pixels into a pipe, so there's no graphics code here.

use std::io::{PipeReader, Read};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use vdd_core::Error;
use vdd_session::Picture;
use vdd_session::bus::{Bus, Fault, In, Out, Peer, Value};

use crate::permission::{self, Grant};

const KWIN: Peer<'static> = Peer {
    name: "org.kde.KWin",
    path: "/org/kde/KWin/ScreenShot2",
    interface: "org.kde.KWin.ScreenShot2",
};
/// What KWin answers a program that no `.desktop` file grants its pictures
/// to, up to Plasma 6.7.
const NOT_ALLOWED: &str = "org.kde.KWin.ScreenShot2.Error.NoAuthorized";

/// How long it all may take.
const WITHIN: Duration = Duration::from_secs(10);
/// How long KWin may take to notice that it's granted, and how often to ask.
const GRANTED_WITHIN: Duration = Duration::from_secs(6);
const TRY_EVERY: Duration = Duration::from_millis(500);
/// The most a picture may take: a display of 7680 x 4320, twice over.
const LARGEST: usize = 7680 * 4320 * 4 * 2;

/// A picture of the output KWin calls `output`, all its pixels, without the
/// pointer, seeing to the permission KWin wants for that before Plasma 6.8.
pub fn capture(output: &str) -> Result<Picture, Error> {
    if let Some(picture) = ask(output)? {
        return Ok(picture);
    }
    let no = |why: &str| Error::Failed(format!("KWin lets this program take none: {why}."));
    permission::grant(Grant::Pictures).map_err(|error| no(&error.to_string()))?;
    let deadline = Instant::now() + GRANTED_WITHIN;
    while Instant::now() < deadline {
        std::thread::sleep(TRY_EVERY);
        if let Some(picture) = ask(output)? {
            return Ok(picture);
        }
    }
    Err(no("it does not see the .desktop file that grants it"))
}

/// The same, where KWin lets this program: none where it doesn't.
fn ask(output: &str) -> Result<Option<Picture>, Error> {
    let failed = |why: String| Error::Failed(format!("KWin gave no picture: {why}."));
    let deadline = Instant::now() + WITHIN;
    let (reader, writer) = std::io::pipe().map_err(|error| failed(error.to_string()))?;
    let mut body = Out::default();
    body.string(output)
        .array("{sv}", |options| {
            options.entry(|option| {
                option.string("native-resolution").value(Value::Bool(true));
            });
        })
        .file();
    let answer = Bus::open().and_then(|mut bus| {
        let pipe = Some(writer.as_fd());
        bus.call_with(KWIN, "CaptureScreen", &body, pipe, WITHIN)
    });
    // With ours closed, KWin's closing it is the end.
    drop(writer);
    let about = match answer {
        Ok(about) => about,
        Err(Fault::Refused { name, .. }) if name == NOT_ALLOWED => return Ok(None),
        Err(fault) => return Err(failed(fault.to_string())),
    };
    let about = In::new(&about).dictionary();
    let number = |key: &str| {
        let value = about.iter().find(|(name, _)| *name == key);
        match value {
            Some((_, Value::U32(value))) => Ok(*value),
            _ => Err(failed(format!("it does not say its {key}"))),
        }
    };
    let layout = Layout {
        width: number("width")?,
        height: number("height")?,
        stride: number("stride")?,
        format: number("format")?,
    };
    let size = layout
        .size()
        .ok_or_else(|| failed(format!("it is of a kind unknown here ({layout:?})")))?;
    let bytes = read(reader, size, deadline).map_err(|error| failed(error.to_string()))?;
    Ok(Some(layout.picture(&bytes)))
}

/// Read `size` bytes, all of them by `deadline`.
fn read(mut pipe: PipeReader, size: usize, deadline: Instant) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![0; size];
    let mut at = 0;
    while at < size {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || !vdd_session::wait([pipe.as_fd()], Some(left))?[0] {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        match pipe.read(&mut bytes[at..])? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            read => at += read,
        }
    }
    Ok(bytes)
}

/// How the bytes make a picture, as Qt's `QImage` has it.
#[derive(Debug, Clone, Copy)]
struct Layout {
    width: u32,
    height: u32,
    /// From one row to the next, in bytes.
    stride: u32,
    format: u32,
}

impl Layout {
    /// Where each pixel has its red, green and blue, of four bytes: none for a
    /// format that isn't so.
    fn order(self) -> Option<[usize; 3]> {
        match self.format {
            // RGB32 and ARGB32, whose words are little-endian here.
            4..=6 => Some([2, 1, 0]),
            // RGBX8888 and RGBA8888.
            16..=18 => Some([0, 1, 2]),
            _ => None,
        }
    }

    fn size(self) -> Option<usize> {
        self.order()?;
        let row = (self.width as usize).checked_mul(4)?;
        let size = (self.stride as usize).checked_mul(self.height as usize)?;
        (row > 0 && row <= self.stride as usize && (1..=LARGEST).contains(&size)).then_some(size)
    }

    /// A display has nothing behind it, so every pixel is opaque.
    fn picture(self, bytes: &[u8]) -> Picture {
        let [red, green, blue] = self.order().unwrap_or([0, 1, 2]);
        let rgba = bytes
            .chunks_exact(self.stride as usize)
            .flat_map(|row| row[..self.width as usize * 4].as_chunks::<4>().0)
            .flat_map(|pixel| [pixel[red], pixel[green], pixel[blue], u8::MAX])
            .collect();
        Picture {
            width: self.width,
            height: self.height,
            rgba,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_a_picture_of_what_kwin_writes() {
        let layout = |stride, format| Layout {
            width: 2,
            height: 2,
            stride,
            format,
        };
        let rows = [
            1, 2, 3, 0, 4, 5, 6, 0, 99, 99, 99, 99, 7, 8, 9, 0, 10, 11, 12, 0, 99, 99, 99, 99,
        ];
        let rgba = layout(12, 18);
        assert_eq!(rgba.size(), Some(24));
        let picture = rgba.picture(&rows);
        assert_eq!((picture.width, picture.height), (2, 2));
        let expected = [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
        assert_eq!(picture.rgba, expected, "without what pads a row");
        let bgra = layout(12, 6).picture(&rows);
        assert_eq!(bgra.rgba[..8], [3, 2, 1, 255, 6, 5, 4, 255]);

        assert_eq!(layout(4, 18).size(), None, "rows that overlap");
        assert_eq!(layout(12, 7).size(), None, "16 bits a pixel");
        assert_eq!(layout(u32::MAX, 18).size(), None, "too large");
    }

    #[test]
    fn reads_all_or_says_why_not() {
        use std::io::Write;
        let soon = || Instant::now() + Duration::from_millis(60);
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"half").unwrap();
        let late = read(reader, 8, soon()).unwrap_err();
        assert_eq!(late.kind(), std::io::ErrorKind::TimedOut);
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"half").unwrap();
        drop(writer);
        let short = read(reader, 8, soon()).unwrap_err();
        assert_eq!(short.kind(), std::io::ErrorKind::UnexpectedEof);
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"both halves").unwrap();
        assert_eq!(read(reader, 4, soon()).unwrap(), b"both");
    }
}

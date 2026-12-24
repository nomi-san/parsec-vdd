//! How Hyprland lays a picture out in memory.

use vdd_session::Picture;
use vdd_session::wayland::Args;

/// The most a picture may take: a display of 7680 x 4320, twice over.
const LARGEST: u32 = 7680 * 4320 * 4 * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub format: u32,
    pub width: u32,
    pub height: u32,
    /// From one row to the next, in bytes.
    pub stride: u32,
}

impl Layout {
    /// What makes a buffer for one, at the start of a pool.
    pub fn buffer(self, object: u32) -> Args {
        let args = Args::default().u32(object).u32(0);
        let args = args.u32(self.width).u32(self.height);
        args.u32(self.stride).u32(self.format)
    }

    /// How many bytes it takes: none for one that isn't understood here.
    pub fn size(self) -> Option<u32> {
        color(self.format)?;
        let row = self.width.checked_mul(4)?;
        let size = self.stride.checked_mul(self.height)?;
        (row > 0 && row <= self.stride && (1..=LARGEST).contains(&size)).then_some(size)
    }

    pub fn picture(self, bytes: &[u8]) -> Option<Picture> {
        let size = (self.width, self.height);
        Some(Picture::of_rows(
            size,
            self.stride,
            bytes,
            color(self.format)?,
        ))
    }
}

/// A picture turned clockwise by so many quarters.
pub fn turned(mut picture: Picture, quarters: u32) -> Picture {
    for _ in 0..quarters % 4 {
        let (width, height) = (picture.width as usize, picture.height as usize);
        let pixels = picture.rgba.as_chunks::<4>().0;
        // A row is what a column was, from its foot up.
        let row = |column: usize| (0..height).rev().map(move |at| pixels[at * width + column]);
        let rgba = (0..width).flat_map(row).flatten().collect();
        picture = Picture {
            width: picture.height,
            height: picture.width,
            rgba,
        };
    }
    picture
}

/// What tells a pixel's red, green and blue, by the letters of its format,
/// which name them from the highest bit down. The first two formats have
/// numbers of their own.
fn color(format: u32) -> Option<fn([u8; 4]) -> [u8; 3]> {
    match (format, &format.to_le_bytes()) {
        (0 | 1, _) => Some(|[blue, green, red, _]| [red, green, blue]),
        (_, b"XB24" | b"AB24") => Some(|[red, green, blue, _]| [red, green, blue]),
        (_, b"XR30" | b"AR30") => Some(|pixel| {
            let [blue, green, red] = tens(pixel);
            [red, green, blue]
        }),
        (_, b"XB30" | b"AB30") => Some(tens),
        _ => None,
    }
}

/// The three parts of a pixel that has ten bits for each, the lowest first.
fn tens(pixel: [u8; 4]) -> [u8; 3] {
    let word = u32::from_le_bytes(pixel);
    [0, 10, 20].map(|at| (word >> (at + 2)) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_a_picture() {
        let picture = |width, height, reds: &[u8]| Picture {
            width,
            height,
            rgba: reds.iter().flat_map(|red| [*red, 0, 0, 255]).collect(),
        };
        let upright = picture(3, 2, &[1, 2, 3, 4, 5, 6]);
        for (quarters, expected) in [
            (0, picture(3, 2, &[1, 2, 3, 4, 5, 6])),
            (1, picture(2, 3, &[4, 1, 5, 2, 6, 3])),
            (2, picture(3, 2, &[6, 5, 4, 3, 2, 1])),
            (3, picture(2, 3, &[3, 6, 2, 5, 1, 4])),
        ] {
            assert_eq!(turned(upright.clone(), quarters), expected, "{quarters}");
        }
    }

    #[test]
    fn reads_the_colors_of_every_layout() {
        let layout = |format: &[u8; 4], stride| Layout {
            format: u32::from_le_bytes(*format),
            width: 1,
            height: 2,
            stride,
        };
        let eight = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0, 9, 9, 9, 9];
        let ten = |low: u32, middle: u32, high: u32| low << 2 | middle << 12 | high << 22;
        let ten: Vec<u8> = [ten(1, 2, 3), 0, ten(4, 5, 6), 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let (down, up) = ([3, 2, 1, 255, 6, 5, 4, 255], [1, 2, 3, 255, 4, 5, 6, 255]);
        for (format, bytes, expected) in [
            (&[1, 0, 0, 0], &eight[..], down),
            (&[0, 0, 0, 0], &eight, down),
            (b"XB24", &eight, up),
            (b"XR30", &ten, down),
            (b"AB30", &ten, up),
        ] {
            let layout = layout(format, 8);
            assert_eq!(layout.size(), Some(16));
            let picture = layout.picture(bytes).unwrap();
            assert_eq!((picture.width, picture.height), (1, 2));
            assert_eq!(picture.rgba, expected, "{format:?}");
        }
        assert_eq!(layout(b"NV12", 8).size(), None, "no such pixels");
        assert_eq!(layout(b"XB24", 3).size(), None, "rows that overlap");
        assert_eq!(layout(b"XB24", u32::MAX).size(), None, "too large");
    }
}

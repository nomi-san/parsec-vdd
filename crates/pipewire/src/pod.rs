//! PipeWire's values, called PODs: each says its size and its kind, then what
//! it is, padded to 8 bytes. All of those here are made of numbers of 32 bits.

use vdd_session::Picture;

// The kinds of values.
const ID: u32 = 3;
const INT: u32 = 4;
const RECTANGLE: u32 = 10;
const FRACTION: u32 = 11;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;

// What an object is of.
const FORMAT: u32 = 0x40003;
const BUFFERS: u32 = 0x40004;

// And which of a stream's parameters.
const ENUM_FORMAT: u32 = 3;
/// The format that both ends agreed on.
pub const AGREED: u32 = 4;
const BUFFERS_WANTED: u32 = 5;

// The members of a format, and of what is wanted of buffers.
const MEDIA_TYPE: u32 = 1;
const MEDIA_SUBTYPE: u32 = 2;
const VIDEO_FORMAT: u32 = 0x20001;
const VIDEO_SIZE: u32 = 0x20003;
const VIDEO_RATE: u32 = 0x20004;
const DATA_TYPE: u32 = 6;

const VIDEO: u32 = 2;
const RAW: u32 = 1;

/// Memory that is mapped for us: in this process, or by its file.
const MEMORY: u32 = 1 << 1 | 1 << 2;

// How a value is to be chosen: between two, from a list, or as flags.
const RANGE: u32 = 1;
const LIST: u32 = 3;
const FLAGS: u32 = 4;

// The orders of colors we can read, by their names from the first byte on.
const RGBX: u32 = 7;
const BGRX: u32 = 8;
const RGBA: u32 = 11;
const BGRA: u32 = 12;

fn pod(kind: u32, body: &[u32]) -> Vec<u32> {
    let mut pod = vec![(body.len() * 4) as u32, kind];
    pod.extend(body);
    if pod.len() % 2 == 1 {
        pod.push(0);
    }
    pod
}

fn object(of: u32, id: u32, members: &[(u32, Vec<u32>)]) -> Vec<u64> {
    let mut body = vec![of, id];
    for (key, value) in members {
        body.extend([*key, 0]);
        body.extend(value);
    }
    // As it lies in memory, which the library wants aligned to 8 bytes.
    let pair = |[low, high]: &[u32; 2]| u64::from(*low) | u64::from(*high) << 32;
    let pod = pod(OBJECT, &body);
    pod.as_chunks().0.iter().map(pair).collect()
}

/// Values to choose from, each `size` numbers of the kind `of`: the one that is
/// liked best, then what there is.
fn choice(how: u32, of: u32, size: u32, values: &[u32]) -> Vec<u32> {
    let mut body = vec![how, 0, size * 4, of];
    body.extend(values);
    pod(CHOICE, &body)
}

/// The formats we take: any size, at any rate.
pub fn formats() -> Vec<u64> {
    let orders = [BGRX, BGRX, BGRA, RGBX, RGBA];
    let sizes = [1920, 1080, 1, 1, 32768, 32768];
    let rates = [60, 1, 0, 1, 1000, 1];
    let members = [
        (MEDIA_TYPE, pod(ID, &[VIDEO])),
        (MEDIA_SUBTYPE, pod(ID, &[RAW])),
        (VIDEO_FORMAT, choice(LIST, ID, 1, &orders)),
        (VIDEO_SIZE, choice(RANGE, RECTANGLE, 2, &sizes)),
        (VIDEO_RATE, choice(RANGE, FRACTION, 2, &rates)),
    ];
    object(FORMAT, ENUM_FORMAT, &members)
}

/// The buffers we take: in memory, not on a GPU.
pub fn buffers() -> Vec<u64> {
    let kinds = choice(FLAGS, INT, 1, &[MEMORY]);
    object(BUFFERS, BUFFERS_WANTED, &[(DATA_TYPE, kinds)])
}

/// How the pictures come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    /// The order of its colors.
    order: u32,
    width: u32,
    height: u32,
}

impl Format {
    /// Read the format both ends agreed on.
    pub fn read(pod: &[u32]) -> Option<Self> {
        let [_, OBJECT, FORMAT, _, members @ ..] = pod else {
            return None;
        };
        let mut format = Self {
            order: 0,
            width: 0,
            height: 0,
        };
        let mut members = members;
        while let [key, _, size, kind, rest @ ..] = members {
            let size = (*size as usize).div_ceil(4);
            let body = rest.get(..size)?;
            // What was chosen may still say that it was one.
            let value = if *kind == CHOICE {
                body.get(4..)?
            } else {
                body
            };
            match (*key, value) {
                (VIDEO_FORMAT, [order, ..]) => format.order = *order,
                (VIDEO_SIZE, [width, height, ..]) => {
                    (format.width, format.height) = (*width, *height);
                }
                _ => {}
            }
            members = rest.get(size.next_multiple_of(2)..).unwrap_or_default();
        }
        (format.width > 0 && format.height > 0).then_some(format)
    }

    /// The picture whose rows are in `bytes`, each `stride` after the one
    /// before. None where that is no whole one, or in no order we know.
    pub fn picture(self, bytes: &[u8], stride: usize) -> Option<Picture> {
        let (width, height) = (self.width as usize, self.height as usize);
        let row = width * 4;
        if stride < row || bytes.len() < stride * (height - 1) + row {
            return None;
        }
        let red_first = match self.order {
            RGBX | RGBA => true,
            BGRX | BGRA => false,
            _ => return None,
        };
        let mut rgba = Vec::with_capacity(row * height);
        for line in bytes.chunks(stride).take(height) {
            for [a, green, b, _] in line[..row].as_chunks().0 {
                let (red, blue) = if red_first { (a, b) } else { (b, a) };
                rgba.extend([*red, *green, *blue, 255]);
            }
        }
        Some(Picture {
            width: self.width,
            height: self.height,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(pod: &[u64]) -> Vec<u32> {
        let halves = |both: &u64| [*both as u32, (*both >> 32) as u32];
        pod.iter().flat_map(halves).collect()
    }

    /// What `spa_pod_builder` makes of the same.
    #[test]
    fn writes_values_as_pipewire_reads_them() {
        let expected = [48, 15, 0x40004, 5, 6, 0, 20, 19, 4, 0, 4, 4, 6, 0];
        assert_eq!(words(&buffers()), expected);
        let formats = words(&formats());
        assert_eq!(formats[0] as usize, formats.len() * 4 - 8);
        assert_eq!(formats[1..4], [15, 0x40003, 3]);
        assert_eq!(formats[4..10], [1, 0, 4, 3, 2, 0]);
    }

    #[test]
    fn reads_the_format_that_was_agreed_on() {
        let members = [
            (MEDIA_TYPE, pod(ID, &[VIDEO])),
            (VIDEO_FORMAT, pod(ID, &[BGRA])),
            // Something that is newer than this.
            (0x2FFFF, pod(9, &[1, 2, 3])),
            (VIDEO_SIZE, choice(0, RECTANGLE, 2, &[1284, 2778])),
        ];
        let agreed = words(&object(FORMAT, AGREED, &members));
        let format = Format {
            order: BGRA,
            width: 1284,
            height: 2778,
        };
        assert_eq!(Format::read(&agreed), Some(format));
        assert_eq!(Format::read(&agreed[..agreed.len() - 3]), None);
        assert_eq!(Format::read(&words(&buffers())), None);
        assert_eq!(Format::read(&[]), None);
    }

    #[test]
    fn puts_the_colors_in_order() {
        let format = |order| Format {
            order,
            width: 2,
            height: 2,
        };
        // Two rows of two pixels, and what pads the first.
        let bytes = [
            1, 2, 3, 0, 4, 5, 6, 0, 99, 99, 99, 99, //
            7, 8, 9, 0, 10, 11, 12, 0,
        ];
        let red_last = format(BGRX).picture(&bytes, 12).unwrap();
        assert_eq!(
            red_last.rgba,
            [3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]
        );
        let red_first = format(RGBA).picture(&bytes, 12).unwrap();
        assert_eq!(red_first.rgba[..8], [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(format(BGRX).picture(&bytes[..19], 12), None, "cut short");
        assert_eq!(format(BGRX).picture(&bytes, 4), None, "rows too short");
        assert_eq!(format(2).picture(&bytes, 12), None, "no order we know");
    }
}

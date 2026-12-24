//! What a person had set of each display, by its number. Hyprland forgets
//! that with the display, and with the `vdd` that set it. A file of one line
//! each, `1 = mode 2560x1440@120 scale 1.5 turn 90`, less what was never set.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use log::warn;
use vdd_core::settings::write_aside;
use vdd_core::{Mode, Orientation};
use vdd_hyprland::{Change, Scale};

use crate::MOST;

const FILE: &str = "outputs.conf";

#[derive(Debug, Default)]
pub struct Kept {
    displays: BTreeMap<u32, Change>,
    /// Where the file is; nowhere without a home folder.
    folder: Option<PathBuf>,
}

impl Kept {
    pub fn read(folder: Option<PathBuf>) -> Self {
        let text = folder
            .as_ref()
            .and_then(|folder| std::fs::read_to_string(folder.join(FILE)).ok());
        Self {
            displays: parse(&text.unwrap_or_default()),
            folder,
        }
    }

    pub fn of(&self, number: u32) -> Change {
        self.displays.get(&number).copied().unwrap_or_default()
    }

    /// Note what is set now; the rest is as it was.
    pub fn note(&mut self, number: u32, change: Change) {
        let before = self.of(number);
        let now = Change {
            mode: change.mode.or(before.mode),
            scale: change.scale.or(before.scale),
            orientation: change.orientation.or(before.orientation),
        };
        if now == before {
            return;
        }
        self.displays.insert(number, now);
        if let Err(error) = self.write() {
            warn!("Can't note how display {number} is set: {error}");
        }
    }

    fn write(&self) -> io::Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        std::fs::create_dir_all(folder)?;
        write_aside(folder, &folder.join(FILE), &format(&self.displays))
    }
}

fn format(displays: &BTreeMap<u32, Change>) -> String {
    let mut text = String::from("# How each virtual display was set on Hyprland.\n");
    for (number, change) in displays {
        text += &format!("{number} =");
        if let Some(Mode { width, height, hz }) = change.mode {
            text += &format!(" mode {width}x{height}@{hz}");
        }
        if let Some(scale) = change.scale {
            // As exact as it needs to be, and no longer.
            text += &format!(" scale {}", (scale.factor() * 1e4).round() / 1e4);
        }
        if let Some(orientation) = change.orientation {
            text += &format!(" turn {}", orientation.degrees());
        }
        text += "\n";
    }
    text
}

/// What can't be read is passed over.
fn parse(text: &str) -> BTreeMap<u32, Change> {
    text.lines().filter_map(parse_line).collect()
}

fn parse_line(line: &str) -> Option<(u32, Change)> {
    let (number, rest) = line.split_once('=')?;
    let number = number.trim().parse().ok()?;
    let mut change = Change::default();
    let mut words = rest.split_whitespace();
    while let (Some(key), Some(value)) = (words.next(), words.next()) {
        match key {
            "mode" => {
                let mode = parsec_idd_proto::modes::Mode::parse(value)?;
                change.mode = mode.is_valid().then_some(Mode {
                    width: mode.width,
                    height: mode.height,
                    hz: mode.refresh_hz,
                });
            }
            "scale" => change.scale = Scale::parse(value),
            "turn" => {
                let degrees: u32 = value.parse().ok()?;
                change.orientation = Some(Orientation::from_raw(degrees / 90));
            }
            _ => return None,
        }
    }
    (1..=MOST).contains(&number).then_some((number, change))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: Mode = Mode {
        width: 1284,
        height: 2778,
        hz: 120,
    };

    #[test]
    fn knows_later_what_was_set() {
        let folder = std::env::temp_dir().join(format!("pd-kept-{}", std::process::id()));
        let mut kept = Kept::read(Some(folder.clone()));
        assert_eq!(kept.of(1), Change::default());
        let phone = Change {
            mode: Some(PHONE),
            ..Change::default()
        };
        kept.note(1, phone);
        let turned = Change {
            orientation: Some(Orientation::PortraitFlipped),
            ..Change::default()
        };
        kept.note(3, turned);
        // One thing leaves the others as they were.
        let scaled = Change {
            scale: Scale::new(5.0 / 3.0),
            ..Change::default()
        };
        kept.note(1, scaled);
        let kept = Kept::read(Some(folder.clone()));
        let expected = Change {
            scale: scaled.scale,
            ..phone
        };
        assert_eq!((kept.of(1), kept.of(3)), (expected, turned));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn passes_over_what_it_does_not_know() {
        let text = "# 1 = scale 2\n1 = scale 2\n2 = mode 10x10@60 scale 1.25\n3 = place 4\n\
            4 = scale 99\n17 = scale 1\nx = scale 1\n5 = turn 270\n6\n";
        let read = parse(text);
        let scales: Vec<_> = read.iter().map(|(n, one)| (*n, one.scale)).collect();
        assert_eq!(
            scales,
            [
                (1, Some(Scale::DOUBLE)),
                (2, Scale::new(1.25)),
                (4, None),
                (5, None)
            ]
        );
        assert_eq!(read[&2].mode, None, "too small to be one");
        assert_eq!(read[&5].orientation, Some(Orientation::PortraitFlipped));
    }
}

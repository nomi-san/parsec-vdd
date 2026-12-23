//! The displays to bring back at the next sign-in: a file of one line each,
//! `2 = 2560x1440@120 Living room`, the name only where it was given one.

use std::io;
use std::path::Path;

use vdd_core::Mode;
use vdd_core::settings::write_aside;

use crate::{MOST, valid_name};

const FILE: &str = "displays.conf";

/// A display to bring back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub number: u32,
    pub mode: Mode,
    /// The name a person gave it.
    pub name: Option<String>,
}

/// The displays recorded in `folder`, lowest number first; none when there is
/// no record.
pub fn read(folder: &Path) -> Vec<Entry> {
    std::fs::read_to_string(folder.join(FILE))
        .map(|text| parse(&text))
        .unwrap_or_default()
}

/// Record `entries` in `folder`, which is made where it's missing.
pub fn write(folder: &Path, entries: &[Entry]) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    write_aside(folder, &folder.join(FILE), &format(entries))
}

fn format(entries: &[Entry]) -> String {
    let mut text = String::from("# The virtual displays to bring back at the next sign-in.\n");
    for Entry { number, mode, name } in entries {
        let Mode { width, height, hz } = mode;
        text += &format!("{number} = {width}x{height}@{hz}");
        if let Some(name) = name {
            text += &format!(" {name}");
        }
        text += "\n";
    }
    text
}

/// A line that says no display is passed over, and so is a second one for the
/// same number.
fn parse(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for entry in text.lines().filter_map(parse_line) {
        if !entries.iter().any(|one| one.number == entry.number) {
            entries.push(entry);
        }
    }
    entries.sort_by_key(|entry| entry.number);
    entries
}

fn parse_line(line: &str) -> Option<Entry> {
    let (number, rest) = line.split_once('=')?;
    let number = number.trim().parse().ok()?;
    let rest = rest.trim();
    let (mode, name) = rest.split_once(' ').unwrap_or((rest, ""));
    let mode = parsec_idd_proto::modes::Mode::parse(mode).filter(|mode| mode.is_valid())?;
    let name = name.trim();
    (1..=MOST).contains(&number).then(|| Entry {
        number,
        mode: Mode {
            width: mode.width,
            height: mode.height,
            hz: mode.refresh_hz,
        },
        name: valid_name(name).then(|| name.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz }
    }

    fn entry(number: u32, mode: Mode, name: Option<&str>) -> Entry {
        Entry {
            number,
            mode,
            name: name.map(str::to_string),
        }
    }

    #[test]
    fn reads_what_it_writes() {
        let entries = [
            entry(1, mode(1920, 1080, 60), None),
            entry(2, mode(1284, 2778, 120), Some("Living = room 2")),
        ];
        assert_eq!(parse(&format(&entries)), entries);
        assert_eq!(parse(&format(&[])), []);

        let folder = std::env::temp_dir().join(format!("vdd-record-{}", std::process::id()));
        assert_eq!(read(&folder), []);
        write(&folder, &entries).unwrap();
        assert_eq!(read(&folder), entries);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn passes_over_what_is_no_display() {
        let text = "# 5 = 1920x1080@60\n0 = 1920x1080@60\n17 = 1920x1080@60\n3 = 10x10@60\n\
            x = 1920x1080@60\n4 = 1920x1080\n\n2=1280x720@60\n1 = 1600x900@60  \n2 = 800x600@60\n";
        let read = [
            entry(1, mode(1600, 900, 60), None),
            entry(2, mode(1280, 720, 60), None),
        ];
        assert_eq!(parse(text), read);
    }
}

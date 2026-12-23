//! KDE Plasma's virtual displays, from Plasma 6.3 on, on Wayland. KWin, its
//! compositor, makes them; no driver is installed.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod client;
mod keeper;
mod kwin;
pub mod modes;
mod permission;
mod record;
pub mod service;
mod shot;
mod wire;

#[cfg(test)]
mod fake;

pub use client::{Kwin, Offer};
pub use kwin::{Fault, KWin, Output, output_name};
pub use shot::capture;

/// How many displays a person may have, numbered from 1.
pub const MOST: u32 = 16;

/// The longest name a display may be given.
pub const LONGEST_NAME: usize = 64;

/// The name a display has for KWin, after its `Virtual-`: what KWin keeps its
/// mode and its place by, so it's never to change.
fn own_name(number: u32) -> String {
    format!("ParsecDisplay-{number}")
}

/// The number of the display of ours that KWin calls `output`.
fn number_of(output: &str) -> Option<u32> {
    let number = output
        .strip_prefix("Virtual-ParsecDisplay-")?
        .parse()
        .ok()?;
    // One of ours is written one way.
    ((1..=MOST).contains(&number) && output_name(&own_name(number)) == output).then_some(number)
}

/// The name a display shows people until it's given another.
fn shown_name(number: u32) -> String {
    format!("ParsecDisplay {number}")
}

/// Whether a display may be given this name.
pub fn valid_name(name: &str) -> bool {
    (1..=LONGEST_NAME).contains(&name.chars().count())
        && name.trim() == name
        && !name.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_its_displays_from_others() {
        assert_eq!(number_of("Virtual-ParsecDisplay-1"), Some(1));
        assert_eq!(number_of("Virtual-ParsecDisplay-16"), Some(16));
        // A virtual machine's own monitor among them.
        for other in [
            "Virtual-1",
            "DP-1",
            "Virtual-ParsecDisplay-",
            "Virtual-ParsecDisplay-0",
        ] {
            assert_eq!(number_of(other), None, "{other}");
        }
        assert_eq!(number_of("Virtual-ParsecDisplay-01"), None);
        assert_eq!(number_of("Virtual-ParsecDisplay-17"), None);
    }

    #[test]
    fn takes_names_of_one_line() {
        assert!(valid_name("Living room"));
        assert!(valid_name("Ph\u{f2}ng kh\u{e1}ch"));
        assert!(valid_name(&"x".repeat(LONGEST_NAME)));
        for odd in [
            "",
            " ",
            " a",
            "a ",
            "a\nb",
            "a\tb",
            &"x".repeat(LONGEST_NAME + 1),
        ] {
            assert!(!valid_name(odd), "{odd:?}");
        }
    }
}

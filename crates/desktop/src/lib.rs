//! Virtual displays of a Linux desktop, whose compositor makes them; no
//! driver is installed. A program's displays go with it, so a `vdd` in the
//! background has them all ([`service`]), and the command line and the app
//! ask it.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod client;
mod compositor;
mod gnome;
mod hyprland;
mod kde;
mod keeper;
pub mod modes;
mod record;
pub mod service;
pub mod unit;

pub use client::{About, Desktop, Offer, Scales, Watch};
pub use vdd_hyprland::Scale;

/// How many displays a person may have, numbered from 1.
pub const MOST: u32 = 16;

/// The longest name a display may be given.
pub const LONGEST_NAME: usize = 64;

/// The name a display has for a desktop that tells displays by theirs, and
/// keeps what it knows of each by that: it's never to change.
fn own_name(number: u32) -> String {
    format!("ParsecDisplay-{number}")
}

/// The number of the display with this name of ours.
fn number_of(own: &str) -> Option<u32> {
    let number = own.strip_prefix("ParsecDisplay-")?.parse().ok()?;
    // One of ours is written one way.
    ((1..=MOST).contains(&number) && own_name(number) == own).then_some(number)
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
        assert_eq!(number_of("ParsecDisplay-1"), Some(1));
        assert_eq!(number_of("ParsecDisplay-16"), Some(16));
        for other in ["DP-1", "", "-", "0", "01", "17", "+1"] {
            assert_eq!(number_of(&format!("ParsecDisplay-{other}")), None);
            assert_eq!(number_of(other), None, "{other}");
        }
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

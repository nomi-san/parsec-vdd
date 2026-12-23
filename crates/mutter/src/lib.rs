//! Mutter, the compositor of GNOME, from GNOME 50 on: its monitors, and
//! how they are arranged.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod arrange;
mod state;

pub use arrange::Place;
pub use state::{Area, Monitor, Settings, Shown, State, Timing};

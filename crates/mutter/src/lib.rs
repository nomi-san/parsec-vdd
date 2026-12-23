//! Mutter, the compositor of GNOME, from GNOME 50 on: its monitors, and
//! virtual ones of our own.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod arrange;
mod mutter;
mod state;

/// A made-up Mutter, for tests.
#[cfg(any(test, feature = "fake"))]
pub mod fake;

pub use arrange::Place;
pub use mutter::{Event, Lease, Mutter, Recording};
pub use state::{Area, Monitor, Settings, Shown, State, Timing};

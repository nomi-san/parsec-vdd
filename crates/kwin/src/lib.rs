//! KWin, the compositor of KDE Plasma, from Plasma 6.3 on, on Wayland: its
//! outputs, and virtual ones of our own.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod kwin;
mod modes;
pub mod permission;
mod shot;
mod wire;

/// A made-up KWin, for tests.
#[cfg(any(test, feature = "fake"))]
pub mod fake;

pub use kwin::{Fault, KWin, Output, output_name};
pub use modes::ONLY_RATE;
pub use shot::capture;

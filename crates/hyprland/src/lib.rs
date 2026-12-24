//! Hyprland, the tiling compositor, from 0.53 on: its outputs, and headless
//! ones of our own.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod commands;
mod hyprland;
mod instance;
mod scale;
mod shot;

/// A made-up Hyprland, for tests.
#[cfg(any(test, feature = "fake"))]
pub mod fake;

pub use hyprland::{Area, Change, Hyprland, Output};
pub use scale::Scale;

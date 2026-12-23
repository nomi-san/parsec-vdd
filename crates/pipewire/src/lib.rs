//! Pictures from PipeWire, which is how Linux desktops let programs see what
//! is on a display.
//!
//! Its library is opened when it's first needed: every desktop that has virtual
//! displays for us brings it, and what needs no picture needs no library.

#![cfg(target_os = "linux")]

mod library;
mod pod;

pub use library::picture;

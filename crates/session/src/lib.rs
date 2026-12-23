//! A Linux desktop session, as much of it as ParsecDisplay needs: its
//! sockets, its message bus and a person's folders.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

pub mod bus;
pub mod entry;
pub mod folders;
pub mod logfile;
pub mod menu;
mod socket;
pub mod tray;

pub use socket::{Socket, wait};

/// A picture, its pixels as RGBA, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Leave the terminal this program was started from, so that it outlives it.
/// Nothing to do for one that systemd started.
pub fn detach() {
    let _ = rustix::process::setsid();
}

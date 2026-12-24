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
pub mod wayland;

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

pub use socket::{Socket, wait};

/// Why a desktop's compositor didn't do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It refused, or can't: in words for a person.
    Refused(String),
    /// The connection is gone, or was never there.
    Lost(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(text) | Self::Lost(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Fault {}

/// A picture, its pixels as RGBA, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Where this program is. After an update the system calls the one that runs
/// deleted, and there is a new one in its place.
pub fn program() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(in_place)
}

fn in_place(path: PathBuf) -> PathBuf {
    match path.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
        Some(replaced) if !path.exists() => OsStr::from_bytes(replaced).into(),
        _ => path,
    }
}

/// Leave the terminal this program was started from, so that it outlives it.
/// Nothing to do for one that systemd started.
pub fn detach() {
    let _ = rustix::process::setsid();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_where_an_update_put_it() {
        let path = |path: &str| in_place(path.into());
        assert_eq!(
            path("/usr/bin/vdd (deleted)"),
            PathBuf::from("/usr/bin/vdd")
        );
        assert_eq!(path("/usr/bin/vdd"), PathBuf::from("/usr/bin/vdd"));
        // One that is really called so.
        let odd = std::env::temp_dir().join(format!("vdd-{} (deleted)", std::process::id()));
        std::fs::write(&odd, "").unwrap();
        assert_eq!(in_place(odd.clone()), odd);
        std::fs::remove_file(odd).unwrap();
    }
}

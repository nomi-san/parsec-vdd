//! A Linux desktop session, as much of it as ParsecDisplay needs: its
//! sockets, its message bus and a person's folders.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

pub mod bus;
pub mod folders;
mod socket;

pub use socket::{Socket, wait};

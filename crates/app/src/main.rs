//! ParsecDisplay: the tray and the window, for Parsec VDD and parsec-idd on
//! Windows, and for KDE Plasma's own virtual displays on Linux.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(any(windows, target_os = "linux"))]
mod ask;
#[cfg(any(windows, target_os = "linux"))]
mod assets;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod dialog;
#[cfg(windows)]
mod drivers;
#[cfg(windows)]
mod elevate;
#[cfg(windows)]
mod fallback;
#[cfg(windows)]
mod gfx;
#[cfg(any(windows, target_os = "linux"))]
mod home;
#[cfg(any(windows, target_os = "linux"))]
mod i18n;
#[cfg(windows)]
mod instance;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod menus;
#[cfg(windows)]
mod mirror;
#[cfg(windows)]
mod page;
#[cfg(windows)]
mod painter;
#[cfg(windows)]
mod pointer;
#[cfg(windows)]
mod prefs;
#[cfg(windows)]
mod rename;
#[cfg(windows)]
mod screenshot;
#[cfg(all(windows, debug_assertions))]
mod snapshot;
#[cfg(windows)]
mod tray;
#[cfg(any(windows, target_os = "linux"))]
mod update;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod wide;

fn main() {
    #[cfg(windows)]
    std::process::exit(app::run());
    #[cfg(target_os = "linux")]
    std::process::exit(linux::run());
    #[cfg(not(any(windows, target_os = "linux")))]
    eprintln!("ParsecDisplay runs on Windows and Linux only.");
}

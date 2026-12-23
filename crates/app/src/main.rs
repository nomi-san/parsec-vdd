//! ParsecDisplay: the tray and the window, for Parsec VDD and parsec-idd.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod ask;
#[cfg(windows)]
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
#[cfg(windows)]
mod home;
#[cfg(windows)]
mod i18n;
#[cfg(windows)]
mod instance;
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
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod view;
#[cfg(windows)]
mod wide;

fn main() {
    #[cfg(windows)]
    std::process::exit(app::run());
    #[cfg(not(windows))]
    eprintln!("ParsecDisplay runs on Windows only for now.");
}

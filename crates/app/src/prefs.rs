//! The per-user settings, in v1's key `HKCU\SOFTWARE\ParsecDisplay` so they
//! carry over, and starting with Windows through the Run key, as v1 did.
//! Restore and the fallback display are shared, in `vdd_core::settings`.

use std::ptr::null_mut;

use log::{info, warn};
use vdd_core::settings;
use windows_sys::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegDeleteKeyValueW,
    RegGetValueW, RegSetKeyValueW,
};

use crate::pointer::Keys;
use crate::wide::wide;

const KEY: &str = r"SOFTWARE\ParsecDisplay";
const RUN: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "ParsecDisplay";

fn get_u32(key: &str, name: &str) -> Option<u32> {
    let (key, name) = (wide(key), wide(name));
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: NUL-terminated names; `value` holds the size given.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut value).cast(),
            &mut size,
        )
    };
    (read == 0).then_some(value)
}

fn get_string(key: &str, name: &str) -> Option<String> {
    let (key, name) = (wide(key), wide(name));
    let mut size = 0u32;
    // SAFETY: asks only for the size.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    if read != 0 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: a buffer of the size asked for.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (read == 0).then(|| {
        let end = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    })
}

fn set_u32(key: &str, name: &str, value: u32) {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: NUL-terminated names and four bytes of data.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_DWORD,
            (&raw const value).cast(),
            size_of::<u32>() as u32,
        )
    };
}

fn set_string(key: &str, name: &str, value: &str) {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    // SAFETY: NUL-terminated names and a NUL-terminated value, its size in bytes.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    };
}

fn delete(key: &str, name: &str) {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: NUL-terminated names.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
}

pub fn keep_screen_on() -> bool {
    get_u32(KEY, "KeepScreenOn").is_some_and(|value| value != 0)
}

pub fn set_keep_screen_on(on: bool) {
    set_u32(KEY, "KeepScreenOn", u32::from(on));
    apply_keep_screen_on();
}

/// Keep the screen on, or let it go, from the calling thread: the app's own,
/// which lives as long as the app.
pub fn apply_keep_screen_on() {
    let flags = ES_CONTINUOUS
        | if keep_screen_on() {
            ES_DISPLAY_REQUIRED
        } else {
            0
        };
    // SAFETY: plain flags.
    unsafe { SetThreadExecutionState(flags) };
}

/// The language, as v1 saved it: by its name for itself, English when none
/// or one this build has no file for.
pub fn language() -> &'static str {
    get_string(KEY, "Language")
        .and_then(|name| crate::i18n::code_of(&name))
        .unwrap_or("en")
}

pub fn set_language(code: &str) {
    if let Some(name) = crate::i18n::name_of(code) {
        set_string(KEY, "Language", &name);
    }
}

/// The most pictures a second a mirror draws, where v1's setting says: v1
/// drew 30 without it, a mirror now as many as the display has.
pub fn mirroring_fps() -> Option<u32> {
    get_u32(KEY, "MirroringFPS").filter(|fps| *fps > 0)
}

/// Set the most pictures a second a mirror draws; with none, as many as the
/// display has.
pub fn set_mirroring_fps(fps: Option<u32>) {
    match fps {
        Some(fps) => set_u32(KEY, "MirroringFPS", fps),
        None => delete(KEY, "MirroringFPS"),
    }
}

/// Whether mirrors take their pictures straight from our own driver where
/// they may, and not by desktop duplication: unless set otherwise.
pub fn mirrors_directly() -> bool {
    get_u32(KEY, "MirrorDirectFrames").is_none_or(|value| value != 0)
}

pub fn set_mirrors_directly(directly: bool) {
    set_u32(KEY, "MirrorDirectFrames", directly.into());
}

/// The keys that bring the pointer back to its mirror, such as `Ctrl+Alt+Z`,
/// for someone who needs those for something else.
pub fn mirror_hotkey() -> Keys {
    let Some(text) = get_string(KEY, "MirrorHotkey") else {
        return Keys::default();
    };
    Keys::parse(&text).unwrap_or_else(|| {
        warn!("MirrorHotkey is no hotkey: {text}");
        Keys::default()
    })
}

pub fn run_on_startup() -> bool {
    get_string(RUN, NAME).is_some()
}

pub fn set_run_on_startup(on: bool) {
    if on {
        set_string(RUN, NAME, &startup_command());
    } else {
        delete(RUN, NAME);
    }
}

/// Point startup at this exe, in case it moved.
pub fn refresh_run_on_startup() {
    if run_on_startup() {
        set_string(RUN, NAME, &startup_command());
    }
}

fn startup_command() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    format!("\"{}\" -silent", exe.display())
}

/// v0.45, the release before v1, named the app ParsecVDisplay and kept its
/// settings under that name.
const V045_KEY: &str = r"SOFTWARE\ParsecVDisplay";

/// Carry older settings over where v2 says nothing of them yet, v1's before
/// v0.45's. v1 kept restore and the fallback display per user, v0.45 the
/// fallback display and keeping the screen on; v2 shares the first two.
pub fn carry_over() {
    for (old_key, old, key) in [
        (KEY, "RestoreDisplays", "restore"),
        (KEY, "FallbackDisplay", "fallback"),
        (V045_KEY, "FallbackDisplay", "fallback"),
    ] {
        if settings::is_set(key) {
            continue;
        }
        if let Some(value) = get_u32(old_key, old) {
            let value = settings::on_off(value != 0);
            if settings::set(key, value).is_ok() {
                info!("Carried over {old_key}\\{old}: {key} = {value}");
            }
        }
    }
    if get_u32(KEY, "KeepScreenOn").is_none()
        && let Some(value) = get_u32(V045_KEY, "KeepScreenOn")
    {
        set_u32(KEY, "KeepScreenOn", u32::from(value != 0));
        info!("Carried over v0.45's KeepScreenOn: {}", value != 0);
    }
}

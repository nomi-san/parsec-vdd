//! Message boxes, as v1 showed them.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE,
    MessageBoxW,
};

use crate::wide::wide;

const CAPTION: &str = "ParsecDisplay";

fn show(owner: Option<HWND>, text: &str, caption: &str, style: MESSAGEBOX_STYLE) -> i32 {
    let text = wide(text);
    let caption = wide(caption);
    // SAFETY: NUL-terminated strings; the owner is a live window or none.
    unsafe {
        MessageBoxW(
            owner.unwrap_or(std::ptr::null_mut()),
            text.as_ptr(),
            caption.as_ptr(),
            style | MB_SETFOREGROUND,
        )
    }
}

pub fn info(owner: Option<HWND>, caption: &str, text: &str) {
    show(owner, text, caption, MB_OK | MB_ICONINFORMATION);
}

pub fn warn(owner: Option<HWND>, text: &str) {
    show(owner, text, CAPTION, MB_OK | MB_ICONWARNING);
}

/// True when the person answers yes.
pub fn ask(owner: Option<HWND>, text: &str, warning: bool) -> bool {
    let icon = if warning {
        MB_ICONWARNING
    } else {
        MB_ICONINFORMATION
    };
    show(owner, text, CAPTION, MB_YESNO | icon) == IDYES
}

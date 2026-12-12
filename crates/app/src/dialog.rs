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

/// Ask for a file to open, with Windows' dialog; none when the person
/// cancels. `filter` pairs a name with its patterns, such as
/// `("EDID", "*.bin;*.edid")`.
pub fn open_file(owner: Option<HWND>, filter: &[(&str, &str)]) -> Option<std::path::PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    // Each pair NUL-separated, and the list NUL-terminated twice.
    let mut filter_text: Vec<u16> = Vec::new();
    for (name, patterns) in filter {
        for part in [*name, *patterns] {
            filter_text.extend(part.encode_utf16());
            filter_text.push(0);
        }
    }
    filter_text.push(0);
    let mut file = vec![0u16; 1024];
    let mut info = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner.unwrap_or(std::ptr::null_mut()),
        lpstrFilter: filter_text.as_ptr(),
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: `info` is filled in; its buffers outlive the call.
    if unsafe { GetOpenFileNameW(&mut info) } == 0 {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(String::from_utf16_lossy(&file[..len]).into())
}

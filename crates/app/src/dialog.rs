//! Message boxes, as v1 showed them.
//!
//! **While one of Windows' own dialogs or menus is up, this thread's windows
//! get no paint** ([`Quiet`]). The app shows them from inside its event
//! handler, and the window library can't serve a paint then: it puts the paint
//! off by asking for another, at once and without end. A dialog shows itself
//! the first time its thread has nothing to do, so with a paint due as it
//! opens it never shows, and the app waits on a box nobody sees; with one due
//! later the app takes a whole processor until the box is answered. Both
//! measured: the first froze the app after a refused driver install.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{RDW_INTERNALPAINT, RedrawWindow};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, EnumThreadWindows, IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
    MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE, MessageBoxW, WM_PAINT,
};
use windows_sys::core::BOOL;

use crate::wide::wide;

const CAPTION: &str = "ParsecDisplay";

/// For as long as it lives, a paint due to one of this thread's windows is
/// answered as Windows itself would, with nothing drawn, and never reaches the
/// window library; each window is asked for one paint after.
pub struct Quiet {
    windows: Vec<HWND>,
}

/// The name of this subclass among a window's.
const QUIET: usize = 0x5155_4945;

impl Quiet {
    pub fn new() -> Self {
        let mut windows: Vec<HWND> = Vec::new();
        // SAFETY: the list is the callback's for the call, which ends before
        // this returns.
        unsafe {
            EnumThreadWindows(
                GetCurrentThreadId(),
                Some(collect),
                (&raw mut windows) as LPARAM,
            );
        }
        // SAFETY: windows of this thread, just listed.
        windows
            .retain(|&window| unsafe { SetWindowSubclass(window, Some(unpainted), QUIET, 0) } != 0);
        Self { windows }
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        for &window in &self.windows {
            // SAFETY: a window this subclassed; for one gone meanwhile both
            // calls fail and do nothing.
            unsafe {
                RemoveWindowSubclass(window, Some(unpainted), QUIET);
                RedrawWindow(window, null(), null_mut(), RDW_INTERNALPAINT);
            }
        }
    }
}

unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
    // SAFETY: the list `Quiet::new` handed over, alive for the enumeration.
    unsafe { (*(list as *mut Vec<HWND>)).push(window) };
    1
}

unsafe extern "system" fn unpainted(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: the message as it came, for its own window: a paint to Windows'
    // default, which marks it done, anything else on to the window's own.
    unsafe {
        if message == WM_PAINT {
            DefWindowProcW(window, message, wparam, lparam)
        } else {
            DefSubclassProc(window, message, wparam, lparam)
        }
    }
}

fn show(owner: Option<HWND>, text: &str, caption: &str, style: MESSAGEBOX_STYLE) -> i32 {
    let text = wide(text);
    let caption = wide(caption);
    let _quiet = Quiet::new();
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
    let _quiet = Quiet::new();
    // SAFETY: `info` is filled in; its buffers outlive the call.
    if unsafe { GetOpenFileNameW(&mut info) } == 0 {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(String::from_utf16_lossy(&file[..len]).into())
}

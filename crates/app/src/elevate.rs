//! Running `vdd` as administrator, as v1 ran its own `-custom` helper: the
//! person answers Windows' prompt, the console stays hidden, and the caller
//! waits for the exit code. Call it off the window's thread.

use std::path::Path;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, HWND};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::wide::wide;

/// How an elevated run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Elevated {
    /// It ran, and exited with this code.
    Ran(u32),
    /// The person said no to Windows' prompt.
    Declined,
    /// It couldn't start.
    Failed(String),
}

/// What installing needs beside this exe: `vdd` itself, and the folder it takes
/// our own driver from.
pub const VDD: &str = "vdd.exe";
pub const DRIVER: &str = "driver";

/// The first of `parts` that isn't beside this exe. A program opened inside its
/// zip has none of them: Windows runs it alone, from a temporary folder.
pub fn missing(parts: &[&'static str]) -> Option<&'static str> {
    missing_beside(&std::env::current_exe().ok()?, parts)
}

fn missing_beside(exe: &Path, parts: &[&'static str]) -> Option<&'static str> {
    parts
        .iter()
        .copied()
        .find(|part| !exe.with_file_name(part).exists())
}

/// Run `vdd.exe`, beside this exe, with `args` as administrator, and wait for
/// it. `owner` is the window Windows' prompt belongs to, as a number so the
/// call can cross threads.
pub fn run_vdd(args: &[String], owner: usize) -> Elevated {
    let Some(vdd) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(VDD))
    else {
        return Elevated::Failed("Can't find vdd.exe".into());
    };
    if !vdd.is_file() {
        return Elevated::Failed(format!("{} is missing", vdd.display()));
    }
    let file = wide(&vdd.to_string_lossy());
    let verb = wide("runas");
    // The words are modes, numbers and names: none holds a space or a quote.
    let parameters = wide(&args.join(" "));
    // SAFETY: the shell asks for COM on the calling thread; undone below.
    let com = unsafe {
        CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    } >= 0;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: owner as HWND,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: `info` is filled in and its strings outlive the call.
    let started = unsafe { ShellExecuteExW(&mut info) } != 0;
    // SAFETY: plain calls; the process handle is ours to wait on and close.
    let ended = unsafe {
        if !started {
            let error = GetLastError();
            if error == ERROR_CANCELLED {
                Elevated::Declined
            } else {
                Elevated::Failed(std::io::Error::from_raw_os_error(error as i32).to_string())
            }
        } else if info.hProcess.is_null() {
            Elevated::Failed("No process to wait for".into())
        } else {
            WaitForSingleObject(info.hProcess, INFINITE);
            let mut code = 1;
            GetExitCodeProcess(info.hProcess, &mut code);
            CloseHandle(info.hProcess);
            Elevated::Ran(code)
        }
    };
    if com {
        // SAFETY: paired with the call above.
        unsafe { CoUninitialize() };
    }
    ended
}

#[cfg(test)]
mod tests {
    use super::{DRIVER, VDD, missing_beside};

    #[test]
    fn says_what_a_copy_lacks() {
        let folder = std::env::temp_dir().join(format!("pd-copy-{}", std::process::id()));
        let exe = folder.join("ParsecDisplay.exe");
        std::fs::create_dir_all(&folder).unwrap();
        // The app alone, as Windows runs it from inside a zip.
        assert_eq!(missing_beside(&exe, &[VDD, DRIVER]), Some(VDD));
        std::fs::write(folder.join(VDD), []).unwrap();
        assert_eq!(missing_beside(&exe, &[VDD, DRIVER]), Some(DRIVER));
        assert_eq!(missing_beside(&exe, &[VDD]), None);
        std::fs::create_dir(folder.join(DRIVER)).unwrap();
        assert_eq!(missing_beside(&exe, &[VDD, DRIVER]), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

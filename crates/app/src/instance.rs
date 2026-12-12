//! One app a session: starting it again shows the running one's window.

use std::ptr::null;
use std::thread;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForSingleObject,
};

use crate::wide::wide;

/// Not v1's name: `vdd` takes that one as v1's tray keeping displays.
const NAME: &str = r"Local\ParsecDisplay.App";

/// This session's app, held for as long as it runs.
pub struct Instance(HANDLE);

/// Claim the session; None when an app runs already, which is asked to show
/// its window.
pub fn claim() -> Option<Instance> {
    let name = wide(NAME);
    // SAFETY: an auto-reset event with default security and a NUL-terminated name.
    let handle = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
    if handle.is_null() {
        // Nothing to coordinate with: run.
        return Some(Instance(handle));
    }
    // SAFETY: reads this thread's last error, set by the call above.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: the event opened above.
        unsafe {
            SetEvent(handle);
            CloseHandle(handle);
        }
        return None;
    }
    Some(Instance(handle))
}

impl Instance {
    /// Call `show` each time the app is started again.
    pub fn listen(&self, show: impl Fn() + Send + 'static) {
        if self.0.is_null() {
            return;
        }
        let handle = self.0 as usize;
        thread::spawn(move || {
            // SAFETY: the event lives as long as the process.
            while unsafe { WaitForSingleObject(handle as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                show();
            }
        });
    }
}

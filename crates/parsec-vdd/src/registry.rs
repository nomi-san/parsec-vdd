//! The registry values the driver reads when its adapter starts: up to five
//! custom modes, and the GPU to render on.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};

/// The custom modes: subkeys `0` to `4`, each with DWORDs `width`, `height`
/// and `hz`.
pub const MODES_KEY: &str = r"SOFTWARE\Parsec\vdd";

/// How many custom modes the driver reads.
pub const MAX_CUSTOM_MODES: usize = 5;

/// The driver's own parameters, the GPU among them.
pub const PARAMETERS_KEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\ParsecVDA\Parameters";

/// A custom mode as the driver reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CustomMode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

/// The custom modes saved for the driver, in slot order.
pub fn custom_modes() -> Vec<CustomMode> {
    (0..MAX_CUSTOM_MODES)
        .filter_map(|slot| {
            let key = format!(r"{MODES_KEY}\{slot}");
            Some(CustomMode {
                width: read_dword(&key, "width")?,
                height: read_dword(&key, "height")?,
                hz: read_dword(&key, "hz")?,
            })
        })
        .collect()
}

/// The vendor the driver renders on when it starts (`PreferredRenderAdapterVendorId`):
/// none means the driver leaves it to Windows. NVIDIA is `0x10DE`, AMD `0x1002`,
/// Intel `0x8086`.
pub fn parent_gpu_vendor() -> Option<u32> {
    read_dword(PARAMETERS_KEY, "PreferredRenderAdapterVendorId").filter(|&vendor| vendor != 0)
}

fn read_dword(key: &str, value: &str) -> Option<u32> {
    let key = wide(key);
    let value = wide(value);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: NUL-terminated names; `data` holds the DWORD asked for.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut data).cast::<c_void>(),
            &mut size,
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

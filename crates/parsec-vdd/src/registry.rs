//! The registry values the driver reads: up to five custom modes, each time it
//! plugs a display, and the GPU to render on, when its adapter starts. Reading
//! needs nothing; writing needs administrator rights.

use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_OPTION_NON_VOLATILE,
    RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegGetValueW,
    RegOpenKeyExW, RegSetValueExW,
};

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
            custom_mode(
                read_dword(&key, "width")?,
                read_dword(&key, "height")?,
                read_dword(&key, "hz")?,
            )
        })
        .collect()
}

/// The mode a slot holds. **One with a zero is an empty slot**: it's no mode, and
/// ParsecVDisplay 0.45, which took a zero, had slots cleared so.
fn custom_mode(width: u32, height: u32, hz: u32) -> Option<CustomMode> {
    (width != 0 && height != 0 && hz != 0).then_some(CustomMode { width, height, hz })
}

/// The driver's switch for the parent GPU: it ships set, refusing any.
const DISABLE_CHANGE: &str = "DisablePreferredRenderAdapterChange";
const VENDOR_ID: &str = "PreferredRenderAdapterVendorId";

/// The vendor the driver renders on when it starts (`PreferredRenderAdapterVendorId`):
/// none means the driver leaves it to Windows. NVIDIA is `0x10DE`, AMD `0x1002`,
/// Intel `0x8086`.
pub fn parent_gpu_vendor() -> Option<u32> {
    read_dword(PARAMETERS_KEY, VENDOR_ID).filter(|&vendor| vendor != 0)
}

/// Save the custom modes into slots 0 on, and remove the slots after them,
/// as v1 did: an empty list removes them all. A display has the ones there were
/// when it was plugged: the driver reads them as Windows asks for its modes.
pub fn set_custom_modes(modes: &[CustomMode]) -> io::Result<()> {
    if modes.len() > MAX_CUSTOM_MODES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("at most {MAX_CUSTOM_MODES} custom modes"),
        ));
    }
    for slot in 0..MAX_CUSTOM_MODES {
        let path = format!(r"{MODES_KEY}\{slot}");
        match modes.get(slot) {
            Some(mode) => {
                let key = Key::create(&path)?;
                key.set_dword("width", mode.width)?;
                key.set_dword("height", mode.height)?;
                key.set_dword("hz", mode.hz)?;
            }
            None => delete_key(&path)?,
        }
    }
    Ok(())
}

/// Save the vendor the driver renders on when it starts; none leaves it to
/// Windows. The driver ships refusing any (`DisablePreferredRenderAdapterChange`
/// 1): a vendor lifts that, and none sets it back, as v1 did. The key is the
/// driver's, so it isn't made here: without the driver, this fails.
pub fn set_parent_gpu_vendor(vendor: Option<u32>) -> io::Result<()> {
    let key = Key::open(PARAMETERS_KEY)?;
    match vendor {
        None => {
            key.delete_value(VENDOR_ID)?;
            key.set_dword(DISABLE_CHANGE, 1)
        }
        Some(vendor) => {
            key.set_dword(DISABLE_CHANGE, 0)?;
            key.set_dword(VENDOR_ID, vendor)
        }
    }
}

/// A key open for writing, in the 64-bit view the driver reads.
struct Key(HKEY);

impl Key {
    fn create(path: &str) -> io::Result<Self> {
        let path = wide(path);
        let mut key = null_mut();
        // SAFETY: a NUL-terminated path; `key` takes the handle.
        check(unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_WOW64_64KEY,
                null(),
                &mut key,
                null_mut(),
            )
        })?;
        Ok(Self(key))
    }

    fn open(path: &str) -> io::Result<Self> {
        let path = wide(path);
        let mut key = null_mut();
        // SAFETY: a NUL-terminated path; `key` takes the handle.
        check(unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                0,
                KEY_SET_VALUE | KEY_WOW64_64KEY,
                &mut key,
            )
        })?;
        Ok(Self(key))
    }

    fn set_dword(&self, name: &str, value: u32) -> io::Result<()> {
        let name = wide(name);
        // SAFETY: an open key, a NUL-terminated name, and four bytes of data.
        check(unsafe {
            RegSetValueExW(
                self.0,
                name.as_ptr(),
                0,
                REG_DWORD,
                (&raw const value).cast::<u8>(),
                size_of::<u32>() as u32,
            )
        })
    }

    /// Remove a value; one already gone is fine.
    fn delete_value(&self, name: &str) -> io::Result<()> {
        let name = wide(name);
        // SAFETY: an open key and a NUL-terminated name.
        match unsafe { RegDeleteValueW(self.0, name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            status => check(status),
        }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key this opened, closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

/// Remove a key with no subkeys; one already gone is fine.
fn delete_key(path: &str) -> io::Result<()> {
    let path = wide(path);
    // SAFETY: a NUL-terminated path.
    match unsafe { RegDeleteKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), KEY_WOW64_64KEY, 0) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        status => check(status),
    }
}

fn check(status: WIN32_ERROR) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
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

#[cfg(test)]
mod tests {
    use super::{CustomMode, custom_mode};

    #[test]
    fn a_slot_cleared_with_zeros_is_empty() {
        let mode = CustomMode {
            width: 2560,
            height: 1440,
            hz: 120,
        };
        assert_eq!(custom_mode(2560, 1440, 120), Some(mode));
        for (width, height, hz) in [(0, 0, 0), (2560, 1440, 0), (0, 1440, 120), (2560, 0, 120)] {
            assert_eq!(custom_mode(width, height, hz), None);
        }
    }
}

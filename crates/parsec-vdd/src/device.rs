//! A handle on the driver's control interface and the requests it takes.

use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED,
    FILE_FLAG_WRITE_THROUGH, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, DeviceIoControl, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Threading::CreateEventW;
use windows_sys::core::GUID;

use crate::{ADD_REMOVE_TIMEOUT, INTERFACE_GUID, code};

/// How long a ping or a GPU switch may take.
const SHORT_TIMEOUT: Duration = Duration::from_secs(1);

/// How long the version request may take.
const VERSION_TIMEOUT: Duration = Duration::from_millis(100);

/// One open handle on the driver's control interface. Requests on it may come
/// from any thread: each carries its own event.
#[derive(Debug)]
pub struct Vdd {
    handle: HANDLE,
}

// SAFETY: the handle is a file handle, usable from any thread; every request
// waits on an event of its own.
unsafe impl Send for Vdd {}
// SAFETY: as above; nothing in `Vdd` changes after `open`.
unsafe impl Sync for Vdd {}

impl Vdd {
    /// Open the driver's control interface and ping once, as v1 did.
    pub fn open() -> io::Result<Self> {
        let path = interface_path()?;
        // SAFETY: `path` is a NUL-terminated wide string that outlives the call.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL
                    | FILE_FLAG_NO_BUFFERING
                    | FILE_FLAG_OVERLAPPED
                    | FILE_FLAG_WRITE_THROUGH,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let vdd = Self { handle };
        let _ = vdd.ping();
        Ok(vdd)
    }

    /// The keep-alive ping.
    pub fn ping(&self) -> io::Result<()> {
        self.control(code::UPDATE, &[], false, SHORT_TIMEOUT)
            .map(drop)
    }

    /// Add a display; answers its index.
    pub fn add(&self) -> io::Result<u32> {
        let index = self.control(code::ADD, &[], true, ADD_REMOVE_TIMEOUT)?;
        let _ = self.ping();
        Ok(index)
    }

    /// Remove the display at `index`.
    pub fn remove(&self, index: u32) -> io::Result<()> {
        let input = u16::try_from(index)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?
            .to_be_bytes();
        self.control(code::REMOVE, &input, false, ADD_REMOVE_TIMEOUT)?;
        let _ = self.ping();
        Ok(())
    }

    /// The driver's version, major and minor: 0.45 for driver 0.45.
    pub fn version(&self) -> io::Result<(u16, u16)> {
        let word = self.control(code::VERSION, &[], true, VERSION_TIMEOUT)?;
        Ok(((word >> 16) as u16, word as u16))
    }

    /// Render every display on the GPU with this LUID, `HighPart << 32 |
    /// LowPart`. Fails with `ERROR_NOT_FOUND` when no GPU has it.
    pub fn set_render_adapter(&self, luid: i64) -> io::Result<()> {
        let mut input = [0u8; 9];
        input[1..].copy_from_slice(&luid.to_le_bytes());
        self.control(code::SET_RENDER_ADAPTER, &input, false, SHORT_TIMEOUT)
            .map(drop)
    }

    /// Send one request with a 32-byte input and wait for it. A request still
    /// pending at the timeout is cancelled, and this returns only once the
    /// system no longer holds its buffers.
    fn control(&self, code: u32, input: &[u8], answer: bool, timeout: Duration) -> io::Result<u32> {
        let mut buffer = [0u8; 32];
        buffer[..input.len()].copy_from_slice(input);
        let mut output = 0u32;

        // SAFETY: a manual-reset event with no name and default security.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OVERLAPPED is plain data; zero is its starting state.
        let mut overlapped: OVERLAPPED = unsafe { zeroed() };
        overlapped.hEvent = event;

        let (output_ptr, output_len) = if answer {
            (&raw mut output as *mut c_void, size_of::<u32>() as u32)
        } else {
            (null_mut(), 0)
        };
        // SAFETY: the buffers and `overlapped` live on this frame, which waits
        // below until the request is done or cancelled and done.
        let sent = unsafe {
            DeviceIoControl(
                self.handle,
                code,
                buffer.as_ptr().cast(),
                buffer.len() as u32,
                output_ptr,
                output_len,
                null_mut(),
                &mut overlapped,
            )
        };
        let result = if sent == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            // Refused before it was queued: nothing is pending.
            Err(io::Error::last_os_error())
        } else {
            let mut transferred = 0u32;
            let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
            // SAFETY: the request above, on this handle.
            let done = unsafe {
                GetOverlappedResultEx(self.handle, &overlapped, &mut transferred, millis, 0)
            };
            if done != 0 {
                Ok(output)
            } else {
                let error = io::Error::last_os_error();
                // SAFETY: cancel the request, then wait until the system has
                // finished with it, so the buffers are free when we return.
                unsafe {
                    CancelIoEx(self.handle, &overlapped);
                    GetOverlappedResult(self.handle, &overlapped, &mut transferred, 1);
                }
                Err(error)
            }
        };
        // SAFETY: the event made above, no longer used by any request.
        unsafe { CloseHandle(event) };
        result
    }
}

impl Drop for Vdd {
    fn drop(&mut self) {
        // SAFETY: the handle `open` made; every request on it has finished.
        unsafe { CloseHandle(self.handle) };
    }
}

/// The path of the driver's control interface, NUL-terminated.
fn interface_path() -> io::Result<Vec<u16>> {
    let guid = GUID::from_u128(INTERFACE_GUID);
    // SAFETY: a set of present devices with the driver's interface.
    let set = unsafe {
        SetupDiGetClassDevsW(
            &guid,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if set == INVALID_HANDLE_VALUE as _ {
        return Err(io::Error::last_os_error());
    }

    let mut found = Err(io::Error::from(io::ErrorKind::NotFound));
    for index in 0.. {
        // SAFETY: plain data with its size filled in.
        let mut interface: SP_DEVICE_INTERFACE_DATA = unsafe { zeroed() };
        interface.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
        // SAFETY: `set` is open; `interface` is ours to fill.
        if unsafe { SetupDiEnumDeviceInterfaces(set, null(), &guid, index, &mut interface) } == 0 {
            break;
        }
        let mut size = 0u32;
        // SAFETY: asks only for the size.
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(set, &interface, null_mut(), 0, &mut size, null_mut())
        };
        if (size as usize) < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() {
            continue;
        }
        // 8-byte aligned storage for the variable-length detail.
        let mut storage = vec![0u64; (size as usize).div_ceil(8)];
        let detail = storage
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: `storage` holds at least `size` bytes, aligned for the struct.
        unsafe { (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 };
        // SAFETY: as above.
        let ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(set, &interface, detail, size, null_mut(), null_mut())
        };
        if ok != 0 {
            // SAFETY: the system wrote a NUL-terminated path inside `storage`.
            let path = unsafe {
                let start = (&raw const (*detail).DevicePath).cast::<u16>();
                let max = (size as usize - (start as usize - detail as usize)) / 2;
                let len = (0..max).take_while(|&i| *start.add(i) != 0).count();
                let mut path = std::slice::from_raw_parts(start, len).to_vec();
                path.push(0);
                path
            };
            found = Ok(path);
            break;
        }
    }
    // SAFETY: the set made above.
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    found
}

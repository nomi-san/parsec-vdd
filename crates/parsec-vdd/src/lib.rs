//! Parsec Virtual Display Driver (Parsec VDD, driver 0.45): its identity, its
//! control codes, the keep-alive ping and the registry parameters it reads
//! when its adapter starts. `docs/PARSEC_VDD_RE.md` describes the protocol.
//!
//! The driver's monitors belong to no handle: one ping from anyone keeps them
//! all, and about 1 s without one the driver starts removing them, one about
//! every 3 s, every one of them whatever pings come after. Whoever adds
//! displays must make sure something pings every [`PING_INTERVAL`].

use std::time::Duration;

/// The adapter's name in the device list.
pub const ADAPTER_NAME: &str = "Parsec Virtual Display Adapter";

/// The adapter's hardware ID.
pub const HARDWARE_ID: &str = r"Root\Parsec\VDA";

/// The code in each monitor's hardware ID, `MONITOR\PSCCDD0`.
pub const MONITOR_ID: &str = "PSCCDD0";

/// The control interface the driver registers, `{00b41627-04c4-429e-a26e-0265cf50c8fa}`.
pub const INTERFACE_GUID: u128 = 0x00b4_1627_04c4_429e_a26e_0265_cf50_c8fa;

/// How many displays v1 let a person add: half of the driver's 16, since
/// each one plugged lengthens the next plug.
pub const MAX_DISPLAYS: usize = 8;

/// A monitor's UID in its device instance ID is this plus its index.
pub const INDEX_BASE: u32 = 0x100;

/// How often to ping. The driver checks every 100 ms and removes the first
/// display about 1 s after the last ping.
pub const PING_INTERVAL: Duration = Duration::from_millis(100);

/// How long an add or a remove may take. The driver holds each one until
/// about 3 s after the previous one, and a remove cancelled during that hold
/// is lost, so wait well past it.
pub const ADD_REMOVE_TIMEOUT: Duration = Duration::from_secs(5);

/// The control codes, each `CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801..0x805,
/// METHOD_BUFFERED, access)` with a 32-byte input.
pub mod code {
    /// Add a display; answers its index. Read and write access.
    pub const ADD: u32 = 0x0022_E004;
    /// Remove the display whose index is a big-endian `u16` at bytes 0 and 1.
    pub const REMOVE: u32 = 0x0022_A008;
    /// The keep-alive ping.
    pub const UPDATE: u32 = 0x0022_A00C;
    /// The driver's version, `major << 16 | minor`. Read and write access.
    pub const VERSION: u32 = 0x0022_E010;
    /// Render every display on the GPU whose LUID is at bytes 1 to 8, byte 0
    /// zero. Windows moves them at once; the choice lasts until the adapter
    /// restarts. New in driver 0.45, never sent by Parsec's own host.
    pub const SET_RENDER_ADAPTER: u32 = 0x0022_A014;
}

#[cfg(windows)]
mod device;
#[cfg(windows)]
pub mod registry;

#[cfg(windows)]
pub use device::Vdd;

#[cfg(all(test, windows))]
mod tests {
    use windows_sys::Win32::System::Ioctl::{
        FILE_DEVICE_UNKNOWN, FILE_READ_ACCESS, FILE_WRITE_ACCESS, METHOD_BUFFERED,
    };

    // The SDK's CTL_CODE macro.
    const fn ctl_code(device: u32, function: u32, method: u32, access: u32) -> u32 {
        (device << 16) | (access << 14) | (function << 2) | method
    }

    #[test]
    fn codes_match_the_sdk() {
        let read_write = FILE_READ_ACCESS | FILE_WRITE_ACCESS;
        let code =
            |function, access| ctl_code(FILE_DEVICE_UNKNOWN, function, METHOD_BUFFERED, access);
        assert_eq!(super::code::ADD, code(0x801, read_write));
        assert_eq!(super::code::REMOVE, code(0x802, FILE_WRITE_ACCESS));
        assert_eq!(super::code::UPDATE, code(0x803, FILE_WRITE_ACCESS));
        assert_eq!(super::code::VERSION, code(0x804, read_write));
        assert_eq!(
            super::code::SET_RENDER_ADAPTER,
            code(0x805, FILE_WRITE_ACCESS)
        );
    }
}

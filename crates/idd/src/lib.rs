//! parsec-idd: an indirect display adapter whose monitors Windows composes
//! desktops for, plugged through a control interface (`parsec-idd-proto`).
//! The driver shows the pictures nowhere. What wants them duplicates the
//! display, as any, or asks the driver for them (`frames`).
//!
//! A user-mode driver. Windows' driver host loads this library and calls the
//! user-mode framework's entry point, which the framework's stub library
//! carries and exports; that binds to the framework and calls
//! [`DriverEntry`]. From there the framework and the indirect display class
//! call back into `driver`, `monitor` and `swapchain`. **A callback never
//! unwinds into Windows' code**: each is a plain C function, so a panic ends
//! the host process, which Windows starts again.

#![cfg(windows)]

mod driver;
mod ffi;
mod file;
mod frames;
mod log;
mod monitor;
mod swapchain;

use ffi::{NTSTATUS, PCUNICODE_STRING, PDRIVER_OBJECT, ULONG};

/// The oldest indirect display class this driver runs on: 1.3, Windows 10
/// 1809's. Older ones start an adapter only for a driver Microsoft signed, and
/// 1.3 is the first an older class's table of sizes comes from. The GPU to
/// render on can be named from 1.4. The class's stub reads it.
#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
#[used]
pub static IddMinimumVersionRequired: ULONG = 3;

/// The driver's entry, called by the framework's own once it has bound.
///
/// # Safety
///
/// Called by the framework, with its own driver object and registry path.
#[allow(non_snake_case)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn DriverEntry(
    driver: PDRIVER_OBJECT,
    registry: PCUNICODE_STRING,
) -> NTSTATUS {
    log::install();
    // SAFETY: the framework's own arguments, passed on.
    unsafe { driver::entry(driver, registry) }
}

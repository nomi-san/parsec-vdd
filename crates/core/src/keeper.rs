//! Keeping Parsec VDD's displays alive, and knowing whether something does.
//! A process that pings the driver holds a named event while it does: the
//! service and the app hold [`EVENT`], and v1's tray held an event under its
//! app ID.

use std::io;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parsec_vdd::{PING_INTERVAL, Vdd};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, GetCurrentProcess,
    GetProcessInformation, INFINITE, OpenEventW, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    ProcessPowerThrottling, SetProcessInformation, SetWaitableTimer, TIMER_ALL_ACCESS,
    WaitForSingleObject,
};

use crate::wide::to_wide;

/// Ping `vdd` every [`PING_INTERVAL`] until `stop` is set, on a timer the
/// system neither coarsens nor stretches. The caller holds a [`Mark`].
pub fn keep_alive(vdd: &Vdd, stop: &AtomicBool) -> io::Result<()> {
    keep_timers_honoured();
    let ticker = Ticker::new(PING_INTERVAL)?;
    while !stop.load(Ordering::Relaxed) {
        let _ = vdd.ping();
        ticker.wait();
    }
    Ok(())
}

/// A high-resolution waitable timer: its waits keep their time whatever
/// timer resolution the process has, where a `Sleep` lands on the system's
/// tick, about 15.6 ms by default.
#[derive(Debug)]
pub struct Ticker {
    timer: HANDLE,
    /// Relative, in 100 ns units.
    due: i64,
}

// SAFETY: a waitable timer's handle may be used from any thread.
unsafe impl Send for Ticker {}

impl Ticker {
    pub fn new(period: Duration) -> io::Result<Self> {
        let due = -i64::try_from(period.as_nanos() / 100).unwrap_or(i64::MAX);
        // SAFETY: an unnamed timer with default security.
        let mut timer = unsafe {
            CreateWaitableTimerExW(
                null(),
                null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        if timer.is_null() {
            // Windows 10 before 1803 has no high-resolution timer.
            // SAFETY: as above.
            timer = unsafe { CreateWaitableTimerExW(null(), null(), 0, TIMER_ALL_ACCESS) };
        }
        if timer.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { timer, due })
    }

    /// Wait one period from now.
    pub fn wait(&self) {
        // SAFETY: the timer made in `new`, a relative due time, no routine.
        let set = unsafe { SetWaitableTimer(self.timer, &self.due, 0, None, null(), 0) != 0 };
        if set {
            // SAFETY: as above.
            unsafe { WaitForSingleObject(self.timer, INFINITE) };
        } else {
            // Never spin: wait on a plain sleep instead.
            std::thread::sleep(Duration::from_nanos(self.due.unsigned_abs() * 100));
        }
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        // SAFETY: the timer made in `new`.
        unsafe { CloseHandle(self.timer) };
    }
}

/// **Opt this process out of Windows 11's timer-resolution throttling**: from
/// Windows 11 the system drops a raised timer resolution for a process it
/// takes to be out of sight, one with no window of its own or a minimized one,
/// so a wait that leans on the resolution lands on the default tick, about
/// 15.6 ms, where it asked for 1.
///
/// The state is read and this one mechanism added to it, since a set replaces
/// it whole. False where the system has no such state or refused it.
pub fn keep_timers_honoured() -> bool {
    let size = size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    // SAFETY: this process's pseudo-handle and a structure of the size given.
    let read = unsafe {
        GetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw mut state).cast(),
            size,
        )
    };
    if read == 0 {
        return false;
    }
    state.ControlMask |= PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    state.StateMask &= !PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    // SAFETY: as above.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size,
        ) != 0
    }
}

/// The event a v2 keeper holds, in the namespace every session shares.
pub const EVENT: &str = r"Global\ParsecDisplay.Keeper";

/// The event v1's tray held while it ran, and pinged.
const V1_APP_EVENT: &str = "QpHOX8IBUHBznGtqk9xm1";

/// `SYNCHRONIZE`, the least access that proves the event exists.
const SYNCHRONIZE: u32 = 0x0010_0000;

/// Something holds a keeper's event.
pub fn running() -> bool {
    exists(EVENT) || exists(V1_APP_EVENT)
}

fn exists(name: &str) -> bool {
    let name = to_wide(name);
    // SAFETY: a NUL-terminated name.
    let handle = unsafe { OpenEventW(SYNCHRONIZE, 0, name.as_ptr()) };
    if handle.is_null() {
        // One another account made, which this one may not open, is still there.
        // SAFETY: reads this thread's last error.
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    // SAFETY: the handle opened above.
    unsafe { CloseHandle(handle) };
    true
}

/// The keeper's event, held for as long as this lives.
#[derive(Debug)]
pub struct Mark(HANDLE);

impl Mark {
    /// Hold [`EVENT`] while pinging the driver.
    pub fn hold() -> io::Result<Self> {
        let name = to_wide(EVENT);
        // SAFETY: a NUL-terminated name, default security.
        let handle = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        // SAFETY: the handle `hold` made.
        unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    /// Five 20 ms waits on the default 15.6 ms tick would take about 156 ms.
    #[test]
    fn a_ticker_keeps_a_finer_time_than_the_tick() {
        let ticker = super::Ticker::new(Duration::from_millis(20)).unwrap();
        let start = Instant::now();
        for _ in 0..5 {
            ticker.wait();
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(95) && elapsed < Duration::from_millis(150),
            "{elapsed:?}"
        );
    }

    #[test]
    fn opts_out_of_timer_throttling() {
        assert!(super::keep_timers_honoured());
    }
}

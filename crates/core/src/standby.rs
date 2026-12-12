//! Hearing the machine go into modern standby and come out of it. A service
//! gets no suspend notice for modern standby, only for sleep and
//! hibernation; Windows writes Kernel-Power events 506 and 507 to the System
//! log instead, and a subscription hears them about a second after they're
//! written.

use std::ffi::c_void;
use std::io;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::System::EventLog::{
    EVT_HANDLE, EVT_SUBSCRIBE_NOTIFY_ACTION, EVT_VARIANT, EvtClose, EvtCreateRenderContext,
    EvtRender, EvtRenderContextValues, EvtRenderEventValues, EvtSubscribe,
    EvtSubscribeActionDeliver, EvtSubscribeToFutureEvents, EvtVarTypeFileTime, EvtVarTypeUInt16,
    EvtVarTypeUInt32,
};
use windows_sys::Win32::System::Power::{
    CallNtPowerInformation, SYSTEM_POWER_CAPABILITIES, SystemPowerCapabilities,
};

use crate::wide::to_wide;

/// An edge of modern standby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standby {
    Enter,
    /// Out of standby, for a person or a wake.
    Exit,
    /// Out of standby only to sleep, hibernate or shut down: what comes
    /// next is the sleep notice or the shutdown.
    ExitToSleep,
}

/// Event 507's reason when standby ends only for sleep, hibernation or
/// shutdown: "Sleep, Hibernate, or Shutdown".
const TO_SLEEP: u32 = 20;

/// The machine sleeps in modern standby rather than S3.
pub fn is_modern() -> bool {
    // SAFETY: plain data, filled in below.
    let mut capabilities: SYSTEM_POWER_CAPABILITIES = unsafe { zeroed() };
    // SAFETY: no input; the output is a structure of the size given.
    let status = unsafe {
        CallNtPowerInformation(
            SystemPowerCapabilities,
            null(),
            0,
            (&raw mut capabilities).cast(),
            size_of::<SYSTEM_POWER_CAPABILITIES>() as u32,
        )
    };
    status == 0 && capabilities.AoAc
}

/// Now, as a FILETIME: the clock the System log stamps its events with.
pub fn system_time() -> u64 {
    /// 1601 to 1970, in 100 ns units.
    const EPOCH: u64 = 116_444_736_000_000_000;
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    EPOCH + (since.as_nanos() / 100) as u64
}

/// The System log subscription, heard until dropped.
#[derive(Debug)]
pub struct Subscription(EVT_HANDLE);

type Notify = dyn Fn(Standby, u64) + Send + Sync;

struct Context {
    /// Renders an event's ID, the time it was logged, and its reason.
    render: EVT_HANDLE,
    notify: Box<Notify>,
}

/// Call `notify` at each edge of modern standby with the time Windows
/// logged it, a FILETIME, from a thread of the system's. One subscription
/// hears both edges, so they come in the order they were logged.
pub fn subscribe(
    notify: impl Fn(Standby, u64) + Send + Sync + 'static,
) -> io::Result<Subscription> {
    let paths = [
        to_wide("Event/System/EventID"),
        to_wide("Event/System/TimeCreated/@SystemTime"),
        to_wide("Event/EventData/Data[@Name='Reason']"),
    ];
    let paths = paths.each_ref().map(|path| path.as_ptr());
    // SAFETY: NUL-terminated paths, as many as given.
    let render = unsafe {
        EvtCreateRenderContext(paths.len() as u32, paths.as_ptr(), EvtRenderContextValues)
    };
    if render == 0 {
        return Err(io::Error::last_os_error());
    }
    // Kept for the life of the process: a callback may still be running as
    // the subscription closes.
    let context: &'static Context = Box::leak(Box::new(Context {
        render,
        notify: Box::new(notify),
    }));
    let channel = to_wide("System");
    let query = to_wide(
        "*[System[Provider[@Name='Microsoft-Windows-Kernel-Power'] \
         and (EventID=506 or EventID=507)]]",
    );
    // SAFETY: NUL-terminated channel and query; the context outlives the
    // subscription.
    let handle = unsafe {
        EvtSubscribe(
            0,
            null_mut(),
            channel.as_ptr(),
            query.as_ptr(),
            0,
            (&raw const *context).cast(),
            Some(deliver),
            EvtSubscribeToFutureEvents,
        )
    };
    if handle == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Subscription(handle))
}

unsafe extern "system" fn deliver(
    action: EVT_SUBSCRIBE_NOTIFY_ACTION,
    context: *const c_void,
    event: EVT_HANDLE,
) -> u32 {
    if action != EvtSubscribeActionDeliver {
        return 0;
    }
    // SAFETY: the context `subscribe` leaked for this subscription.
    let context = unsafe { &*context.cast::<Context>() };
    // Room for the three values; u64s, for their alignment.
    let mut buffer = [0u64; 32];
    let mut used = 0;
    let mut count = 0;
    // SAFETY: the context's render handle, the delivered event, a buffer of
    // the size given.
    let rendered = unsafe {
        EvtRender(
            context.render,
            event,
            EvtRenderEventValues,
            size_of_val(&buffer) as u32,
            buffer.as_mut_ptr().cast(),
            &mut used,
            &mut count,
        )
    } != 0;
    if !rendered || count < 3 {
        return 0;
    }
    // SAFETY: EvtRender wrote `count` values at the buffer's start.
    let values = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<EVT_VARIANT>(), 3) };
    if values[0].Type != EvtVarTypeUInt16 as u32 {
        return 0;
    }
    let reason = if values[2].Type == EvtVarTypeUInt32 as u32 {
        // SAFETY: a value of the type just checked.
        Some(unsafe { values[2].Anonymous.UInt32Val })
    } else {
        None
    };
    // SAFETY: as above.
    let edge = match unsafe { values[0].Anonymous.UInt16Val } {
        506 => Standby::Enter,
        507 if reason == Some(TO_SLEEP) => Standby::ExitToSleep,
        507 => Standby::Exit,
        _ => return 0,
    };
    let logged = if values[1].Type == EvtVarTypeFileTime as u32 {
        // SAFETY: as above.
        unsafe { values[1].Anonymous.FileTimeVal }
    } else {
        system_time()
    };
    (context.notify)(edge, logged);
    0
}

impl Drop for Subscription {
    fn drop(&mut self) {
        // SAFETY: the subscription `subscribe` opened.
        unsafe { EvtClose(self.0) };
    }
}

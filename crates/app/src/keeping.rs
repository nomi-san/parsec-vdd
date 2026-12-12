//! Keeping Parsec VDD's displays from the app when no service does: the
//! portable build. The app asks the service manager now and then and keeps
//! only while the service doesn't run.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use log::{info, warn};
use vdd_core::standby::{self, Standby, Subscription};
use vdd_core::upkeep::{Control, Options, Upkeep};
use windows_sys::Win32::System::Power::{
    DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, PowerRegisterSuspendResumeNotification,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOPPED,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
};

use crate::wide::wide;

/// How long a sleep notice waits for the displays to go out.
const SUSPEND_WAIT: Duration = Duration::from_secs(5);

/// The keeper the sleep notices go to, while the app keeps.
static CONTROL: Mutex<Option<Control>> = Mutex::new(None);

#[derive(Default)]
pub struct Keeping {
    upkeep: Option<Upkeep>,
    registered: bool,
    /// Modern standby as the System log tells it, as the service hears it:
    /// the sleep and wake notices alone don't match it on Windows 10.
    standby: Option<Subscription>,
}

impl Keeping {
    pub fn is_keeping(&self) -> bool {
        self.upkeep.is_some()
    }

    /// Keep when the service doesn't, and stop when it does.
    pub fn check(&mut self) {
        let service = service_running();
        if service && self.upkeep.is_some() {
            info!("The service runs: the displays are its to keep");
            self.stop(false);
        } else if !service && self.upkeep.is_none() {
            self.start();
        }
    }

    fn start(&mut self) {
        match Upkeep::start(Options {
            state: local_folder(),
        }) {
            Ok(upkeep) => {
                *CONTROL.lock().unwrap_or_else(PoisonError::into_inner) = Some(upkeep.control());
                let control = upkeep.control();
                match standby::subscribe(move |edge, at| {
                    match edge {
                        Standby::Enter => info!("Entering modern standby"),
                        Standby::Exit => info!("Leaving modern standby"),
                        Standby::ExitToSleep => info!("Leaving modern standby to sleep"),
                    }
                    control.standby(edge, at);
                }) {
                    Ok(subscription) => self.standby = Some(subscription),
                    Err(error) => warn!("Can't hear modern standby in the System log ({error})"),
                }
                self.upkeep = Some(upkeep);
                self.register();
                info!("No service runs: the app keeps Parsec VDD's displays");
            }
            Err(error) => warn!("Can't keep Parsec VDD's displays ({error})"),
        }
    }

    /// Stop keeping; with `unplug` the displays go first, newest first.
    pub fn stop(&mut self, unplug: bool) {
        *CONTROL.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.standby = None;
        if let Some(upkeep) = self.upkeep.take() {
            upkeep.stop(unplug);
        }
    }

    /// Hear the sleep and resume notices, as v1 did, for the life of the app.
    fn register(&mut self) {
        if self.registered {
            return;
        }
        let parameters: &'static DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS =
            Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
                Callback: Some(on_power),
                Context: null_mut(),
            }));
        let mut handle = null_mut();
        // SAFETY: the parameters live as long as the process; `handle` takes
        // the registration, which is kept as long.
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                (&raw const *parameters).cast_mut().cast(),
                &mut handle,
            )
        };
        if result == 0 {
            self.registered = true;
        } else {
            warn!("Can't hear sleep and resume notices (error {result})");
        }
    }
}

unsafe extern "system" fn on_power(_: *const c_void, kind: u32, _: *const c_void) -> u32 {
    let control = CONTROL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let Some(control) = control else {
        return 0;
    };
    match kind {
        PBT_APMSUSPEND => {
            info!("Going to sleep");
            let start = Instant::now();
            let out = control.suspend(SUSPEND_WAIT);
            info!(
                "Sleep notice answered after {} ms, displays {}",
                start.elapsed().as_millis(),
                if out { "out" } else { "still going out" }
            );
        }
        PBT_APMRESUMEAUTOMATIC => {
            info!("Woke");
            control.resume();
        }
        PBT_APMRESUMESUSPEND => {
            info!("Woke by a person");
            control.resume();
        }
        _ => {}
    }
    0
}

/// The service is there and not stopped: it keeps, or is about to, or is
/// unplugging before it stops.
pub fn service_running() -> bool {
    let name = wide("ParsecDisplay");
    // SAFETY: this machine's service database, opened and closed here.
    unsafe {
        let manager = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if manager.is_null() {
            return false;
        }
        let service = OpenServiceW(manager, name.as_ptr(), SERVICE_QUERY_STATUS);
        let mut running = false;
        if !service.is_null() {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            if QueryServiceStatus(service, &mut status) != 0 {
                running = status.dwCurrentState != SERVICE_STOPPED;
            }
            CloseServiceHandle(service);
        }
        CloseServiceHandle(manager);
        running
    }
}

/// The app's own folder, `%LOCALAPPDATA%\ParsecDisplay`, for its log and its
/// record of the displays it keeps.
pub fn local_folder() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("ParsecDisplay");
    std::fs::create_dir_all(&folder).ok()?;
    Some(folder)
}

//! `vdd service`: the Windows service that keeps Parsec VDD's displays,
//! started by the service manager; and `vdd service install`, `remove` and
//! `status`.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};

use log::{error, info, warn};
use vdd_core::standby::{self, Standby};
use vdd_core::upkeep::{Control, Options, Upkeep};
use vdd_core::{logfile, settings};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_CALL_NOT_IMPLEMENTED,
    ERROR_FAILED_SERVICE_CONTROLLER_CONNECT, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_EXISTS, ERROR_SERVICE_MARKED_FOR_DELETE,
    ERROR_SERVICE_NOT_ACTIVE, INVALID_HANDLE_VALUE, LocalFree, NO_ERROR,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
    OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfigW, QueryServiceStatusEx, RegisterServiceCtrlHandlerExW, SC_ACTION,
    SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE,
    SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_POWEREVENT, SERVICE_ACCEPT_SHUTDOWN,
    SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
    SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, SERVICE_CONTROL_INTERROGATE,
    SERVICE_CONTROL_POWEREVENT, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP,
    SERVICE_DEMAND_START, SERVICE_DESCRIPTIONW, SERVICE_DISABLED, SERVICE_ERROR_NORMAL,
    SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_CONFIG,
    SERVICE_QUERY_STATUS, SERVICE_REQUIRED_PRIVILEGES_INFOW, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
    SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW,
    StartServiceW,
};
use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_SERVICE_HANDLE, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    PBT_POWERSETTINGCHANGE,
};
use windows_sys::core::{GUID, PWSTR};

const NAME: &str = "ParsecDisplay";
const DESCRIPTION: &str = "Keeps Parsec VDD's virtual displays: pings the driver, unplugs the \
    displays before sleep and plugs them back after, and brings them back at startup.";
/// The account it runs as: no more rights than the service needs.
const ACCOUNT: &str = r"NT AUTHORITY\LocalService";
/// It hears modern standby in the System log.
const DEPENDS_ON: &[&str] = &["EventLog"];
/// The only privileges its process keeps.
const PRIVILEGES: &[&str] = &["SeChangeNotifyPrivilege", "SeCreateGlobalPrivilege"];
/// How long a suspend notice waits for the displays to be out. The system
/// gives a sleep notice about 2 s; the rest goes on after the wake.
const SUSPEND_WAIT: Duration = Duration::from_secs(5);
/// The log's size before it starts over.
const LOG_LIMIT: u64 = 1 << 20;

/// The settings folder: every user may add and change files, but not
/// subfolders; the service only reads it.
pub const SETTINGS_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200ab;;;BU)\
    (A;OIIO;0x1301bf;;;BU)(A;OICI;0x1200a9;;;LS)";
/// The service's own folder, for its log and its record: only it and
/// administrators may change it, every user may read it.
const SERVICE_SDDL: &str =
    "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;LS)(A;OICI;0x1200a9;;;BU)";

const USAGE: &str = "\
vdd service install  - Install and start the service that keeps Parsec VDD's displays
                        (as administrator)
            remove   - Stop and remove the service (as administrator)
            status   - Show the service's state and its latest log lines";

pub fn main(args: &[String]) -> Result<i32, String> {
    match args.first().map(String::as_str) {
        None => run(),
        Some("install") => install(),
        Some("remove" | "uninstall") => remove(),
        Some("status") => status(),
        Some(other) => {
            println!("Invalid service command '{other}'");
            println!("{USAGE}");
            Ok(0)
        }
    }
}

/// The service's own folder, `service` in the settings folder.
fn folder() -> Option<PathBuf> {
    settings::folder().map(|folder| folder.join("service"))
}

// ---- Running, under the service manager ----

struct Service {
    status: Status,
    control: Control,
    stop: Sender<bool>,
    /// Display off and on stand in for modern standby.
    display_state: bool,
}

static SERVICE: OnceLock<Service> = OnceLock::new();

/// Hand the process to the service manager; returns when the service stops.
fn run() -> Result<i32, String> {
    let mut name = wide(NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: a table ended by an empty entry, alive until the call returns.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } != 0 {
        return Ok(0);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT as i32) {
        Err(format!(
            "This is the {NAME} service, which Windows starts. To install it: vdd service install"
        ))
    } else {
        Err(format!("The service couldn't start ({error})."))
    }
}

unsafe extern "system" fn service_main(_count: u32, _args: *mut PWSTR) {
    let name = wide(NAME);
    // SAFETY: a NUL-terminated name; the handler lives as long as the process.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), null()) };
    if handle.is_null() {
        return;
    }
    let status = Status(handle);
    status.set(SERVICE_START_PENDING, 0, 5_000);

    let folder = folder().filter(|folder| folder.is_dir());
    if let Some(folder) = &folder {
        let _ = logfile::install(&folder.join("service.log"), LOG_LIMIT);
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        error!("{panic}");
        log::logger().flush();
        default_hook(panic);
        // Let the service manager restart it.
        std::process::abort();
    }));
    if folder.is_none() {
        warn!("No service folder; run vdd service install to make it");
    }

    let upkeep = match Upkeep::start(Options { state: folder }) {
        Ok(upkeep) => upkeep,
        Err(failure) => {
            error!("Can't start keeping ({failure})");
            status.stopped(failure.raw_os_error().unwrap_or(1) as u32);
            return;
        }
    };
    let control = upkeep.control();
    let subscription = standby::subscribe({
        let control = control.clone();
        move |edge, at| {
            match edge {
                Standby::Enter => info!("Entering modern standby"),
                Standby::Exit => info!("Leaving modern standby"),
                Standby::ExitToSleep => info!("Leaving modern standby to sleep"),
            }
            control.standby(edge, at);
        }
    });
    let display_state = match &subscription {
        Ok(_) => false,
        Err(failure) => {
            warn!("Can't hear modern standby in the System log ({failure})");
            standby::is_modern() && listen_to_display_state(handle)
        }
    };
    let (stop, stopping) = mpsc::channel();
    let _ = SERVICE.set(Service {
        status,
        control,
        stop,
        display_state,
    });
    status.set(
        SERVICE_RUNNING,
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_POWEREVENT,
        0,
    );

    let unplug = stopping.recv().unwrap_or(false);
    drop(subscription);
    upkeep.stop(unplug);
    log::logger().flush();
    status.stopped(NO_ERROR);
}

/// Display off and on, for modern standby when the System log can't be
/// heard. They come to [`handler`] as power setting changes.
fn listen_to_display_state(handle: SERVICE_STATUS_HANDLE) -> bool {
    // SAFETY: this service's status handle, a setting GUID of the system's.
    let registered = unsafe {
        RegisterPowerSettingNotification(
            handle,
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_SERVICE_HANDLE,
        )
    } != 0;
    if registered {
        info!("Taking display off and on for modern standby");
    }
    registered
}

unsafe extern "system" fn handler(
    control: u32,
    event: u32,
    data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    let Some(service) = SERVICE.get() else {
        return if control == SERVICE_CONTROL_INTERROGATE {
            NO_ERROR
        } else {
            ERROR_CALL_NOT_IMPLEMENTED
        };
    };
    match control {
        SERVICE_CONTROL_STOP => {
            info!("Stop asked");
            service.status.set(SERVICE_STOP_PENDING, 0, 30_000);
            let _ = service.stop.send(true);
        }
        SERVICE_CONTROL_SHUTDOWN => {
            info!("Windows is shutting down");
            service.status.set(SERVICE_STOP_PENDING, 0, 2_000);
            let _ = service.stop.send(false);
        }
        SERVICE_CONTROL_POWEREVENT => service.power(event, data),
        SERVICE_CONTROL_INTERROGATE => {}
        _ => return ERROR_CALL_NOT_IMPLEMENTED,
    }
    NO_ERROR
}

impl Service {
    fn power(&self, event: u32, data: *mut c_void) {
        match event {
            PBT_APMSUSPEND => {
                info!("Going to sleep");
                let start = Instant::now();
                let out = self.control.suspend(SUSPEND_WAIT);
                info!(
                    "Sleep notice answered after {} ms, displays {}",
                    start.elapsed().as_millis(),
                    if out { "out" } else { "still going out" }
                );
            }
            PBT_APMRESUMEAUTOMATIC => {
                info!("Woke");
                self.control.resume();
            }
            PBT_APMRESUMESUSPEND => {
                info!("Woke by a person");
                self.control.resume();
            }
            PBT_POWERSETTINGCHANGE if self.display_state && !data.is_null() => {
                // SAFETY: the system's setting change, for this event.
                let setting = unsafe { &*data.cast::<POWERBROADCAST_SETTING>() };
                if same(&setting.PowerSetting, &GUID_CONSOLE_DISPLAY_STATE)
                    && setting.DataLength >= 1
                {
                    match setting.Data[0] {
                        0 => {
                            info!("Display off");
                            self.control.standby(Standby::Enter, standby::system_time());
                        }
                        1 => {
                            info!("Display on");
                            self.control.standby(Standby::Exit, standby::system_time());
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

/// The service manager's handle for this service's state.
#[derive(Clone, Copy)]
struct Status(SERVICE_STATUS_HANDLE);

// SAFETY: the status handle may be used from any thread.
unsafe impl Send for Status {}
// SAFETY: as above.
unsafe impl Sync for Status {}

static CHECKPOINT: AtomicU32 = AtomicU32::new(0);

impl Status {
    fn set(self, state: SERVICE_STATUS_CURRENT_STATE, accepted: u32, wait_hint: u32) {
        self.report(state, accepted, wait_hint, NO_ERROR);
    }

    fn stopped(self, exit_code: u32) {
        self.report(SERVICE_STOPPED, 0, 0, exit_code);
    }

    fn report(
        self,
        state: SERVICE_STATUS_CURRENT_STATE,
        accepted: u32,
        wait_hint: u32,
        exit_code: u32,
    ) {
        let pending = state == SERVICE_START_PENDING || state == SERVICE_STOP_PENDING;
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: accepted,
            dwWin32ExitCode: exit_code,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: if pending {
                CHECKPOINT.fetch_add(1, Ordering::Relaxed) + 1
            } else {
                0
            },
            dwWaitHint: wait_hint,
        };
        // SAFETY: this service's status handle and a filled-in status.
        unsafe { SetServiceStatus(self.0, &status) };
    }
}

// ---- install, remove, status ----

fn install() -> Result<i32, String> {
    let exe =
        std::env::current_exe().map_err(|failure| format!("Can't find vdd.exe ({failure})."))?;
    if !protected(&exe) {
        println!(
            "Warning: {} is outside Program Files and Windows. Whoever can change it there can \
             run code as the service.",
            exe.display()
        );
    }
    let command = format!("\"{}\" service", exe.display());
    let manager = ScHandle::manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    let service = create(&manager, &command)?;
    configure(&service)?;
    secure(
        &settings::folder().ok_or("ProgramData isn't set.")?,
        SETTINGS_SDDL,
    )?;
    secure(&folder().ok_or("ProgramData isn't set.")?, SERVICE_SDDL)?;
    if query(&service)?.dwCurrentState != SERVICE_STOPPED {
        println!("Restarting the running service...");
        stop(&service)?;
    }
    // SAFETY: an open service; no arguments.
    if unsafe { StartServiceW(service.0, 0, null()) } == 0 {
        let failure = io::Error::last_os_error();
        if failure.raw_os_error() != Some(ERROR_SERVICE_ALREADY_RUNNING as i32) {
            return Err(format!(
                "Installed, but the service didn't start ({failure})."
            ));
        }
    }
    let state = wait_while(&service, SERVICE_START_PENDING, Duration::from_secs(10))?;
    if state != SERVICE_RUNNING {
        return Err(format!(
            "Installed, but the service is {}; see its log.",
            state_name(state)
        ));
    }
    println!("Installed and started the {NAME} service, running as {ACCOUNT}.");
    Ok(0)
}

/// Make the service, or point the one there at this exe.
fn create(manager: &ScHandle, command: &str) -> Result<ScHandle, String> {
    let name = wide(NAME);
    let command = wide(command);
    let depends = multi(DEPENDS_ON);
    let account = wide(ACCOUNT);
    let password = wide("");
    // SAFETY: NUL-terminated strings and a double-NUL list that outlive the call.
    let handle = unsafe {
        CreateServiceW(
            manager.0,
            name.as_ptr(),
            name.as_ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            command.as_ptr(),
            null(),
            null_mut(),
            depends.as_ptr(),
            account.as_ptr(),
            password.as_ptr(),
        )
    };
    if !handle.is_null() {
        return Ok(ScHandle(handle));
    }
    let failure = io::Error::last_os_error();
    match failure.raw_os_error().map(|code| code as u32) {
        Some(ERROR_SERVICE_EXISTS) => {
            let service = ScHandle::service(manager, SERVICE_ALL_ACCESS)?
                .ok_or_else(|| "The service went away while installing.".to_string())?;
            // SAFETY: as above.
            let changed = unsafe {
                ChangeServiceConfigW(
                    service.0,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    command.as_ptr(),
                    null(),
                    null_mut(),
                    depends.as_ptr(),
                    account.as_ptr(),
                    password.as_ptr(),
                    name.as_ptr(),
                )
            };
            if changed == 0 {
                return Err(refused(io::Error::last_os_error()));
            }
            Ok(service)
        }
        Some(ERROR_SERVICE_MARKED_FOR_DELETE) => Err(
            "The old service is still being removed: close the Services window, or restart \
             Windows, and install again."
                .into(),
        ),
        _ => Err(refused(failure)),
    }
}

/// Its description, restarts after a failure, and its privileges.
fn configure(service: &ScHandle) -> Result<(), String> {
    let mut description = wide(DESCRIPTION);
    let description = SERVICE_DESCRIPTIONW {
        lpDescription: description.as_mut_ptr(),
    };
    let mut actions = [2_000, 2_000, 10_000].map(|delay| SC_ACTION {
        Type: SC_ACTION_RESTART,
        Delay: delay,
    });
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 24 * 60 * 60,
        lpRebootMsg: null_mut(),
        lpCommand: null_mut(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    let flag = SERVICE_FAILURE_ACTIONS_FLAG {
        fFailureActionsOnNonCrashFailures: 1,
    };
    let mut privileges = multi(PRIVILEGES);
    let privileges = SERVICE_REQUIRED_PRIVILEGES_INFOW {
        pmszRequiredPrivileges: privileges.as_mut_ptr(),
    };
    let levels: [(u32, *const c_void); 4] = [
        (SERVICE_CONFIG_DESCRIPTION, (&raw const description).cast()),
        (SERVICE_CONFIG_FAILURE_ACTIONS, (&raw const failure).cast()),
        (
            SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
            (&raw const flag).cast(),
        ),
        (
            SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
            (&raw const privileges).cast(),
        ),
    ];
    for (level, info) in levels {
        // SAFETY: each level with its own structure, alive for the call.
        if unsafe { ChangeServiceConfig2W(service.0, level, info) } == 0 {
            return Err(refused(io::Error::last_os_error()));
        }
    }
    Ok(())
}

/// Make `path` a folder if it isn't one, and give it `sddl`'s owner and
/// rights. A link in its place is refused: rights set through one would
/// land on whatever it points at.
pub fn secure(path: &Path, sddl: &str) -> Result<(), String> {
    match std::fs::create_dir(path) {
        Ok(()) => {}
        Err(failure) if failure.kind() == io::ErrorKind::AlreadyExists => {}
        Err(failure) => return Err(format!("Can't make {} ({failure}).", path.display())),
    }
    let name = wide_path(path);
    // SAFETY: a NUL-terminated path; the link itself is opened, never its target.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            READ_CONTROL | WRITE_DAC | WRITE_OWNER,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(format!(
            "Can't secure {} ({}); delete it and install again.",
            path.display(),
            io::Error::last_os_error()
        ));
    }
    // SAFETY: plain data, filled in by the call.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle opened above.
    let read = unsafe { GetFileInformationByHandle(handle, &mut info) } != 0;
    let folder = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0
        && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0;
    let result = if !read || !folder {
        Err(format!(
            "{} is a link or a file, not a folder; delete it and install again.",
            path.display()
        ))
    } else {
        apply(handle, sddl).map_err(|failure| {
            format!(
                "Can't secure {} ({failure}); delete it and install again.",
                path.display()
            )
        })
    };
    // SAFETY: the handle opened above.
    unsafe { CloseHandle(handle) };
    result
}

/// Set `sddl`'s owner and protected rights on an open folder.
fn apply(handle: *mut c_void, sddl: &str) -> io::Result<()> {
    let text = wide(sddl);
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: a NUL-terminated SDDL; `descriptor` takes a LocalAlloc'd answer.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl: *mut ACL = null_mut();
    let mut owner: PSID = null_mut();
    // SAFETY: the descriptor made above; the answers point into it.
    let result = unsafe {
        if GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) == 0
            || GetSecurityDescriptorOwner(descriptor, &mut owner, &mut defaulted) == 0
        {
            Err(io::Error::last_os_error())
        } else {
            match SetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                owner,
                null_mut(),
                dacl,
                null(),
            ) {
                NO_ERROR => Ok(()),
                code => Err(io::Error::from_raw_os_error(code as i32)),
            }
        }
    };
    // SAFETY: the descriptor made above, no longer used.
    unsafe { LocalFree(descriptor) };
    result
}

/// Under Program Files or Windows, where only administrators may write.
fn protected(exe: &Path) -> bool {
    ["ProgramFiles", "ProgramFiles(x86)", "SystemRoot"]
        .into_iter()
        .filter_map(std::env::var_os)
        .any(|root| {
            exe.to_string_lossy()
                .to_ascii_lowercase()
                .starts_with(&format!(
                    "{}\\",
                    root.to_string_lossy().to_ascii_lowercase()
                ))
        })
}

fn remove() -> Result<i32, String> {
    let manager = ScHandle::manager(SC_MANAGER_CONNECT)?;
    let Some(service) = ScHandle::service(&manager, SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE)?
    else {
        println!("The {NAME} service isn't installed.");
        return Ok(0);
    };
    if query(&service)?.dwCurrentState != SERVICE_STOPPED {
        println!("Stopping the service; it unplugs its displays first...");
        stop(&service)?;
    }
    // SAFETY: an open service.
    if unsafe { DeleteService(service.0) } == 0 {
        let failure = io::Error::last_os_error();
        if failure.raw_os_error() != Some(ERROR_SERVICE_MARKED_FOR_DELETE as i32) {
            return Err(refused(failure));
        }
    }
    println!("Removed the {NAME} service.");
    Ok(0)
}

/// Stop the service and wait for it.
fn stop(service: &ScHandle) -> Result<(), String> {
    // SAFETY: plain data, filled in by the call.
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: an open service; `status` takes the answer.
    if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } == 0 {
        let failure = io::Error::last_os_error();
        if failure.raw_os_error() != Some(ERROR_SERVICE_NOT_ACTIVE as i32) {
            return Err(refused(failure));
        }
    }
    // Unplugging takes about 3 s a display past the first.
    let state = wait_while(service, SERVICE_STOP_PENDING, Duration::from_secs(60))?;
    if state == SERVICE_STOPPED {
        Ok(())
    } else {
        Err(format!(
            "The service didn't stop; it's {}.",
            state_name(state)
        ))
    }
}

/// Wait while the service is in `state`, at most `limit`; its state after.
fn wait_while(
    service: &ScHandle,
    state: SERVICE_STATUS_CURRENT_STATE,
    limit: Duration,
) -> Result<SERVICE_STATUS_CURRENT_STATE, String> {
    let start = Instant::now();
    loop {
        let now = query(service)?.dwCurrentState;
        if now != state || start.elapsed() > limit {
            return Ok(now);
        }
        thread::sleep(Duration::from_millis(250));
    }
}

fn status() -> Result<i32, String> {
    let manager = ScHandle::manager(SC_MANAGER_CONNECT)?;
    let Some(service) = ScHandle::service(&manager, SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG)?
    else {
        println!("Service: not installed (vdd service install)");
        return Ok(1);
    };
    let status = query(&service)?;
    let running = status.dwCurrentState == SERVICE_RUNNING;
    if running {
        println!("Service: running ({NAME}, process {})", status.dwProcessId);
    } else {
        println!("Service: {} ({NAME})", state_name(status.dwCurrentState));
    }
    if let Some((start, account, path)) = config(&service) {
        println!("Start:   {start}, as {account}");
        println!("Path:    {path}");
    }
    if let Some(log) = folder().map(|folder| folder.join("service.log")) {
        println!("Log:     {}", log.display());
        if let Ok(text) = std::fs::read_to_string(&log) {
            let lines: Vec<&str> = text.lines().collect();
            for line in &lines[lines.len().saturating_sub(10)..] {
                println!("    {line}");
            }
        }
    }
    Ok(if running { 0 } else { 1 })
}

fn query(service: &ScHandle) -> Result<SERVICE_STATUS_PROCESS, String> {
    // SAFETY: plain data, filled in by the call.
    let mut status: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
    let mut needed = 0;
    // SAFETY: an open service; `status` holds the size given.
    let read = unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            (&raw mut status).cast(),
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        )
    };
    if read == 0 {
        return Err(refused(io::Error::last_os_error()));
    }
    Ok(status)
}

/// Its start type, account and command.
fn config(service: &ScHandle) -> Option<(&'static str, String, String)> {
    let mut needed = 0;
    // SAFETY: asks only for the size.
    unsafe { QueryServiceConfigW(service.0, null_mut(), 0, &mut needed) };
    // u64s, for the structure's alignment.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    let config = buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    // SAFETY: a buffer of the size asked for.
    if unsafe { QueryServiceConfigW(service.0, config, needed, &mut needed) } == 0 {
        return None;
    }
    // SAFETY: filled in by the call; its strings point into the buffer.
    let config = unsafe { &*config };
    let start = match config.dwStartType {
        SERVICE_AUTO_START => "automatic",
        SERVICE_DEMAND_START => "manual",
        SERVICE_DISABLED => "disabled",
        _ => "other",
    };
    // SAFETY: NUL-terminated strings in the buffer.
    let (account, path) = unsafe {
        (
            from_wide_ptr(config.lpServiceStartName),
            from_wide_ptr(config.lpBinaryPathName),
        )
    };
    Some((start, account, path))
}

fn state_name(state: SERVICE_STATUS_CURRENT_STATE) -> &'static str {
    match state {
        SERVICE_STOPPED => "stopped",
        SERVICE_START_PENDING => "starting",
        SERVICE_STOP_PENDING => "stopping",
        SERVICE_RUNNING => "running",
        _ => "paused",
    }
}

fn refused(failure: io::Error) -> String {
    if failure.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
        "Run this as administrator.".into()
    } else {
        format!("The service manager refused ({failure}).")
    }
}

/// A service manager or service handle, closed when dropped.
struct ScHandle(SC_HANDLE);

impl ScHandle {
    fn manager(access: u32) -> Result<Self, String> {
        // SAFETY: this machine's active database.
        let handle = unsafe { OpenSCManagerW(null(), null(), access) };
        if handle.is_null() {
            Err(refused(io::Error::last_os_error()))
        } else {
            Ok(Self(handle))
        }
    }

    /// The service, or None when it isn't installed.
    fn service(manager: &Self, access: u32) -> Result<Option<Self>, String> {
        let name = wide(NAME);
        // SAFETY: an open manager and a NUL-terminated name.
        let handle = unsafe { OpenServiceW(manager.0, name.as_ptr(), access) };
        if !handle.is_null() {
            return Ok(Some(Self(handle)));
        }
        let failure = io::Error::last_os_error();
        if failure.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) {
            Ok(None)
        } else {
            Err(refused(failure))
        }
    }
}

impl Drop for ScHandle {
    fn drop(&mut self) {
        // SAFETY: a handle this opened.
        unsafe { CloseServiceHandle(self.0) };
    }
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// Strings as a double-NUL list.
pub fn multi(items: &[&str]) -> Vec<u16> {
    let mut list: Vec<u16> = items.iter().flat_map(|item| wide(item)).collect();
    list.push(0);
    list
}

/// SAFETY: `text` is null or a NUL-terminated string.
unsafe fn from_wide_ptr(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut end = 0;
    // SAFETY: up to the NUL, as promised.
    while unsafe { *text.add(end) } != 0 {
        end += 1;
    }
    // SAFETY: the `end` characters just read.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, end) })
}

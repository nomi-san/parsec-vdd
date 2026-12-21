//! `vdd driver install` and `remove`: parsec-idd's package and its device,
//! through Windows' own setup calls, as administrator.
//!
//! **The exit code says how it went**, for the app and the setup, which run
//! this hidden and can't read what it prints: 0 when done, 3010 when done and
//! Windows must restart, as its own installers answer, else the error Windows
//! gave.

use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use parsec_idd::{ADAPTER_NAME, HARDWARE_ID, OLDEST_BUILD};
use vdd_core::pnp::{self, DISPLAY_CLASS};
use vdd_core::{DeviceState, settings};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    DICD_GENERATE_ID, DIF_REGISTERDEVICE, DiUninstallDevice, HDEVINFO, INSTALLFLAG_FORCE,
    SP_DEVINFO_DATA, SPDRP_HARDWAREID, SUOI_FORCEDELETE, SetupDiCallClassInstaller,
    SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW,
    SetupDiSetDeviceRegistryPropertyW, SetupUninstallOEMInfW, UpdateDriverForPlugAndPlayDevicesW,
};
use windows_sys::Win32::Foundation::{
    CERT_E_UNTRUSTEDROOT, ERROR_ACCESS_DENIED, ERROR_AUTHENTICODE_PUBLISHER_NOT_TRUSTED,
    ERROR_AUTHENTICODE_TRUST_NOT_ESTABLISHED, ERROR_DRIVER_STORE_ADD_FAILED,
    ERROR_ENVVAR_NOT_FOUND, ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE, ERROR_INVALID_PARAMETER,
    ERROR_NO_CATALOG_FOR_OEM_INF, ERROR_OLD_WIN_VERSION, ERROR_SUCCESS,
    ERROR_SUCCESS_REBOOT_REQUIRED, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::UI::Shell::IsUserAnAdmin;

use crate::service::{SETTINGS_SDDL, multi, secure, wide, wide_path};

/// The package's files, as `scripts/package-idd.sh` leaves them.
const INF: &str = "parsec-idd.inf";
const FILES: [&str; 3] = [INF, "parsec-idd.cat", "parsec_idd.dll"];

/// The driver's own folder: any user may change its settings file, and the
/// driver host's account, LocalService, reads it.
const IDD_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;BU)\
    (A;OICI;0x1200a9;;;LS)";

/// How long the device may take to start once its driver is in.
const START: Duration = Duration::from_secs(15);

const USAGE: &str = "\
vdd driver install [FOLDER] [--if-newer]
                             - Install parsec-idd, or update it, from FOLDER:
                               without it, the one named driver beside vdd.exe;
                               with --if-newer, only when the installed one is
                               older or not working (as administrator)
vdd driver remove            - Remove parsec-idd and its displays (as administrator)
Both exit with 0 when done, 3010 when done and Windows must restart, else the
error Windows gave.";

/// The exit code that says Windows must restart to finish.
const RESTART: i32 = ERROR_SUCCESS_REBOOT_REQUIRED as i32;

/// Why nothing was installed or removed: the error Windows gave, or the one of
/// its errors that says it, which is the exit code; and the words printed.
#[derive(Debug)]
struct Refusal {
    code: u32,
    text: String,
}

impl Refusal {
    fn new(code: u32, text: impl Into<String>) -> Self {
        Self {
            code,
            text: text.into(),
        }
    }
}

pub fn main(args: &[String]) -> Result<i32, String> {
    let done = match args.first().map(String::as_str) {
        Some("install") => install_args(&args[1..])
            .and_then(|(folder, if_newer)| as_administrator().map(|()| (folder, if_newer)))
            .and_then(|(folder, if_newer)| install(folder, if_newer)),
        Some("remove") => as_administrator().and_then(|()| remove()),
        _ => {
            println!("{USAGE}");
            return Ok(0);
        }
    };
    Ok(done.unwrap_or_else(|refusal| {
        println!("Error: {}", refusal.text);
        refusal.code.cast_signed()
    }))
}

/// `install`'s words: a folder, `--if-newer`, both or neither.
fn install_args(args: &[String]) -> Result<(Option<PathBuf>, bool), Refusal> {
    let (mut folder, mut if_newer) = (None, false);
    for arg in args {
        match arg.as_str() {
            "--if-newer" => if_newer = true,
            other if folder.is_none() && !other.starts_with("--") => {
                folder = Some(PathBuf::from(other));
            }
            other => {
                return Err(Refusal::new(
                    ERROR_INVALID_PARAMETER,
                    format!("Unexpected '{other}' after install.\n{USAGE}"),
                ));
            }
        }
    }
    Ok((folder, if_newer))
}

fn as_administrator() -> Result<(), Refusal> {
    // SAFETY: a plain query.
    if unsafe { IsUserAnAdmin() } == 0 {
        return Err(Refusal::new(
            ERROR_ACCESS_DENIED,
            "Run this as administrator.",
        ));
    }
    Ok(())
}

fn install(folder: Option<PathBuf>, if_newer: bool) -> Result<i32, Refusal> {
    // Before anything is made: Windows itself would only say it found no
    // driver for this device.
    if let Some(build) = windows_build().filter(|build| *build < OLDEST_BUILD) {
        return Err(Refusal::new(
            ERROR_OLD_WIN_VERSION,
            format!(
                "{ADAPTER_NAME} needs Windows 10 1809 (build {OLDEST_BUILD}) or later; this is build {build}."
            ),
        ));
    }
    let folder = match folder {
        Some(folder) => folder,
        None => std::env::current_exe()
            .map_err(|failure| {
                Refusal::new(
                    ERROR_FILE_NOT_FOUND,
                    format!("Can't find vdd.exe ({failure})."),
                )
            })?
            .with_file_name("driver"),
    };
    // Windows takes the INF by its full path alone.
    let folder = std::path::absolute(&folder).unwrap_or(folder);
    if let Some(missing) = FILES.iter().find(|file| !folder.join(file).is_file()) {
        return Err(Refusal::new(
            ERROR_FILE_NOT_FOUND,
            format!("No {missing} in {}.", folder.display()),
        ));
    }
    if if_newer {
        // A working driver as new as the package stays: installing it again
        // would restart the adapter and could bring Windows' trust prompt.
        let status = pnp::device_status(HARDWARE_ID);
        let installed = status.version.as_deref().and_then(version_numbers);
        let package = std::fs::read(folder.join(INF))
            .ok()
            .and_then(|inf| inf_version(&inf));
        if status.state == DeviceState::Ok
            && let (Some(installed), Some(package)) = (installed, package)
            && installed >= package
        {
            println!(
                "{ADAPTER_NAME} {} is installed and working; the package's {} isn't newer, so \
                 it stays.",
                dotted(installed),
                dotted(package)
            );
            return Ok(0);
        }
    }

    let settings = settings::folder()
        .ok_or_else(|| Refusal::new(ERROR_ENVVAR_NOT_FOUND, "ProgramData isn't set."))?;
    let unsecured = |text| Refusal::new(ERROR_GEN_FAILURE, text);
    secure(&settings, SETTINGS_SDDL).map_err(unsecured)?;
    secure(&settings.join("idd"), IDD_SDDL).map_err(unsecured)?;

    let made = if pnp::device_status(HARDWARE_ID).state == DeviceState::NotInstalled {
        Some(Device::make()?)
    } else {
        None
    };
    let restart = match put_driver(&folder.join(INF)) {
        Ok(restart) => restart,
        Err(why) => {
            // Not a device with no driver, which Windows would keep asking for.
            if let Some(device) = made {
                device.uninstall();
            }
            return Err(why);
        }
    };
    if restart {
        println!("Installed. Restart Windows to finish.");
        return Ok(RESTART);
    }
    let until = Instant::now() + START;
    loop {
        let status = pnp::device_status(HARDWARE_ID);
        if status.state == DeviceState::Ok {
            println!(
                "Installed {ADAPTER_NAME} {}.",
                status.version.unwrap_or_default()
            );
            return Ok(0);
        }
        if Instant::now() > until {
            return Err(Refusal::new(
                ERROR_GEN_FAILURE,
                format!(
                    "Installed, but {ADAPTER_NAME} didn't start: {}.",
                    status.state
                ),
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// A driver version's four numbers, as `2.0.26354.851`.
fn version_numbers(text: &str) -> Option<[u16; 4]> {
    let mut numbers = [0; 4];
    let mut parts = text.trim().split('.');
    for number in &mut numbers {
        *number = parts.next()?.trim().parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn dotted(numbers: [u16; 4]) -> String {
    numbers.map(|number| number.to_string()).join(".")
}

/// The version an INF's `DriverVer = date,version` line gives, its text one
/// byte a character or two.
fn inf_version(inf: &[u8]) -> Option<[u16; 4]> {
    let narrow: Vec<u8> = inf.iter().copied().filter(|byte| *byte != 0).collect();
    String::from_utf8_lossy(&narrow).lines().find_map(|line| {
        let line = line.split(';').next().unwrap_or_default();
        let (key, value) = line.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("DriverVer") {
            return None;
        }
        version_numbers(value.split(',').nth(1)?)
    })
}

/// Windows' build number, from its version key: the version calls answer
/// what the program's manifest claims instead. None where it can't be read.
fn windows_build() -> Option<u32> {
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let value = wide("CurrentBuildNumber");
    let mut text = [0u16; 16];
    let mut size = u32::try_from(size_of_val(&text)).ok()?;
    // SAFETY: NUL-terminated names; a buffer of `size` bytes, which the call
    // sets to what it wrote.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let written = &text[..usize::try_from(size).ok()? / 2];
    String::from_utf16(written)
        .ok()?
        .trim_end_matches('\0')
        .trim()
        .parse()
        .ok()
}

/// Put the package in Windows' store and on the device; whether Windows must
/// restart for it.
fn put_driver(inf: &Path) -> Result<bool, Refusal> {
    let (id, path) = (wide(HARDWARE_ID), wide_path(inf));
    let mut restart = 0;
    // SAFETY: NUL-terminated strings; `restart` takes the answer.
    let done = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            null_mut(),
            id.as_ptr(),
            path.as_ptr(),
            INSTALLFLAG_FORCE,
            &mut restart,
        )
    };
    if done == 0 {
        return Err(refused("install the driver"));
    }
    Ok(restart != 0)
}

fn remove() -> Result<i32, Refusal> {
    let mut restart = false;
    let devices = Device::all()?;
    let found = !devices.is_empty();
    for device in devices {
        restart |= device
            .uninstall()
            .ok_or_else(|| refused("remove the device"))?;
    }
    let packages = packages();
    for package in &packages {
        let name = wide(package);
        // SAFETY: a NUL-terminated name.
        if unsafe { SetupUninstallOEMInfW(name.as_ptr(), SUOI_FORCEDELETE, null()) } == 0 {
            return Err(refused(&format!("remove the package {package}")));
        }
    }
    if !found && packages.is_empty() {
        println!("{ADAPTER_NAME} isn't installed.");
    } else if restart {
        println!("Removed {ADAPTER_NAME}. Restart Windows to finish.");
        return Ok(RESTART);
    } else {
        println!("Removed {ADAPTER_NAME}.");
    }
    Ok(0)
}

/// The driver's packages in Windows' store, by their names there (`oemN.inf`):
/// this version's and any before it.
fn packages() -> Vec<String> {
    let Some(windows) = std::env::var_os("SystemRoot") else {
        return Vec::new();
    };
    let Ok(files) = std::fs::read_dir(Path::new(&windows).join("INF")) else {
        return Vec::new();
    };
    files
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?.to_ascii_lowercase();
            let ours = name.starts_with("oem")
                && name.ends_with(".inf")
                && is_ours(&std::fs::read(file.path()).ok()?);
            ours.then_some(name)
        })
        .collect()
}

/// An INF of this driver's: it names the hardware ID, as one byte a character
/// or two.
fn is_ours(inf: &[u8]) -> bool {
    let narrow: Vec<u8> = inf.iter().copied().filter(|byte| *byte != 0).collect();
    String::from_utf8_lossy(&narrow).lines().any(|line| {
        let line = line.split(';').next().unwrap_or_default();
        line.split([',', '='])
            .any(|word| word.trim() == HARDWARE_ID)
    })
}

/// A device of the driver's, present or not, in a set of its own.
struct Device {
    set: HDEVINFO,
    data: SP_DEVINFO_DATA,
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the set this owns.
        unsafe { SetupDiDestroyDeviceInfoList(self.set) };
    }
}

fn no_data() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    }
}

impl Device {
    /// Make the device, which has no driver yet.
    fn make() -> Result<Self, Refusal> {
        // SAFETY: the display adapters' class.
        let set = unsafe { SetupDiCreateDeviceInfoList(&DISPLAY_CLASS, null_mut()) };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return Err(refused("make the device"));
        }
        let mut device = Self {
            set,
            data: no_data(),
        };
        let (class, ids) = (wide("Display"), multi(&[HARDWARE_ID]));
        // SAFETY: the set made above, NUL-terminated strings, and a list of
        // IDs of the size given in bytes.
        let made = unsafe {
            SetupDiCreateDeviceInfoW(
                set,
                class.as_ptr(),
                &DISPLAY_CLASS,
                null(),
                null_mut(),
                DICD_GENERATE_ID,
                &mut device.data,
            ) != 0
                && SetupDiSetDeviceRegistryPropertyW(
                    set,
                    &mut device.data,
                    SPDRP_HARDWAREID,
                    ids.as_ptr().cast(),
                    size_of_val(ids.as_slice()) as u32,
                ) != 0
                && SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, &device.data) != 0
        };
        if !made {
            return Err(refused("make the device"));
        }
        Ok(device)
    }

    /// Every one there is.
    fn all() -> Result<Vec<Self>, Refusal> {
        let mut devices = Vec::new();
        for index in 0.. {
            // A set each, as uninstalling one changes its set.
            // SAFETY: the display adapters' class, every device of it.
            let set = unsafe { SetupDiGetClassDevsW(&DISPLAY_CLASS, null(), null_mut(), 0) };
            if set == INVALID_HANDLE_VALUE as HDEVINFO {
                return Err(refused("list the display adapters"));
            }
            let mut device = Self {
                set,
                data: no_data(),
            };
            // SAFETY: the set above; `data` takes the answer.
            if unsafe { SetupDiEnumDeviceInfo(set, index, &mut device.data) } == 0 {
                break;
            }
            if device.hardware_id().is_some_and(|id| id == HARDWARE_ID) {
                devices.push(device);
            }
        }
        Ok(devices)
    }

    /// Its first hardware ID.
    fn hardware_id(&self) -> Option<String> {
        let mut ids = [0u16; 512];
        // SAFETY: a device of the set; `ids` takes at most its own size.
        let read = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                self.set,
                &self.data,
                SPDRP_HARDWAREID,
                null_mut(),
                ids.as_mut_ptr().cast(),
                size_of_val(&ids) as u32,
                null_mut(),
            )
        };
        let end = ids.iter().position(|unit| *unit == 0)?;
        (read != 0).then(|| String::from_utf16_lossy(&ids[..end]))
    }

    /// Remove it, its displays with it: whether Windows must restart for it,
    /// none when it refused.
    fn uninstall(&self) -> Option<bool> {
        let mut restart = 0;
        // SAFETY: a device of the set; `restart` takes the answer.
        let done = unsafe { DiUninstallDevice(null_mut(), self.set, &self.data, 0, &mut restart) };
        (done != 0).then_some(restart != 0)
    }
}

/// What Windows answered, with its words as a person reads them: the last
/// call's error.
fn refused(what: &str) -> Refusal {
    let failure = io::Error::last_os_error();
    let code = failure.raw_os_error().unwrap_or_default().cast_unsigned();
    let text = words(what, code, &failure);
    // A refusal never exits as a success.
    Refusal::new(if code == 0 { ERROR_GEN_FAILURE } else { code }, text)
}

fn words(what: &str, code: u32, failure: &io::Error) -> String {
    match code {
        ERROR_ACCESS_DENIED => "Run this as administrator.".into(),
        ERROR_AUTHENTICODE_TRUST_NOT_ESTABLISHED
        | ERROR_AUTHENTICODE_PUBLISHER_NOT_TRUSTED
        | ERROR_NO_CATALOG_FOR_OEM_INF => {
            format!("Windows doesn't trust the driver's signature ({code:#x}).")
        }
        _ if code == CERT_E_UNTRUSTEDROOT.cast_unsigned() => {
            format!("Windows doesn't trust the driver's signature ({code:#x}).")
        }
        // The store doesn't say why; in the main it's the signature.
        ERROR_DRIVER_STORE_ADD_FAILED => format!(
            "Windows didn't take the driver's package ({code:#x}). Does it trust the signature?"
        ),
        // Setup's own errors have no text to ask for.
        _ if code >= 0x8000_0000 => format!("Windows refused to {what} ({code:#x})."),
        _ => format!("Windows refused to {what} ({failure})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_its_own_package() {
        let ours = include_bytes!("../../idd/parsec-idd.inf");
        assert!(is_ours(ours));
        // Windows may keep it as UTF-16.
        let wide: Vec<u8> = ours.iter().flat_map(|byte| [*byte, 0]).collect();
        assert!(is_ours(&wide));
        for other in [
            &b"%DeviceName%=Vdd_Install, Root\\lowlat-vdd\r\n"[..],
            b"%Name%=Install, Root\\parsec-idd-other\r\n",
            b"; not for Root\\parsec-idd\r\n",
            b"",
        ] {
            assert!(!is_ours(other), "{}", String::from_utf8_lossy(other));
        }
    }

    /// The INF is written by hand, the identity in the code.
    #[test]
    fn the_package_says_what_the_code_does() {
        let inf = include_str!("../../idd/parsec-idd.inf");
        assert!(inf.contains(&format!("DeviceName=\"{ADAPTER_NAME}\"")));
        assert!(inf.contains(&format!("ProviderName=\"{}\"", parsec_idd_proto::PROVIDER)));
        for file in &FILES[1..] {
            assert!(inf.contains(file), "{file}");
        }
        assert!(parsec_idd_proto::FOLDER.ends_with(r"\idd"));
        // The models start where the install refuses below.
        assert!(inf.contains(&format!("NTamd64.10.0...{OLDEST_BUILD}")));
    }

    #[test]
    fn reads_the_windows_build() {
        assert!(windows_build().is_some_and(|build| build >= 10_240));
    }

    #[test]
    fn reads_a_package_version() {
        let inf = b"[Version]\r\nSignature=\"$Windows NT$\"\r\n\
            DriverVer = 12/20/2026,2.0.26354.1253\r\nCatalogFile=parsec-idd.cat\r\n";
        assert_eq!(inf_version(inf), Some([2, 0, 26354, 1253]));
        let wide: Vec<u8> = inf.iter().flat_map(|byte| [*byte, 0]).collect();
        assert_eq!(inf_version(&wide), Some([2, 0, 26354, 1253]));
        // The INF in the tree isn't stamped yet; a comment doesn't count.
        assert_eq!(inf_version(b"; DriverVer = 01/01/2026,9.9.9.9\r\n"), None);
        assert_eq!(inf_version(b"DriverVer = 01/01/2026\r\n"), None);
    }

    #[test]
    fn compares_driver_versions() {
        assert_eq!(version_numbers("2.0.26354.851"), Some([2, 0, 26354, 851]));
        assert_eq!(version_numbers(" 2.0.26354.851 "), Some([2, 0, 26354, 851]));
        assert_eq!(version_numbers("2.0.26354"), None);
        assert_eq!(version_numbers("2.0.26354.851.1"), None);
        assert_eq!(version_numbers("2.0.70000.1"), None);
        // By value, not by text: 851 is older than 1253.
        assert!(version_numbers("2.0.26354.851") < version_numbers("2.0.26354.1253"));
        assert!(version_numbers("2.0.26355.0") > version_numbers("2.0.26354.2359"));
        assert_eq!(dotted([2, 0, 26354, 851]), "2.0.26354.851");
    }

    #[test]
    fn takes_install_words() {
        let words = |list: &[&str]| -> Vec<String> { list.iter().map(|w| w.to_string()).collect() };
        let (folder, if_newer) = install_args(&words(&[])).unwrap();
        assert!(folder.is_none() && !if_newer);
        let (folder, if_newer) = install_args(&words(&["--if-newer", "C:\\x"])).unwrap();
        assert_eq!(folder, Some(PathBuf::from("C:\\x")));
        assert!(if_newer);
        let (folder, if_newer) = install_args(&words(&["C:\\x", "--if-newer"])).unwrap();
        assert!(folder.is_some() && if_newer);
        assert!(install_args(&words(&["C:\\x", "C:\\y"])).is_err());
        assert!(install_args(&words(&["--force"])).is_err());
    }
}

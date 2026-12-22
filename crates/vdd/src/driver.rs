//! `vdd driver install` and `remove`: a driver's package and its device,
//! through Windows' own setup calls, as administrator. parsec-idd's from its
//! package; with `--driver parsec`, Parsec VDD's from Parsec's own installer,
//! its files taken out by `parsec_installer`.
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

use vdd_core::pnp::{self, DISPLAY_CLASS};
use vdd_core::{DeviceState, DriverKind, settings};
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
    ERROR_ENVVAR_NOT_FOUND, ERROR_FILE_NOT_FOUND, ERROR_GEN_FAILURE, ERROR_INVALID_DATA,
    ERROR_INVALID_PARAMETER, ERROR_NO_CATALOG_FOR_OEM_INF, ERROR_OLD_WIN_VERSION, ERROR_SUCCESS,
    ERROR_SUCCESS_REBOOT_REQUIRED, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::UI::Shell::IsUserAnAdmin;

use crate::parsec_installer;
use crate::service::{SETTINGS_SDDL, multi, secure, wide, wide_path};

/// A driver this puts on Windows.
struct Target {
    name: &'static str,
    hardware_id: &'static str,
    /// The package's files, its INF first.
    files: [&'static str; 3],
    /// The first Windows build it runs on, and that build's release.
    oldest_build: u32,
    oldest_release: &'static str,
}

/// Ours, from the package `scripts/package-idd.sh` leaves.
const OURS: Target = Target {
    name: parsec_idd::ADAPTER_NAME,
    hardware_id: parsec_idd::HARDWARE_ID,
    files: ["parsec-idd.inf", "parsec-idd.cat", "parsec_idd.dll"],
    oldest_build: parsec_idd::OLDEST_BUILD,
    oldest_release: "1809",
};

/// Parsec VDD, from Parsec's installer: 1607's display class fails it.
const PARSEC: Target = Target {
    name: parsec_vdd::ADAPTER_NAME,
    hardware_id: parsec_vdd::HARDWARE_ID,
    files: parsec_installer::FILES,
    oldest_build: 15063,
    oldest_release: "1703",
};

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
vdd --driver parsec driver install INSTALLER [--if-newer]
                             - Install Parsec VDD 0.41 or 0.45 from Parsec's own
                               installer, parsec-vdd-0.4x.0.0.exe, its files
                               checked (as administrator)
vdd --driver parsec driver remove
                             - Remove Parsec VDD and its displays (as administrator)
All exit with 0 when done, 3010 when done and Windows must restart, else the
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

pub fn main(driver: Option<DriverKind>, args: &[String]) -> Result<i32, String> {
    let parsec = driver == Some(DriverKind::Parsec);
    let done = match args.first().map(String::as_str) {
        Some("install") => install_args(&args[1..]).and_then(|(path, if_newer)| {
            as_administrator()?;
            if !parsec {
                return install_ours(path, if_newer);
            }
            let installer = path.ok_or_else(|| {
                Refusal::new(
                    ERROR_INVALID_PARAMETER,
                    "Name Parsec's installer, such as parsec-vdd-0.45.0.0.exe.",
                )
            })?;
            install_parsec(&installer, if_newer)
        }),
        Some("remove") => {
            as_administrator().and_then(|()| {
                let done = remove(if parsec { &PARSEC } else { &OURS })?;
                if !parsec {
                    // Installed again, it starts as it did at first: its
                    // displays' frames are for administrators' programs alone.
                    let _ = parsec_idd::frames::set_for_all(false);
                }
                Ok(done)
            })
        }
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

fn install_ours(folder: Option<PathBuf>, if_newer: bool) -> Result<i32, Refusal> {
    runs_here(&OURS)?;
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
    if let Some(missing) = OURS.files.iter().find(|file| !folder.join(file).is_file()) {
        return Err(Refusal::new(
            ERROR_FILE_NOT_FOUND,
            format!("No {missing} in {}.", folder.display()),
        ));
    }
    let package = std::fs::read(folder.join(OURS.files[0])).ok();
    if if_newer && stays(&OURS, package.as_deref().and_then(inf_version)) {
        return Ok(0);
    }

    let settings = settings::folder()
        .ok_or_else(|| Refusal::new(ERROR_ENVVAR_NOT_FOUND, "ProgramData isn't set."))?;
    let unsecured = |text| Refusal::new(ERROR_GEN_FAILURE, text);
    secure(&settings, SETTINGS_SDDL).map_err(unsecured)?;
    secure(&settings.join("idd"), IDD_SDDL).map_err(unsecured)?;

    put(&OURS, &folder)
}

/// Parsec VDD from Parsec's installer: its files, checked, into a folder of
/// this run's, installed from there, the folder gone after.
fn install_parsec(installer: &Path, if_newer: bool) -> Result<i32, Refusal> {
    runs_here(&PARSEC)?;
    let data = std::fs::read(installer).map_err(|failure| {
        Refusal::new(
            ERROR_FILE_NOT_FOUND,
            format!("Can't read {} ({failure}).", installer.display()),
        )
    })?;
    let driver =
        parsec_installer::take_apart(&data).map_err(|why| Refusal::new(ERROR_INVALID_DATA, why))?;
    println!(
        "Parsec VDD {} from {}.",
        driver.release.version,
        installer.display()
    );
    if if_newer && stays(&PARSEC, inf_version(&driver.files[0])) {
        return Ok(0);
    }
    let folder = std::env::temp_dir().join(format!("vdd-parsec-{}", std::process::id()));
    let written = std::fs::create_dir_all(&folder).and_then(|()| {
        PARSEC
            .files
            .iter()
            .zip(&driver.files)
            .try_for_each(|(name, data)| std::fs::write(folder.join(name), data))
    });
    let done = match written {
        Ok(()) => put(&PARSEC, &folder),
        Err(failure) => Err(Refusal::new(
            ERROR_GEN_FAILURE,
            format!(
                "Can't write the driver's files in {} ({failure}).",
                folder.display()
            ),
        )),
    };
    let _ = std::fs::remove_dir_all(&folder);
    done
}

/// Refuse below the first Windows build the driver runs on, before anything is
/// made: Windows itself would only say it found no driver for the device.
fn runs_here(target: &Target) -> Result<(), Refusal> {
    match windows_build().filter(|build| *build < target.oldest_build) {
        Some(build) => Err(Refusal::new(
            ERROR_OLD_WIN_VERSION,
            format!(
                "{} needs Windows 10 {} (build {}) or later; this is build {build}.",
                target.name, target.oldest_release, target.oldest_build
            ),
        )),
        None => Ok(()),
    }
}

/// Whether a working driver as new as the package stays, saying so:
/// installing it again would restart the adapter and could bring Windows'
/// trust prompt.
fn stays(target: &Target, package: Option<[u16; 4]>) -> bool {
    let status = pnp::device_status(target.hardware_id);
    let installed = status.version.as_deref().and_then(version_numbers);
    if status.state == DeviceState::Ok
        && let (Some(installed), Some(package)) = (installed, package)
        && installed >= package
    {
        println!(
            "{} {} is installed and working; the package's {} isn't newer, so it stays.",
            target.name,
            dotted(installed),
            dotted(package)
        );
        return true;
    }
    false
}

/// The package in `folder` on the target's device, made first where there is
/// none; then wait for it to start.
fn put(target: &Target, folder: &Path) -> Result<i32, Refusal> {
    let made = if pnp::device_status(target.hardware_id).state == DeviceState::NotInstalled {
        Some(Device::make(target.hardware_id)?)
    } else {
        None
    };
    let restart = match put_driver(target.hardware_id, &folder.join(target.files[0])) {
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
        let status = pnp::device_status(target.hardware_id);
        if status.state == DeviceState::Ok {
            println!(
                "Installed {} {}.",
                target.name,
                status.version.unwrap_or_default()
            );
            return Ok(0);
        }
        if Instant::now() > until {
            return Err(Refusal::new(
                ERROR_GEN_FAILURE,
                format!(
                    "Installed, but {} didn't start: {}.",
                    target.name, status.state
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
fn put_driver(hardware_id: &str, inf: &Path) -> Result<bool, Refusal> {
    let (id, path) = (wide(hardware_id), wide_path(inf));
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

fn remove(target: &Target) -> Result<i32, Refusal> {
    let mut restart = false;
    let devices = Device::all(target.hardware_id)?;
    let found = !devices.is_empty();
    for device in devices {
        restart |= device
            .uninstall()
            .ok_or_else(|| refused("remove the device"))?;
    }
    let packages = packages(target.hardware_id);
    for package in &packages {
        let name = wide(package);
        // SAFETY: a NUL-terminated name.
        if unsafe { SetupUninstallOEMInfW(name.as_ptr(), SUOI_FORCEDELETE, null()) } == 0 {
            return Err(refused(&format!("remove the package {package}")));
        }
    }
    let name = target.name;
    if !found && packages.is_empty() {
        println!("{name} isn't installed.");
    } else if restart {
        println!("Removed {name}. Restart Windows to finish.");
        return Ok(RESTART);
    } else {
        println!("Removed {name}.");
    }
    Ok(0)
}

/// A driver's packages in Windows' store, by their names there (`oemN.inf`):
/// this version's and any before it.
fn packages(hardware_id: &str) -> Vec<String> {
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
                && names(&std::fs::read(file.path()).ok()?, hardware_id);
            ours.then_some(name)
        })
        .collect()
}

/// An INF of a driver's: it names its hardware ID, as one byte a character or
/// two.
fn names(inf: &[u8], hardware_id: &str) -> bool {
    let narrow: Vec<u8> = inf.iter().copied().filter(|byte| *byte != 0).collect();
    String::from_utf8_lossy(&narrow).lines().any(|line| {
        let line = line.split(';').next().unwrap_or_default();
        line.split([',', '='])
            .any(|word| word.trim().eq_ignore_ascii_case(hardware_id))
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
    /// Make a device of the hardware ID, which has no driver yet.
    fn make(hardware_id: &str) -> Result<Self, Refusal> {
        // SAFETY: the display adapters' class.
        let set = unsafe { SetupDiCreateDeviceInfoList(&DISPLAY_CLASS, null_mut()) };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return Err(refused("make the device"));
        }
        let mut device = Self {
            set,
            data: no_data(),
        };
        let (class, ids) = (wide("Display"), multi(&[hardware_id]));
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

    /// Every one of the hardware ID there is.
    fn all(hardware_id: &str) -> Result<Vec<Self>, Refusal> {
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
            if device
                .hardware_id()
                .is_some_and(|id| id.eq_ignore_ascii_case(hardware_id))
            {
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
        let is_ours = |inf: &[u8]| names(inf, OURS.hardware_id);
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
        // Parsec VDD's, from its mm.inf, and not ours.
        let parsec = b"%DeviceName% = ParsecVDADevice_Install, Root\\Parsec\\VDA\r\n";
        assert!(names(parsec, PARSEC.hardware_id));
        assert!(names(&parsec.to_ascii_lowercase(), PARSEC.hardware_id));
        assert!(!is_ours(parsec));
        assert!(!names(ours, PARSEC.hardware_id));
    }

    /// The INF is written by hand, the identity in the code.
    #[test]
    fn the_package_says_what_the_code_does() {
        let inf = include_str!("../../idd/parsec-idd.inf");
        assert!(inf.contains(&format!("DeviceName=\"{}\"", OURS.name)));
        assert!(inf.contains(&format!("ProviderName=\"{}\"", parsec_idd_proto::PROVIDER)));
        for file in &OURS.files[1..] {
            assert!(inf.contains(file), "{file}");
        }
        assert!(parsec_idd_proto::FOLDER.ends_with(r"\idd"));
        // The models start where the install refuses below.
        assert!(inf.contains(&format!("NTamd64.10.0...{}", OURS.oldest_build)));
        assert_eq!(OURS.files[0], "parsec-idd.inf");
        assert_eq!(PARSEC.files[0], "mm.inf");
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

    /// What `--if-newer` reads from Parsec's own INFs, UTF-16 with a byte
    /// order mark: `PARSEC_VDD_INSTALLERS` as for `parsec_installer`'s test.
    #[test]
    #[ignore]
    fn reads_parsecs_package_versions() {
        let folder = PathBuf::from(std::env::var_os("PARSEC_VDD_INSTALLERS").unwrap());
        for (version, numbers) in [("0.41", [0, 41, 0, 0]), ("0.45", [0, 45, 0, 0])] {
            let data = std::fs::read(folder.join(format!("parsec-vdd-{version}.0.0.exe"))).unwrap();
            let driver = parsec_installer::take_apart(&data).unwrap();
            assert_eq!(inf_version(&driver.files[0]), Some(numbers));
            assert!(names(&driver.files[0], PARSEC.hardware_id));
            assert!(!names(&driver.files[0], OURS.hardware_id));
        }
    }
}

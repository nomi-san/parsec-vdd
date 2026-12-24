//! The device tree: a driver's device and its state, and the monitors in it.
//! It sees every session's devices, where GDI sees only this session's.

use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_Get_Device_IDW, CM_Get_Parent,
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_Open_DevNode_Key, CM_PROB_DISABLED,
    CM_PROB_DISABLED_SERVICE, CM_PROB_FAILED_POST_START, CM_PROB_HARDWARE_DISABLED,
    CM_PROB_NEED_RESTART, CM_REGISTRY_HARDWARE, CR_SUCCESS, DIGCF_PRESENT, DN_DRIVER_LOADED,
    DN_HAS_PROBLEM, DN_STARTED, HDEVINFO, RegDisposition_OpenExisting, SP_DEVINFO_DATA,
    SPDRP_HARDWAREID, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
    SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW,
};
use windows_sys::Win32::Foundation::{DEVPROPKEY, ERROR_SUCCESS, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Registry::{HKEY, KEY_READ, RegCloseKey, RegQueryValueExW};
use windows_sys::core::GUID;

use crate::driver::{DeviceState, DriverStatus};
use crate::wide::{from_wide, to_wide};

/// The display adapters' setup class.
pub const DISPLAY_CLASS: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);

/// The monitors' setup class.
pub const MONITOR_CLASS: GUID = GUID::from_u128(0x4d36e96e_e325_11ce_bfc1_08002be10318);

const HARDWARE_IDS: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 3,
};

const DRIVER_VERSION: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0xa8b865dd_2e3d_4094_ad97_e593a70c75d6),
    pid: 3,
};

const LAST_ARRIVAL_DATE: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29),
    pid: 102,
};

const FIRST_INSTALL_DATE: DEVPROPKEY = DEVPROPKEY {
    fmtid: LAST_ARRIVAL_DATE.fmtid,
    pid: 101,
};

/// Longest device instance ID, `MAX_DEVICE_ID_LEN`.
const MAX_DEVICE_ID: usize = 200;

/// The display adapter whose first hardware ID is `hardware_id`, as v1 read it.
pub fn device_status(hardware_id: &str) -> DriverStatus {
    let mut status = DriverStatus {
        state: DeviceState::NotInstalled,
        version: None,
    };
    let found = each_device(&DISPLAY_CLASS, |set, data| {
        let mut buffer = [0u16; 512];
        let mut kind = 0u32;
        // SAFETY: `buffer` takes at most its own size in bytes.
        let read = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                set,
                data,
                SPDRP_HARDWAREID,
                &mut kind,
                buffer.as_mut_ptr().cast(),
                size_of::<[u16; 512]>() as u32,
                null_mut(),
            )
        };
        if read == 0 || !from_wide(&buffer).eq_ignore_ascii_case(hardware_id) {
            return false;
        }
        status = DriverStatus {
            state: state(data.DevInst),
            version: string_property(data.DevInst, &DRIVER_VERSION),
        };
        true
    });
    if found.is_none() {
        status.state = DeviceState::Inaccessible;
    }
    status
}

/// A present device of a setup class.
#[derive(Debug, Clone)]
pub struct ClassDevice {
    /// Such as `DISPLAY\PSCCDD0\5&abc&0&UID256`.
    pub instance_id: String,
    pub devinst: u32,
}

/// The present devices of `class`.
pub fn class_devices(class: &GUID) -> Vec<ClassDevice> {
    let mut devices = Vec::new();
    each_device(class, |set, data| {
        let mut buffer = [0u16; MAX_DEVICE_ID];
        // SAFETY: `buffer` holds MAX_DEVICE_ID characters.
        let read = unsafe {
            SetupDiGetDeviceInstanceIdW(
                set,
                data,
                buffer.as_mut_ptr(),
                MAX_DEVICE_ID as u32,
                null_mut(),
            )
        };
        if read != 0 {
            devices.push(ClassDevice {
                instance_id: from_wide(&buffer),
                devinst: data.DevInst,
            });
        }
        false
    });
    devices
}

/// The device with this instance ID, if present.
pub fn locate(instance_id: &str) -> Option<u32> {
    let id = to_wide(instance_id);
    let mut devinst = 0u32;
    // SAFETY: a NUL-terminated ID; `devinst` takes the answer.
    let found = unsafe { CM_Locate_DevNodeW(&mut devinst, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
    (found == CR_SUCCESS).then_some(devinst)
}

/// A device's parent: for a monitor, its display adapter.
pub fn parent(devinst: u32) -> Option<(u32, String)> {
    let mut parent = 0u32;
    // SAFETY: `parent` takes the answer.
    if unsafe { CM_Get_Parent(&mut parent, devinst, 0) } != CR_SUCCESS {
        return None;
    }
    let mut buffer = [0u16; MAX_DEVICE_ID];
    // SAFETY: `buffer` holds MAX_DEVICE_ID characters.
    unsafe { CM_Get_Device_IDW(parent, buffer.as_mut_ptr(), MAX_DEVICE_ID as u32, 0) };
    Some((parent, from_wide(&buffer)))
}

/// A device's first hardware ID, such as `Root\parsec-idd`.
pub fn hardware_id(devinst: u32) -> Option<String> {
    string_property(devinst, &HARDWARE_IDS)
}

/// A monitor's EDID, as Windows keeps it.
pub fn edid(devinst: u32) -> Option<Vec<u8>> {
    let mut key: HKEY = null_mut();
    // SAFETY: `key` takes the answer, closed below.
    let opened = unsafe {
        CM_Open_DevNode_Key(
            devinst,
            KEY_READ,
            0,
            RegDisposition_OpenExisting,
            &mut key,
            CM_REGISTRY_HARDWARE,
        )
    };
    if opened != CR_SUCCESS {
        return None;
    }
    let name = to_wide("EDID");
    // The most there can be: a block that counts 255 more.
    let mut edid = vec![0u8; 256 * 128];
    let mut size = edid.len() as u32;
    // SAFETY: the key opened above, a NUL-terminated name, and a buffer that
    // takes at most `size` bytes.
    let read = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            null(),
            null_mut(),
            edid.as_mut_ptr(),
            &mut size,
        )
    };
    // SAFETY: opened above, used no more.
    unsafe { RegCloseKey(key) };
    edid.truncate(size as usize);
    (read == ERROR_SUCCESS && !edid.is_empty()).then_some(edid)
}

/// When the device last arrived, as a FILETIME; 0 when unknown. One just
/// installed has no such date until it comes again: when that was, then.
pub fn last_arrival(devinst: u32) -> u64 {
    match date(devinst, &LAST_ARRIVAL_DATE) {
        0 => date(devinst, &FIRST_INSTALL_DATE),
        arrival => arrival,
    }
}

/// A date Windows keeps of the device, as a FILETIME; 0 where it has none.
fn date(devinst: u32, key: &DEVPROPKEY) -> u64 {
    let mut value = 0u64;
    let mut size = size_of::<u64>() as u32;
    let mut kind = 0u32;
    // SAFETY: `value` holds the eight bytes asked for.
    let read = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &mut kind,
            (&raw mut value).cast(),
            &mut size,
            0,
        )
    };
    if read == CR_SUCCESS { value } else { 0 }
}

/// Call `visit` on each present device of `class` until it answers true.
/// None when the class could not be listed.
fn each_device(
    class: &GUID,
    mut visit: impl FnMut(HDEVINFO, &SP_DEVINFO_DATA) -> bool,
) -> Option<()> {
    // SAFETY: a set of the class's present devices.
    let set = unsafe { SetupDiGetClassDevsW(class, null(), null_mut(), DIGCF_PRESENT) };
    if set == INVALID_HANDLE_VALUE as _ {
        return None;
    }
    for index in 0.. {
        // SAFETY: plain data with its size filled in.
        let mut data: SP_DEVINFO_DATA = unsafe { zeroed() };
        data.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
        // SAFETY: `set` is open; `data` is ours to fill.
        if unsafe { SetupDiEnumDeviceInfo(set, index, &mut data) } == 0 || visit(set, &data) {
            break;
        }
    }
    // SAFETY: the set made above.
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    Some(())
}

/// The device's state, as v1 read it.
fn state(devinst: u32) -> DeviceState {
    let mut status = 0u32;
    let mut problem = 0u32;
    // SAFETY: both take the answer.
    if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, devinst, 0) } != CR_SUCCESS {
        return DeviceState::NotInstalled;
    }
    if status & (DN_DRIVER_LOADED | DN_STARTED) != 0 {
        return DeviceState::Ok;
    }
    if status & DN_HAS_PROBLEM == 0 {
        return DeviceState::Unknown;
    }
    match problem {
        CM_PROB_NEED_RESTART => DeviceState::RestartRequired,
        CM_PROB_DISABLED | CM_PROB_HARDWARE_DISABLED => DeviceState::Disabled,
        CM_PROB_DISABLED_SERVICE => DeviceState::DisabledService,
        CM_PROB_FAILED_POST_START => DeviceState::DriverError,
        _ => DeviceState::UnknownProblem,
    }
}

/// A property's string, or the first where it has a list of them.
fn string_property(devinst: u32, key: &DEVPROPKEY) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut size = size_of::<[u16; 512]>() as u32;
    let mut kind = 0u32;
    // SAFETY: `buffer` takes at most `size` bytes.
    let read = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &mut kind,
            buffer.as_mut_ptr().cast(),
            &mut size,
            0,
        )
    };
    (read == CR_SUCCESS)
        .then(|| from_wide(&buffer))
        .filter(|text| !text.is_empty())
}

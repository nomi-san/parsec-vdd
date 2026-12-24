//! The desktop's displays, physical and virtual, and their modes, through GDI
//! as v1 read and changed them.

use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Graphics::Gdi::{
    CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_ATTACHED, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW,
    DM_DISPLAYFREQUENCY, DM_DISPLAYORIENTATION, DM_PELSHEIGHT, DM_PELSWIDTH, DM_POSITION,
    ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsW,
};

use crate::mode::{Mode, Orientation};
use crate::pnp;
use crate::wide::{from_wide, to_wide};

/// `EDD_GET_DEVICE_INTERFACE_NAME`: a monitor's `DeviceID` is its interface path.
const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

/// A monitor, physical or virtual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    /// Its number among every display, by its adapter's arrival then its UID.
    pub number: u32,
    /// Shown on the desktop.
    pub active: bool,
    /// On the primary display device.
    pub primary: bool,
    /// The UID in its instance ID: for Parsec VDD, 0x100 plus the index.
    pub address: u32,
    /// `\\.\DISPLAYn`; empty for a monitor only the device tree shows.
    pub device_name: String,
    /// The code in its hardware ID, such as `PSCCDD0`.
    pub monitor_id: String,
    /// Such as `DISPLAY\PSCCDD0\5&abc&0&UID256`.
    pub instance_id: String,
    pub mode: Option<Mode>,
    pub orientation: Orientation,
    pub position: (i32, i32),
    /// Whether HDR is on, where Windows offers HDR on it; none where it
    /// doesn't, or the monitor is off.
    pub hdr: Option<bool>,
    adapter: String,
    arrival: u64,
}

/// Every monitor attached to this session's desktop, and the monitors whose
/// code is in `virtual_ids` that only the device tree shows: under Remote
/// Desktop, GDI is blind to the console session's displays. Numbered as v1
/// numbered them, and in every session as in the console's.
pub fn all(virtual_ids: &[&str]) -> Vec<DisplayInfo> {
    let mut displays: Vec<DisplayInfo> = Vec::new();
    let hdr = crate::hdr::offered();

    for adapter_index in 0.. {
        let Some(adapter) = device(None, adapter_index, 0) else {
            break;
        };
        let device_name = from_wide(&adapter.DeviceName);
        for monitor_index in 0.. {
            let Some(monitor) = device(
                Some(&device_name),
                monitor_index,
                EDD_GET_DEVICE_INTERFACE_NAME,
            ) else {
                break;
            };
            if monitor.StateFlags & DISPLAY_DEVICE_ATTACHED == 0 {
                continue;
            }
            let path = from_wide(&monitor.DeviceID);
            let Some(instance_id) = instance_id(&path) else {
                continue;
            };
            if displays
                .iter()
                .any(|d| d.instance_id.eq_ignore_ascii_case(&instance_id))
            {
                continue;
            }
            let active = monitor.StateFlags & DISPLAY_DEVICE_ACTIVE != 0;
            let current = if active { current(&device_name) } else { None };
            let (adapter_id, arrival) = adapter_of(pnp::locate(&instance_id));
            displays.push(DisplayInfo {
                number: 0,
                active,
                primary: adapter.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
                address: uid(&path),
                device_name: device_name.clone(),
                monitor_id: path.split('#').nth(1).unwrap_or(&path).to_string(),
                instance_id,
                mode: current.map(|c| c.0),
                orientation: current.map_or_else(Orientation::default, |c| c.1),
                position: current.map_or((0, 0), |c| c.2),
                hdr: hdr
                    .iter()
                    .find(|(name, _)| active && name.eq_ignore_ascii_case(&device_name))
                    .map(|(_, on)| *on),
                adapter: adapter_id,
                arrival,
            });
        }
    }

    // The PC's own monitors, which another session doesn't see: only counted.
    let mut unseen = Vec::new();
    if !virtual_ids.is_empty() {
        let here = crate::topology::on_the_screens();
        for device in pnp::class_devices(&pnp::MONITOR_CLASS) {
            let id = device.instance_id.to_ascii_uppercase();
            if displays
                .iter()
                .any(|d| d.instance_id.eq_ignore_ascii_case(&device.instance_id))
            {
                continue;
            }
            let (adapter_id, arrival) = adapter_of(Some(device.devinst));
            if !virtual_ids
                .iter()
                .any(|code| id.contains(&code.to_ascii_uppercase()))
            {
                if !here {
                    unseen.push((arrival, adapter_id, uid(&device.instance_id)));
                }
                continue;
            }
            displays.push(DisplayInfo {
                number: 0,
                active: false,
                primary: false,
                address: uid(&device.instance_id),
                device_name: String::new(),
                monitor_id: device
                    .instance_id
                    .split('\\')
                    .nth(1)
                    .unwrap_or_default()
                    .to_string(),
                instance_id: device.instance_id,
                mode: None,
                orientation: Orientation::default(),
                position: (0, 0),
                hdr: None,
                adapter: adapter_id,
                arrival,
            });
        }
    }

    // The older adapter first, then by UID within an adapter: GDI's own names
    // would sort DISPLAY10 before DISPLAY2.
    displays.sort_by(|a, b| place(a).cmp(&place(b)));
    for (number, display) in (1..).zip(displays.iter_mut()) {
        let before = unseen
            .iter()
            .filter(|(arrival, adapter, address)| {
                (*arrival, adapter.as_str(), *address) < place(display)
            })
            .count();
        display.number = number + before as u32;
    }
    displays
}

/// What displays are numbered by.
fn place(display: &DisplayInfo) -> (u64, &str, u32) {
    (display.arrival, &display.adapter, display.address)
}

/// A monitor in the device tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// Its maker's code, such as `PSCCDD0`.
    pub monitor_id: String,
    /// The UID its adapter gave its connector; Parsec VDD's is 0x100 plus
    /// the display's index.
    pub address: u32,
    /// When it last arrived, as a FILETIME; 0 when unknown.
    pub arrival: u64,
}

/// Every present monitor in the device tree, which, unlike GDI, shows the
/// console's monitors to any session, session 0 included.
pub fn present_monitors() -> Vec<Monitor> {
    pnp::class_devices(&pnp::MONITOR_CLASS)
        .into_iter()
        .map(|device| Monitor {
            monitor_id: device
                .instance_id
                .split('\\')
                .nth(1)
                .unwrap_or_default()
                .to_string(),
            address: uid(&device.instance_id),
            arrival: pnp::last_arrival(device.devinst),
        })
        .collect()
}

/// The display's current mode, orientation and position.
pub fn current(device_name: &str) -> Option<(Mode, Orientation, (i32, i32))> {
    let mode = settings(device_name)?;
    // SAFETY: a display's DEVMODE uses the display member of the union.
    let (orientation, position) = unsafe {
        let display = mode.Anonymous1.Anonymous2;
        (
            display.dmDisplayOrientation,
            (display.dmPosition.x, display.dmPosition.y),
        )
    };
    Some((
        Mode {
            width: mode.dmPelsWidth,
            height: mode.dmPelsHeight,
            hz: mode.dmDisplayFrequency,
        },
        Orientation::from_raw(orientation),
        position,
    ))
}

/// Change a display's size, refresh rate or orientation, saved for the
/// display as a person would; the rest of its mode, and its place, stay as
/// they are now. Turning it a quarter trades width and height. False when the
/// system refused it.
pub fn change(
    device_name: &str,
    size: Option<(u32, u32)>,
    hz: Option<u32>,
    orientation: Option<Orientation>,
) -> bool {
    let Some(mut mode) = settings(device_name) else {
        return false;
    };
    // SAFETY: a display's DEVMODE uses the display member of the union.
    let turned = unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation };
    // **Every field named, as the display is now where not changed.** Windows
    // takes a field left out from the display's saved record, which a passing
    // change never writes: after Parsec matched its client's size, a new rate
    // alone brought the size of before back.
    mode.dmFields =
        DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY | DM_DISPLAYORIENTATION | DM_POSITION;
    if let Some((width, height)) = size {
        mode.dmPelsWidth = width;
        mode.dmPelsHeight = height;
    }
    if let Some(hz) = hz {
        mode.dmDisplayFrequency = hz;
    }
    if let Some(orientation) = orientation {
        mode.Anonymous1.Anonymous2.dmDisplayOrientation = orientation as u32;
        if !(orientation as u32 + turned).is_multiple_of(2) {
            std::mem::swap(&mut mode.dmPelsWidth, &mut mode.dmPelsHeight);
        }
    }
    let name = to_wide(device_name);
    // SAFETY: a NUL-terminated name and a filled DEVMODE. **One display, at
    // once**: no record but this display's is applied.
    let answer = unsafe {
        ChangeDisplaySettingsExW(name.as_ptr(), &mode, null_mut(), CDS_UPDATEREGISTRY, null())
    };
    answer == DISP_CHANGE_SUCCESSFUL
}

/// Make this display the primary one, every display keeping its mode and
/// its place beside the others, through the display configuration
/// ([`crate::topology`]). False when it isn't on, or the system refused.
pub fn set_primary(device_name: &str) -> bool {
    crate::topology::make_primary(device_name)
}

/// Turn HDR on or off on a display, as Settings does; false where it isn't
/// on this desktop or Windows refused, as where it offers no HDR.
pub fn set_hdr(device_name: &str, on: bool) -> bool {
    crate::hdr::set(device_name, on)
}

/// The white of SDR content on a display, in scRGB's units (80 nits): where
/// Windows puts it in a picture composed for HDR. None where the display
/// isn't on this desktop or Windows won't say.
pub fn sdr_white(device_name: &str) -> Option<f32> {
    crate::hdr::sdr_white(device_name)
}

/// A resolution a display supports, and its refresh rates, lowest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeSet {
    pub width: u32,
    pub height: u32,
    pub rates: Vec<u32>,
}

/// The resolutions a display supports, widest first, as v1 listed them.
pub fn supported(device_name: &str) -> Vec<ModeSet> {
    let name = to_wide(device_name);
    let mut sets: std::collections::BTreeMap<(u32, u32), std::collections::BTreeSet<u32>> =
        Default::default();
    for index in 0.. {
        // SAFETY: plain data with its size filled in.
        let mut mode: DEVMODEW = unsafe { zeroed() };
        mode.dmSize = size_of::<DEVMODEW>() as u16;
        // SAFETY: a NUL-terminated name; `mode` takes the answer.
        if unsafe { EnumDisplaySettingsW(name.as_ptr(), index, &mut mode) } == 0 {
            break;
        }
        sets.entry((mode.dmPelsWidth, mode.dmPelsHeight))
            .or_default()
            .insert(mode.dmDisplayFrequency);
    }
    sets.into_iter()
        .rev()
        .map(|((width, height), rates)| ModeSet {
            width,
            height,
            rates: rates.into_iter().collect(),
        })
        .collect()
}

fn settings(device_name: &str) -> Option<DEVMODEW> {
    let name = to_wide(device_name);
    // SAFETY: plain data with its size filled in.
    let mut mode: DEVMODEW = unsafe { zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    // SAFETY: a NUL-terminated name; `mode` takes the answer.
    let found = unsafe { EnumDisplaySettingsW(name.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) };
    (found != 0).then_some(mode)
}

/// A display device: an adapter's output with no `parent`, else a monitor on it.
fn device(parent: Option<&str>, index: u32, flags: u32) -> Option<DISPLAY_DEVICEW> {
    let parent = parent.map(to_wide);
    // SAFETY: plain data with its size filled in.
    let mut device: DISPLAY_DEVICEW = unsafe { zeroed() };
    device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
    // SAFETY: a NUL-terminated name or none; `device` takes the answer.
    let found = unsafe {
        EnumDisplayDevicesW(
            parent.as_ref().map_or(null(), |name| name.as_ptr()),
            index,
            &mut device,
            flags,
        )
    };
    (found != 0).then_some(device)
}

/// The monitor's display adapter and when it arrived.
fn adapter_of(devinst: Option<u32>) -> (String, u64) {
    devinst
        .and_then(pnp::parent)
        .map(|(adapter, id)| (id, pnp::last_arrival(adapter)))
        .unwrap_or_default()
}

/// `\\?\DISPLAY#PSCCDD0#5&abc&0&UID256#{e6f07b5f-...}` as the instance ID
/// `DISPLAY\PSCCDD0\5&abc&0&UID256`.
fn instance_id(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\").unwrap_or(path);
    let end = rest.find("#{").unwrap_or(rest.len());
    (end > 0).then(|| rest[..end].replace('#', "\\"))
}

/// The digits after `UID`; 0 when there are none.
pub(crate) fn uid(path: &str) -> u32 {
    let upper = path.to_ascii_uppercase();
    let Some(at) = upper.find("UID") else {
        return 0;
    };
    let digits: String = upper[at + 3..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_an_interface_path() {
        let path = r"\\?\DISPLAY#PSCCDD0#5&2fa1b3c&0&UID256#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(
            super::instance_id(path).as_deref(),
            Some(r"DISPLAY\PSCCDD0\5&2fa1b3c&0&UID256")
        );
        assert_eq!(super::uid(path), 256);
        assert_eq!(super::uid(r"DISPLAY\LWL0001\5&1&0&UID263"), 263);
        assert_eq!(super::uid("no number here"), 0);
    }
}

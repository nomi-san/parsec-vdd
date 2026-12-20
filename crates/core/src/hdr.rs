//! A display's HDR, as Windows offers it: whether it can show HDR, whether
//! HDR is on, and turning it on or off with the calls Settings makes.
//!
//! Windows 11 24H2 tells HDR apart from wide colour. Before it one switch,
//! advanced colour, is HDR on a monitor that can show HDR; our own displays
//! show HDR from 23H2 on, so the older calls serve 23H2 and say no below it.

use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE, DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo,
    QDC_ONLY_ACTIVE_PATHS,
};

use crate::topology::{paths, source_name};

/// 24H2's `DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2` and
/// `DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE`, not in windows-sys yet.
const GET_ADVANCED_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE = 15;
const SET_HDR_STATE: DISPLAYCONFIG_DEVICE_INFO_TYPE = 16;

/// `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2`.
#[repr(C)]
#[derive(Default)]
struct AdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    /// One bit each from bit 0: advanced colour supported, active, a
    /// reserved bit, limited by policy, HDR supported, HDR on as the person
    /// set it, wide colour supported, wide colour on.
    flags: u32,
    color_encoding: i32,
    bits_per_color_channel: u32,
    active_color_mode: i32,
}

/// `DISPLAYCONFIG_SET_HDR_STATE`.
#[repr(C)]
struct SetHdrState {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    /// Bit 0: HDR on.
    enable: u32,
}

const HDR_SUPPORTED: u32 = 1 << 4;
const HDR_ON: u32 = 1 << 5;

/// The older answer's bits: advanced colour supported, on, forced on as wide
/// colour (colour management on an SDR picture), forced off.
const ADVANCED_SUPPORTED: u32 = 1;
const ADVANCED_ON: u32 = 1 << 1;
const WIDE_COLOUR_FORCED: u32 = 1 << 2;
const ADVANCED_FORCED_OFF: u32 = 1 << 3;

/// Each display Windows offers HDR on, by its `\\.\DISPLAYn`, and whether HDR
/// is on; empty where this session can't see the desktop.
pub(crate) fn offered() -> Vec<(String, bool)> {
    paths(QDC_ONLY_ACTIVE_PATHS)
        .unwrap_or_default()
        .iter()
        .filter_map(|path| Some((source_name(path), state(path)?)))
        .collect()
}

/// Turn HDR on or off on the display at `\\.\DISPLAYn`, as Settings does;
/// false where it isn't on this desktop or Windows refused, as where it
/// offers no HDR.
pub(crate) fn set(device_name: &str, on: bool) -> bool {
    let Some(path) = path_of(device_name) else {
        return false;
    };
    // 24H2's switch where Windows has it: the older one there could turn
    // wide colour on instead.
    if flags_24h2(&path).is_some() {
        let state = SetHdrState {
            header: header(SET_HDR_STATE, size_of::<SetHdrState>(), &path),
            enable: u32::from(on),
        };
        // SAFETY: a request of the size its header says, read whole.
        return unsafe { DisplayConfigSetDeviceInfo((&raw const state).cast()) } == 0;
    }
    let mut state = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE {
        header: header(
            DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE,
            size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>(),
            &path,
        ),
        ..Default::default()
    };
    state.Anonymous.value = u32::from(on);
    // SAFETY: as above.
    let error = unsafe { DisplayConfigSetDeviceInfo((&raw const state).cast()) };
    error == 0
}

/// The white of SDR content on the display at `\\.\DISPLAYn`, in scRGB's
/// units, 80 nits: where Windows puts it in a picture composed for HDR, as
/// Settings' SDR brightness has it. None where it isn't on this desktop or
/// Windows won't say.
pub(crate) fn sdr_white(device_name: &str) -> Option<f32> {
    let path = path_of(device_name)?;
    let mut level = DISPLAYCONFIG_SDR_WHITE_LEVEL {
        header: header(
            DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
            size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
            &path,
        ),
        SDRWhiteLevel: 0,
    };
    // SAFETY: a request of the size its header says, written whole.
    let error = unsafe { DisplayConfigGetDeviceInfo((&raw mut level).cast()) };
    // In thousandths of 80 nits.
    (error == 0 && level.SDRWhiteLevel > 0).then(|| level.SDRWhiteLevel as f32 / 1000.0)
}

/// The path in use to the display at `\\.\DISPLAYn`.
fn path_of(device_name: &str) -> Option<DISPLAYCONFIG_PATH_INFO> {
    paths(QDC_ONLY_ACTIVE_PATHS)?
        .into_iter()
        .find(|path| source_name(path).eq_ignore_ascii_case(device_name))
}

/// Whether Windows offers HDR on a path's monitor, and whether it's on; none
/// where it doesn't offer it.
fn state(path: &DISPLAYCONFIG_PATH_INFO) -> Option<bool> {
    match flags_24h2(path) {
        Some(flags) => offered_24h2(flags),
        None => offered_before(flags_before(path)?),
    }
}

/// What 24H2's answer says: HDR offered, and on as the person set it.
fn offered_24h2(flags: u32) -> Option<bool> {
    (flags & HDR_SUPPORTED != 0).then_some(flags & HDR_ON != 0)
}

/// What the older answer says: advanced colour offered and not forced off,
/// and on unless only as wide colour.
fn offered_before(flags: u32) -> Option<bool> {
    (flags & ADVANCED_SUPPORTED != 0 && flags & ADVANCED_FORCED_OFF == 0)
        .then_some(flags & ADVANCED_ON != 0 && flags & WIDE_COLOUR_FORCED == 0)
}

/// 24H2's answer for a path's monitor; none where Windows has no such call.
fn flags_24h2(path: &DISPLAYCONFIG_PATH_INFO) -> Option<u32> {
    let mut info = AdvancedColorInfo2 {
        header: header(
            GET_ADVANCED_COLOR_INFO_2,
            size_of::<AdvancedColorInfo2>(),
            path,
        ),
        ..Default::default()
    };
    // SAFETY: a request of the size its header says, written whole.
    let error = unsafe { DisplayConfigGetDeviceInfo((&raw mut info).cast()) };
    (error == 0).then_some(info.flags)
}

/// The older answer for a path's monitor.
fn flags_before(path: &DISPLAYCONFIG_PATH_INFO) -> Option<u32> {
    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: header(
            DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(),
            path,
        ),
        ..Default::default()
    };
    // SAFETY: as above.
    if unsafe { DisplayConfigGetDeviceInfo((&raw mut info).cast()) } != 0 {
        return None;
    }
    // SAFETY: the union's whole word.
    Some(unsafe { info.Anonymous.value })
}

/// A request's header for a path's monitor: the calls about colour name the
/// target, not the picture.
fn header(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    size: usize,
    path: &DISPLAYCONFIG_PATH_INFO,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: path.targetInfo.adapterId,
        id: path.targetInfo.id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_24h2_as_measured() {
        // Our display on this PC, 2026-12-20: HDR offered and off, then on.
        assert_eq!(offered_24h2(0x51), Some(false));
        assert_eq!(offered_24h2(0x73), Some(true));
        // A monitor with HDR off and wide colour on: HDR stays off.
        assert_eq!(offered_24h2(0xd7), Some(false));
        // Wide colour alone is no HDR.
        assert_eq!(offered_24h2(0xc1), None);
        assert_eq!(offered_24h2(0), None);
    }

    #[test]
    fn answers_before_24h2() {
        // Windows 10 and 1809 for our display, 2026-12-20: nothing offered.
        assert_eq!(offered_before(0), None);
        assert_eq!(offered_before(ADVANCED_SUPPORTED), Some(false));
        assert_eq!(offered_before(ADVANCED_SUPPORTED | ADVANCED_ON), Some(true));
        assert_eq!(
            offered_before(ADVANCED_SUPPORTED | ADVANCED_ON | WIDE_COLOUR_FORCED),
            Some(false),
            "wide colour forced on an SDR picture"
        );
        assert_eq!(
            offered_before(ADVANCED_SUPPORTED | ADVANCED_FORCED_OFF),
            None,
            "forced off"
        );
    }

    #[test]
    fn the_newer_structures_are_as_the_sdk_lays_them() {
        assert_eq!(size_of::<AdvancedColorInfo2>(), 36);
        assert_eq!(size_of::<SetHdrState>(), 24);
    }
}

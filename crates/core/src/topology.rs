//! Which monitors show a picture of their own. When a display is added,
//! Windows 10 can make it, or one that's already there, a copy of another
//! monitor. And which display is the primary one.

use std::collections::BTreeSet;
use std::io;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS,
    QUERY_DISPLAY_CONFIG_FLAGS, QueryDisplayConfig, SDC_APPLY, SDC_SAVE_TO_DATABASE,
    SDC_TOPOLOGY_EXTEND, SDC_USE_SUPPLIED_DISPLAY_CONFIG, SetDisplayConfig,
};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID};
use windows_sys::Win32::Graphics::Gdi::DISPLAYCONFIG_PATH_ACTIVE;

/// How long an added display may take to show on the desktop.
const ARRIVAL: Duration = Duration::from_secs(5);
/// How often to look for it.
const LOOK: Duration = Duration::from_millis(50);

/// The desktop before an add.
#[derive(Debug)]
pub struct Before {
    /// How many monitors are on.
    on: usize,
}

/// Look at the desktop before an add, for [`Before::extend_copies`] after it.
/// None where a monitor is a copy already, which is someone's choice, or
/// where this session can't see the desktop.
pub fn before_add() -> Option<Before> {
    let shown = paths(QDC_ONLY_ACTIVE_PATHS)?;
    (!has_copies(&shown)).then_some(Before { on: shown.len() })
}

impl Before {
    /// Wait for the added display, and when a monitor became a copy of
    /// another, extend the desktop over them all. Windows remembers that for
    /// this set of monitors. Not where one is off, as it could come on. True
    /// when it was needed and done.
    pub fn extend_copies(self) -> io::Result<bool> {
        let start = Instant::now();
        // While Windows rearranges the monitors it doesn't answer, so the
        // first look that has the display has where they all end up.
        let shown = loop {
            match paths(QDC_ONLY_ACTIVE_PATHS) {
                Some(shown) if shown.len() > self.on => break shown,
                _ if start.elapsed() > ARRIVAL => return Ok(false),
                _ => thread::sleep(LOOK),
            }
        };
        if !has_copies(&shown) || paths(QDC_ALL_PATHS).is_none_or(|all| has_one_off(&all)) {
            return Ok(false);
        }
        // SAFETY: no paths and no modes: they're Windows' to choose.
        match unsafe { SetDisplayConfig(0, null(), 0, null(), SDC_APPLY | SDC_TOPOLOGY_EXTEND) } {
            0 => Ok(true),
            error => Err(io::Error::from_raw_os_error(error)),
        }
    }
}

/// The paths from a picture to a monitor: the ones in use, one for each
/// monitor that's on, or all there could be. None where Windows won't say, as
/// outside of the console's session.
pub(crate) fn paths(which: QUERY_DISPLAY_CONFIG_FLAGS) -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
    config(which).map(|(paths, _)| paths)
}

/// The paths and their modes, as asked; none where this session can't see
/// the desktop.
fn config(
    which: QUERY_DISPLAY_CONFIG_FLAGS,
) -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    // Again when the monitors change between the two calls.
    for _ in 0..5 {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: both take the answer.
        if unsafe { GetDisplayConfigBufferSizes(which, &mut path_count, &mut mode_count) } != 0 {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: both lists are as long as their counts say.
        let error = unsafe {
            QueryDisplayConfig(
                which,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                null_mut(),
            )
        };
        match error {
            0 => {
                paths.truncate(path_count as usize);
                modes.truncate(mode_count as usize);
                return Some((paths, modes));
            }
            ERROR_INSUFFICIENT_BUFFER => {}
            _ => return None,
        }
    }
    None
}

/// Two of the monitors that are on show the same picture.
fn has_copies(shown: &[DISPLAYCONFIG_PATH_INFO]) -> bool {
    let pictures: BTreeSet<_> = shown
        .iter()
        .map(|path| end(path.sourceInfo.adapterId, path.sourceInfo.id))
        .collect();
    pictures.len() < shown.len()
}

/// A connected monitor is on none of the paths in use.
fn has_one_off(all: &[DISPLAYCONFIG_PATH_INFO]) -> bool {
    let monitor =
        |path: &DISPLAYCONFIG_PATH_INFO| end(path.targetInfo.adapterId, path.targetInfo.id);
    let on: BTreeSet<_> = all
        .iter()
        .filter(|path| path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0)
        .map(monitor)
        .collect();
    all.iter()
        .any(|path| path.targetInfo.targetAvailable != 0 && !on.contains(&monitor(path)))
}

/// Make the display `\\.\DISPLAYn` the primary one: every picture moves by
/// its position, so it lands at the desktop's origin, which is what makes a
/// display primary; all at once, and saved as Settings saves it. **The
/// positions alone change**, where v1's way -- each display's position written
/// to its own record, then every record applied -- put a display back at
/// whatever mode its record still held: a 120 Hz monitor at 60, measured.
/// False when the display isn't on, or the system refused.
pub(crate) fn make_primary(device_name: &str) -> bool {
    let Some((paths, mut modes)) = config(QDC_ONLY_ACTIVE_PATHS) else {
        return false;
    };
    let Some(at) = paths
        .iter()
        .find(|path| source_name(path).eq_ignore_ascii_case(device_name))
        .and_then(|path| picture(&modes, path))
    else {
        return false;
    };
    if at == (0, 0) {
        return true;
    }
    shift(&mut modes, at);
    // SAFETY: the paths and modes of one query, the pictures moved.
    let error = unsafe {
        SetDisplayConfig(
            paths.len() as u32,
            paths.as_ptr(),
            modes.len() as u32,
            modes.as_ptr(),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_SAVE_TO_DATABASE,
        )
    };
    error == 0
}

/// Where a path's picture sits on the desktop.
fn picture(
    modes: &[DISPLAYCONFIG_MODE_INFO],
    path: &DISPLAYCONFIG_PATH_INFO,
) -> Option<(i32, i32)> {
    // SAFETY: the plain index, as the configuration was asked without the
    // virtual-mode layout.
    let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
    let mode = modes
        .get(index as usize)
        .filter(|mode| mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)?;
    // SAFETY: a picture's mode, as its type says.
    let position = unsafe { mode.Anonymous.sourceMode.position };
    Some((position.x, position.y))
}

/// Move every picture by `by`, back: the one at `by` lands at the origin.
fn shift(modes: &mut [DISPLAYCONFIG_MODE_INFO], by: (i32, i32)) {
    for mode in modes
        .iter_mut()
        .filter(|mode| mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
    {
        // SAFETY: a picture's mode, as its type says.
        let position = unsafe { &mut mode.Anonymous.sourceMode.position };
        position.x -= by.0;
        position.y -= by.1;
    }
}

/// The system's name for a path's picture, `\\.\DISPLAYn`; empty when it
/// won't say.
pub(crate) fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> String {
    let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    name.header.adapterId = path.sourceInfo.adapterId;
    name.header.id = path.sourceInfo.id;
    // SAFETY: a request of the size it says.
    if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
        return String::new();
    }
    let end = name
        .viewGdiDeviceName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(name.viewGdiDeviceName.len());
    String::from_utf16_lossy(&name.viewGdiDeviceName[..end])
}

/// A picture or a monitor: each adapter numbers its own.
fn end(adapter: LUID, id: u32) -> (i32, u32, u32) {
    (adapter.HighPart, adapter.LowPart, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: (u32, u32) = (1, 0x100);
    const VIRTUAL: (u32, u32) = (2, 0x100);

    /// A path from a picture of an adapter to a connected monitor.
    fn path(picture: (u32, u32), monitor: (u32, u32), in_use: bool) -> DISPLAYCONFIG_PATH_INFO {
        let mut path = DISPLAYCONFIG_PATH_INFO::default();
        (path.sourceInfo.adapterId.LowPart, path.sourceInfo.id) = picture;
        (path.targetInfo.adapterId.LowPart, path.targetInfo.id) = monitor;
        path.targetInfo.targetAvailable = 1;
        path.flags = if in_use { DISPLAYCONFIG_PATH_ACTIVE } else { 0 };
        path
    }

    #[test]
    fn tells_a_copy_from_another_adapters_picture() {
        // Both are picture 0, each its adapter's own.
        let extended = [path((1, 0), PANEL, true), path((2, 0), VIRTUAL, true)];
        assert!(!has_copies(&extended));
        // As Windows 10 showed it: the copy is a monitor of the panel's
        // adapter then.
        let copied = [
            path((1, 0), PANEL, true),
            path((1, 0), (1, 0x300_0100), true),
            path((2, 1), (2, 0x101), true),
        ];
        assert!(has_copies(&copied));
        assert!(!has_copies(&[]));
    }

    /// A picture's mode at `at`, or a monitor's.
    fn mode(source: bool, at: (i32, i32)) -> DISPLAYCONFIG_MODE_INFO {
        let mut mode = DISPLAYCONFIG_MODE_INFO::default();
        if source {
            mode.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
            mode.Anonymous.sourceMode.position.x = at.0;
            mode.Anonymous.sourceMode.position.y = at.1;
        }
        mode
    }

    fn at(mode: &DISPLAYCONFIG_MODE_INFO) -> (i32, i32) {
        // SAFETY: plain data.
        let position = unsafe { mode.Anonymous.sourceMode.position };
        (position.x, position.y)
    }

    /// **The new primary lands at the origin and every picture keeps its
    /// place beside it**; a monitor's mode is no picture and stays as it is.
    #[test]
    fn a_new_primary_moves_every_picture_by_its_place() {
        let mut modes = [
            mode(true, (0, 0)),
            mode(false, (0, 0)),
            mode(true, (2560, 0)),
            mode(false, (0, 0)),
            mode(true, (4480, -200)),
        ];
        let before_monitor = modes[1];
        let mut path = DISPLAYCONFIG_PATH_INFO::default();
        path.sourceInfo.Anonymous.modeInfoIdx = 2;
        let place = picture(&modes, &path).expect("a picture");
        assert_eq!(place, (2560, 0));
        shift(&mut modes, place);
        assert_eq!(at(&modes[0]), (-2560, 0));
        assert_eq!(at(&modes[2]), (0, 0), "the new primary");
        assert_eq!(at(&modes[4]), (1920, -200));
        assert_eq!(modes[1].infoType, before_monitor.infoType);
        assert_eq!(at(&modes[1]), at(&before_monitor), "a monitor's mode");
        // A path whose index is a monitor's mode, or past the list, has none.
        path.sourceInfo.Anonymous.modeInfoIdx = 1;
        assert_eq!(picture(&modes, &path), None);
        path.sourceInfo.Anonymous.modeInfoIdx = 9;
        assert_eq!(picture(&modes, &path), None);
    }

    #[test]
    fn sees_a_connected_monitor_thats_off() {
        let mut empty = path((2, 1), (2, 0x101), false);
        empty.targetInfo.targetAvailable = 0;
        let mut all = vec![
            path((1, 0), PANEL, true),
            // Another picture the panel could show.
            path((1, 1), PANEL, false),
            path((2, 0), VIRTUAL, false),
            empty,
        ];
        assert!(has_one_off(&all));
        // A connector with nothing on it is no monitor.
        all.remove(2);
        assert!(!has_one_off(&all));
    }
}

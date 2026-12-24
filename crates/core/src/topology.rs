//! The desktop's arrangement: which monitors are on, each with a picture of its
//! own, and which display is the primary one.
//!
//! Windows remembers an arrangement for every set of monitors, and puts it back
//! when the set is there again. So an added display can come up off, as someone
//! left it once; it can turn a real monitor off, where only the virtual display
//! was used; and Windows 10 can make it, or one that's already there, a copy of
//! another monitor.

use std::collections::BTreeSet;
use std::io;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes,
    QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS, QUERY_DISPLAY_CONFIG_FLAGS, QueryDisplayConfig,
    SDC_ALLOW_CHANGES, SDC_APPLY, SDC_SAVE_TO_DATABASE, SDC_TOPOLOGY_EXTEND,
    SDC_USE_DATABASE_CURRENT, SDC_USE_SUPPLIED_DISPLAY_CONFIG, SDC_VALIDATE, SetDisplayConfig,
};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, LUID};
use windows_sys::Win32::Graphics::Gdi::{
    DISPLAYCONFIG_PATH_ACTIVE, DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
};
use windows_sys::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSGetActiveConsoleSessionId,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

use crate::gpu::is_indirect;

/// How long an added display may take to come.
const ARRIVAL: Duration = Duration::from_secs(5);
/// How long one that came is Windows' to turn on, before it's turned on here.
const WINDOWS_OWN: Duration = Duration::from_secs(1);
/// How often to look.
const LOOK: Duration = Duration::from_millis(50);

/// Whether this program's session is the one on the PC's own screens: not one
/// over Remote Desktop, nor SSH's or a service's. Another session doesn't see
/// those screens' displays at all.
pub fn on_the_screens() -> bool {
    let mut session = 0;
    // SAFETY: `session` takes the answer.
    let known = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } != 0;
    // SAFETY: a plain query.
    known && session == unsafe { WTSGetActiveConsoleSessionId() }
}

/// Whether Windows lets this program arrange the desktop now, its displays'
/// modes and places. It doesn't from another session than the one on the
/// screens, nor while the PC is locked or Windows asks for permission: a
/// display added then comes up as Windows remembers it. Nothing is changed to
/// find out.
pub fn may_arrange() -> bool {
    // SAFETY: no paths and no modes: what Windows has saved for these monitors,
    // to be checked and not applied.
    let answer = unsafe {
        SetDisplayConfig(
            0,
            null(),
            0,
            null(),
            SDC_VALIDATE | SDC_USE_DATABASE_CURRENT,
        )
    };
    on_the_screens() && answer.cast_unsigned() != ERROR_ACCESS_DENIED
}

/// What had to be done after an add for every monitor to show a picture of its
/// own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settled {
    /// Nothing: Windows showed the display beside the others.
    AsItCame,
    /// The display came up off, and was turned on.
    TurnedOn,
    /// A monitor had become a copy of another, and the desktop was extended.
    Extended,
}

/// The desktop before an add.
pub struct Before(Layout);

/// Look at the desktop before an add. None where this program can't see it, or
/// may not arrange it after.
pub fn before_add() -> Option<Before> {
    layout().filter(|_| may_arrange()).map(Before)
}

impl Before {
    /// Wait for the display just added, the monitor of `code` at the connector
    /// `uid`, and have it on: Windows leaves it off where it was once turned
    /// off beside these monitors. And when the add made a monitor a copy of
    /// another, extend the desktop over them all; not where one was a copy
    /// already, which is someone's choice, nor where one is off, as it could
    /// come on. Windows remembers either for this set of monitors.
    pub fn settle(&self, code: &str, uid: u32) -> io::Result<Settled> {
        let failed = |code: u32| io::Error::from_raw_os_error(code.cast_signed());
        let Some((adapter, target)) = until(ARRIVAL, || monitor(code, uid)) else {
            return Ok(Settled::AsItCame);
        };
        // While Windows rearranges the monitors it doesn't answer, so the
        // first look that has the display has where they all end up.
        let on = until(WINDOWS_OWN, || {
            (is_on(adapter, target) || is_copy(adapter, target)).then_some(())
        });
        if on.is_none() {
            activate(adapter, target, None, may_save(adapter)).map_err(failed)?;
            return Ok(Settled::TurnedOn);
        }
        let copied = !has_copies(&self.0.paths)
            && paths(QDC_ONLY_ACTIVE_PATHS).is_some_and(|shown| has_copies(&shown));
        if !copied || paths(QDC_ALL_PATHS).is_none_or(|all| has_one_off(&all)) {
            return Ok(Settled::AsItCame);
        }
        // SAFETY: no paths and no modes: they're Windows' to choose.
        match unsafe { SetDisplayConfig(0, null(), 0, null(), SDC_APPLY | SDC_TOPOLOGY_EXTEND) } {
            0 => Ok(Settled::Extended),
            error => Err(io::Error::from_raw_os_error(error)),
        }
    }

    /// Whether a monitor that was on goes off `within` this time, and is still
    /// connected: Windows put back an arrangement without it, such as "Second
    /// screen only", which somebody chose once with these same monitors. Once
    /// `enough` says so, it looks one last time.
    pub fn goes_dark(&self, within: Duration, enough: impl Fn() -> bool) -> bool {
        until(within, || {
            let last = enough();
            let dark = self.went_dark();
            (dark || last).then_some(dark)
        })
        .unwrap_or(false)
    }

    /// The same, as it is now.
    pub fn went_dark(&self) -> bool {
        paths(QDC_ALL_PATHS).is_some_and(|now| {
            dark(&self.0.paths, &now)
                .into_iter()
                // Windows 10's copies are on, as another adapter's monitors.
                .any(|(adapter, target)| !is_copy(adapter, target))
        })
    }

    /// Have the monitors back that went dark, each as it was, and the display
    /// that turned them off beside them. Windows remembers that for this set
    /// of monitors.
    pub fn light_again(&self) -> io::Result<()> {
        let failed = |code: u32| io::Error::from_raw_os_error(code.cast_signed());
        let now = paths(QDC_ONLY_ACTIVE_PATHS).unwrap_or_default();
        let before = &self.0.paths;
        let added = now
            .iter()
            .find(|path| before.iter().all(|was| to(was) != to(path)))
            .ok_or_else(|| io::Error::other("no added display"))?;
        let adapter = joined(added.targetInfo.adapterId);
        let save = has_real_beside(before, adapter);
        activate(adapter, added.targetInfo.id, Some(&self.0), save).map_err(failed)
    }
}

/// Turn on the connected monitor of `code` at the connector `uid`, beside what
/// is on. Windows remembers that for this set of monitors.
pub(crate) fn turn_on(code: &str, uid: u32) -> io::Result<()> {
    let (adapter, target) =
        monitor(code, uid).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    activate(adapter, target, None, may_save(adapter))
        .map_err(|code| io::Error::from_raw_os_error(code.cast_signed()))
}

/// Whether the monitor of `code` at the connector `uid` goes `within` this
/// time. While Windows rearranges the ones that are left it doesn't answer, so
/// they are where they stay once it has gone.
pub(crate) fn goes(code: &str, uid: u32, within: Duration) -> bool {
    until(within, || {
        let all = paths(QDC_ALL_PATHS)?;
        find(&all, code, uid).is_none().then_some(())
    })
    .is_some()
}

/// Look until `ready` answers, or for `limit`.
fn until<T>(limit: Duration, mut ready: impl FnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    loop {
        if let Some(value) = ready() {
            return Some(value);
        }
        if start.elapsed() >= limit {
            return None;
        }
        thread::sleep(LOOK);
    }
}

/// The adapter and the target of the connected monitor whose device has this
/// `code`, such as `PSCCDD0`, at the connector `uid`.
fn monitor(code: &str, uid: u32) -> Option<(u64, u32)> {
    find(&paths(QDC_ALL_PATHS)?, code, uid)
}

/// The same, among `all` the paths there could be.
fn find(all: &[DISPLAYCONFIG_PATH_INFO], code: &str, uid: u32) -> Option<(u64, u32)> {
    let code = format!("#{}#", code.to_ascii_uppercase());
    all.iter()
        .filter(|path| path.targetInfo.targetAvailable != 0 && path.targetInfo.id == uid)
        .find(|path| device(path).is_some_and(|path| path.to_ascii_uppercase().contains(&code)))
        .map(|path| (joined(path.targetInfo.adapterId), uid))
}

/// Whether the monitor at `adapter`'s `target` has a picture of its own.
fn is_on(adapter: u64, target: u32) -> bool {
    paths(QDC_ONLY_ACTIVE_PATHS)
        .is_some_and(|shown| shown.iter().any(|path| targets(path, adapter, target)))
}

/// The monitors that are on, what each shows and at which mode.
#[derive(Clone)]
pub struct Layout {
    pub paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    pub modes: Vec<DISPLAYCONFIG_MODE_INFO>,
}

/// The layout now; none where this session can't see the desktop.
pub fn layout() -> Option<Layout> {
    config(QDC_ONLY_ACTIVE_PATHS)
}

/// The paths from a picture to a monitor: the ones in use, one for each
/// monitor that's on, or all there could be. None where Windows won't say, as
/// outside of the console's session.
pub(crate) fn paths(which: QUERY_DISPLAY_CONFIG_FLAGS) -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
    config(which).map(|config| config.paths)
}

/// The paths and their modes, as asked; none where this session can't see
/// the desktop.
fn config(which: QUERY_DISPLAY_CONFIG_FLAGS) -> Option<Layout> {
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
                return Some(Layout { paths, modes });
            }
            ERROR_INSUFFICIENT_BUFFER => {}
            _ => return None,
        }
    }
    None
}

/// Whether the monitor at `adapter`'s `target` is lit as a copy of another,
/// as Windows 10 does with one it hasn't seen beside the others. It's then a
/// monitor of the GPU's adapter, known by its device alone.
pub fn is_copy(adapter: u64, target: u32) -> bool {
    let Some(ours) = connected(adapter, target).and_then(|path| device(&path)) else {
        return false;
    };
    paths(QDC_ONLY_ACTIVE_PATHS).is_some_and(|shown| {
        shown
            .iter()
            .any(|path| !targets(path, adapter, target) && device(path).as_ref() == Some(&ours))
    })
}

/// A path that could show the monitor at `adapter`'s `target`.
fn connected(adapter: u64, target: u32) -> Option<DISPLAYCONFIG_PATH_INFO> {
    paths(QDC_ALL_PATHS)?
        .into_iter()
        .find(|path| targets(path, adapter, target) && path.targetInfo.targetAvailable != 0)
}

/// Make the monitor active beside `before`, the layout it arrived to, or
/// beside what is on now: those paths and one more, from a source of its
/// adapter none of them uses, the system choosing its mode and place. Where
/// it's a copy of another monitor, it's one no longer, and the other is as it
/// was `before`. Saved to the system's store only when asked.
pub fn activate(adapter: u64, target: u32, before: Option<&Layout>, save: bool) -> Result<(), u32> {
    let all = paths(QDC_ALL_PATHS).ok_or(1u32)?;
    let Layout { mut paths, modes } = match before {
        Some(layout) => layout.clone(),
        None => layout().ok_or(1u32)?,
    };
    let ours = connected(adapter, target).and_then(|path| device(&path));
    paths
        .retain(|path| !targets(path, adapter, target) && (ours.is_none() || device(path) != ours));
    paths.push(one_more(&all, &paths, adapter, target).ok_or(1u32)?);
    let mut flags = SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
    if save {
        flags |= SDC_SAVE_TO_DATABASE;
    }
    // SAFETY: the paths and modes of one query, and the path added from
    // another, its modes left to the system.
    let status = unsafe {
        SetDisplayConfig(
            paths.len() as u32,
            paths.as_ptr(),
            modes.len() as u32,
            modes.as_ptr(),
            flags,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(status.cast_unsigned())
    }
}

/// The path that lights the monitor at `adapter`'s `target` beside `lit`: of
/// `all` there could be, the one from its adapter's first picture that none of
/// those uses, its mode left to the system.
fn one_more(
    all: &[DISPLAYCONFIG_PATH_INFO],
    lit: &[DISPLAYCONFIG_PATH_INFO],
    adapter: u64,
    target: u32,
) -> Option<DISPLAYCONFIG_PATH_INFO> {
    let used = |source: u32| {
        lit.iter()
            .any(|p| joined(p.sourceInfo.adapterId) == adapter && p.sourceInfo.id == source)
    };
    let mut path = *all
        .iter()
        .filter(|p| targets(p, adapter, target) && joined(p.sourceInfo.adapterId) == adapter)
        .filter(|p| !used(p.sourceInfo.id))
        .min_by_key(|p| p.sourceInfo.id)?;
    path.flags = DISPLAYCONFIG_PATH_ACTIVE;
    path.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    Some(path)
}

/// An active path, as the save decision reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lit {
    adapter: u64,
    technology: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY,
    /// The kernel's word that the path's adapter is a virtual display's;
    /// none where it does not say.
    indirect: Option<bool>,
}

/// Whether `path` is a display of another adapter than `ours` and not a
/// virtual one. **A virtual display reports whatever technology its driver
/// chose** -- DisplayPort, HDMI -- so the kernel's word on its adapter counts
/// first, and an indirect technology as well.
fn real_beside(path: Lit, ours: u64) -> bool {
    path.adapter != ours
        && path.indirect != Some(true)
        && path.technology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED
        && path.technology != DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL
}

/// Whether one of these active paths leads to a display of another adapter
/// than `ours`, and not to a virtual one.
fn has_real_beside(shown: &[DISPLAYCONFIG_PATH_INFO], ours: u64) -> bool {
    shown.iter().any(|path| {
        let adapter = joined(path.targetInfo.adapterId);
        let lit = Lit {
            adapter,
            technology: path.targetInfo.outputTechnology,
            indirect: is_indirect(adapter.cast_signed()),
        };
        real_beside(lit, ours)
    })
}

/// Whether Windows may save the arrangement there is now, with `adapter`'s
/// virtual displays in it. **Not where a real monitor is connected and none is
/// on**: at a later boot it would stay dark until the virtual displays' driver
/// has started. With none connected, on a headless PC, there is nobody to
/// leave in the dark, and a mode that isn't saved is gone after a restart.
pub fn may_save(adapter: u64) -> bool {
    paths(QDC_ALL_PATHS).is_some_and(|all| leaves_none_dark(&all, adapter))
}

/// Of `all` the paths there could be: a real monitor is on, or none is
/// connected.
fn leaves_none_dark(all: &[DISPLAYCONFIG_PATH_INFO], adapter: u64) -> bool {
    let (on, off): (Vec<_>, Vec<_>) = all
        .iter()
        .filter(|path| path.targetInfo.targetAvailable != 0)
        .partition(|path| path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0);
    has_real_beside(&on, adapter) || !has_real_beside(&off, adapter)
}

/// The monitor's device, `\\?\DISPLAY#PSCCDD0#...`, the same whichever
/// adapter's path it is on.
fn device(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
    name.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
    name.header.adapterId = path.targetInfo.adapterId;
    name.header.id = path.targetInfo.id;
    // SAFETY: a request of the size it says.
    if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0 {
        return None;
    }
    let end = name.monitorDevicePath.iter().position(|&c| c == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&name.monitorDevicePath[..end]))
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
    let on = lit(all);
    all.iter()
        .any(|path| path.targetInfo.targetAvailable != 0 && !on.contains(&to(path)))
}

/// The monitors that were on `before`, are still connected, and are on none of
/// the paths in use of `all` there could be now: each its adapter and target.
fn dark(before: &[DISPLAYCONFIG_PATH_INFO], all: &[DISPLAYCONFIG_PATH_INFO]) -> Vec<(u64, u32)> {
    let on = lit(all);
    let connected: BTreeSet<_> = all
        .iter()
        .filter(|path| path.targetInfo.targetAvailable != 0)
        .map(to)
        .collect();
    before
        .iter()
        .filter(|path| connected.contains(&to(path)) && !on.contains(&to(path)))
        .map(|path| (joined(path.targetInfo.adapterId), path.targetInfo.id))
        .collect()
}

/// The monitors on the paths in use.
fn lit(all: &[DISPLAYCONFIG_PATH_INFO]) -> BTreeSet<(i32, u32, u32)> {
    all.iter()
        .filter(|path| path.flags & DISPLAYCONFIG_PATH_ACTIVE != 0)
        .map(to)
        .collect()
}

/// Make the display `\\.\DISPLAYn` the primary one: every picture moves by
/// its position, so it lands at the desktop's origin, which is what makes a
/// display primary; all at once, and saved as Settings saves it. **The
/// positions alone change**, where v1's way -- each display's position written
/// to its own record, then every record applied -- put a display back at
/// whatever mode its record still held: a 120 Hz monitor at 60, measured.
/// False when the display isn't on, or the system refused.
pub(crate) fn make_primary(device_name: &str) -> bool {
    let Some(Layout { paths, mut modes }) = layout() else {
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
pub fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> String {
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

/// The monitor a path leads to.
fn to(path: &DISPLAYCONFIG_PATH_INFO) -> (i32, u32, u32) {
    end(path.targetInfo.adapterId, path.targetInfo.id)
}

/// Whether a path leads to the monitor at `adapter`'s `target`.
pub fn targets(path: &DISPLAYCONFIG_PATH_INFO, adapter: u64, target: u32) -> bool {
    joined(path.targetInfo.adapterId) == adapter && path.targetInfo.id == target
}

/// An adapter's LUID as one number.
pub fn joined(luid: LUID) -> u64 {
    u64::from(luid.LowPart) | (u64::from(luid.HighPart.cast_unsigned()) << 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    use windows_sys::Win32::Devices::Display::DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL;

    const PANEL: (u32, u32) = (1, 0x100);
    const VIRTUAL: (u32, u32) = (2, 0x100);

    const OURS: u64 = 7;
    const DP: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY =
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL;

    /// **Another vendor's virtual display is no reason to save, whatever
    /// technology it reports**: the kernel calls its adapter indirect. A panel
    /// of another adapter is, and the technology still counts where the
    /// kernel says nothing.
    #[test]
    fn a_virtual_display_reporting_displayport_is_not_a_real_one() {
        let lit = |adapter, technology, indirect| Lit {
            adapter,
            technology,
            indirect,
        };
        assert!(real_beside(lit(1, DP, Some(false)), OURS), "a panel");
        assert!(
            !real_beside(lit(2, DP, Some(true)), OURS),
            "another vendor's virtual display, reported as DisplayPort"
        );
        assert!(!real_beside(lit(OURS, DP, Some(false)), OURS), "our own");
        assert!(
            !real_beside(
                lit(3, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_WIRED, None),
                OURS
            ),
            "the kernel silent, an indirect technology"
        );
        assert!(
            real_beside(lit(4, DP, None), OURS),
            "the kernel silent, a panel's technology"
        );
    }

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

    /// **A program that isn't on the desktop shown may arrange nothing**, as
    /// while the PC is locked: a thread on a desktop of its own, which never
    /// shows, stands there in the same way.
    #[test]
    fn arranges_nothing_from_a_desktop_that_isnt_shown() {
        use windows_sys::Win32::Foundation::GENERIC_ALL;
        use windows_sys::Win32::System::StationsAndDesktops::{
            CloseDesktop, CreateDesktopW, SetThreadDesktop,
        };
        let name = crate::wide::to_wide(&format!("vdd-core-test-{}", std::process::id()));
        // SAFETY: a NUL-terminated name, default security.
        let desktop = unsafe {
            CreateDesktopW(
                name.as_ptr(),
                null(),
                null_mut(),
                0,
                GENERIC_ALL,
                null_mut(),
            )
        };
        assert!(!desktop.is_null(), "{}", io::Error::last_os_error());
        let there = desktop as usize;
        let may = thread::spawn(move || {
            // SAFETY: the desktop made above, open until this thread has ended,
            // which has no window.
            assert_ne!(unsafe { SetThreadDesktop(there as _) }, 0);
            may_arrange()
        })
        .join()
        .expect("the thread");
        // SAFETY: made above, and no thread is on it any more.
        unsafe { CloseDesktop(desktop) };
        assert!(!may);
    }

    /// Windows put back "Second screen only": the panel is connected and on no
    /// path in use, where it was on before the display came.
    #[test]
    fn sees_a_monitor_the_add_turned_off() {
        let before = [path((1, 0), PANEL, true)];
        let beside = [path((1, 0), PANEL, true), path((2, 0), VIRTUAL, true)];
        assert!(dark(&before, &beside).is_empty());
        let mut only = [path((1, 0), PANEL, false), path((2, 0), VIRTUAL, true)];
        assert_eq!(dark(&before, &only), [(1, 0x100)]);
        // Off already, as someone had it: not the add's doing.
        assert!(dark(&[], &only).is_empty());
        // Unplugged meanwhile, or a laptop's lid closed: gone, not dark.
        only[0].targetInfo.targetAvailable = 0;
        assert!(dark(&before, &only).is_empty());
    }

    /// A mode set on a PC without a monitor lasts over a restart; with a dark
    /// monitor beside it, it doesn't, or that one would stay dark at the next.
    #[test]
    fn saves_no_arrangement_that_leaves_a_monitor_dark() {
        let ours = u64::from(VIRTUAL.0);
        let on = path((2, 0), VIRTUAL, true);
        assert!(leaves_none_dark(&[on, path((1, 0), PANEL, true)], ours));
        assert!(!leaves_none_dark(&[on, path((1, 0), PANEL, false)], ours));
        assert!(leaves_none_dark(&[on], ours), "a headless PC");
        // A connector with nothing in it is no monitor.
        let mut empty = path((1, 0), PANEL, false);
        empty.targetInfo.targetAvailable = 0;
        assert!(leaves_none_dark(&[on, empty], ours));
    }

    /// The next add doesn't wait for the last one's watch to end.
    #[test]
    fn watches_no_longer_than_told() {
        let before = Before(Layout {
            paths: Vec::new(),
            modes: Vec::new(),
        });
        let start = Instant::now();
        assert!(!before.goes_dark(Duration::from_secs(60), || true));
        assert!(start.elapsed() < Duration::from_secs(30));
    }

    /// The display is lit from its own adapter's first free picture, and Windows
    /// chooses its mode.
    #[test]
    fn lights_a_monitor_from_a_picture_nothing_uses() {
        let (ours, second) = (VIRTUAL, (2, 0x101));
        let all = [
            path((1, 0), PANEL, true),
            path((1, 1), PANEL, false),
            path((2, 0), ours, true),
            path((2, 0), second, false),
            path((2, 1), ours, false),
            path((2, 2), second, false),
            path((2, 1), second, false),
        ];
        let lit = [all[0], all[2]];
        let more = one_more(&all, &lit, 2, 0x101).expect("a free picture");
        assert_eq!((more.sourceInfo.id, more.targetInfo.id), (1, 0x101));
        assert_eq!(more.flags, DISPLAYCONFIG_PATH_ACTIVE);
        // SAFETY: plain data.
        let modes = unsafe {
            (
                more.sourceInfo.Anonymous.modeInfoIdx,
                more.targetInfo.Anonymous.modeInfoIdx,
            )
        };
        assert_eq!(
            modes,
            (
                DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
                DISPLAYCONFIG_PATH_MODE_IDX_INVALID
            )
        );
        // With nothing lit it's the first; with every picture used, none.
        assert_eq!(
            one_more(&all, &[], 2, 0x101)
                .expect("a picture")
                .sourceInfo
                .id,
            0
        );
        let full = [
            path((2, 0), ours, true),
            path((2, 1), ours, true),
            path((2, 2), ours, true),
        ];
        assert!(one_more(&all, &full, 2, 0x101).is_none());
        // Another adapter's picture is no use to it.
        assert!(one_more(&all, &lit, 3, 0x101).is_none());
    }
}

//! A driver and a desktop made up for the header's calls about displays: what
//! it asks of them is answered here, and nothing reaches this PC's own.
//!
//! The desktop has one monitor of another adapter, its panel. What Windows
//! does with a monitor that arrives is the test's to say ([`Arrives`]), and
//! time passes by the header's looks at the desktop.
//!
//! What's asked wrongly is told among what was done ([`World::check`]): a
//! panic can't leave a function the header calls.

use core::ffi::c_void;
use std::cell::RefCell;

use parsec_idd_proto::control::{
    Entry, IOCTL_LIST, IOCTL_PLUG, IOCTL_REPLUG, IOCTL_UNPLUG, Lifetime, List, Plug, Plugged,
    Replug, Unplug,
};
use parsec_idd_proto::edid::Name;
use parsec_idd_proto::modes::Mode;
use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_RATIONAL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
    SDC_ALLOW_CHANGES, SDC_APPLY, SDC_USE_SUPPLIED_DISPLAY_CONFIG,
};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BUSY, ERROR_GEN_FAILURE, ERROR_INVALID_FUNCTION,
    ERROR_INVALID_PARAMETER, ERROR_NO_SYSTEM_RESOURCES, LUID,
};
use windows_sys::Win32::Graphics::Gdi::{
    DEVMODEW, DISPLAYCONFIG_PATH_ACTIVE, DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
};

use super::header::{AT_INDEX, Display, Driver, KEEP, Said};

/// The panel's adapter, and our driver's.
const PANEL: u64 = 0x1_0000_1111;
const OURS: u64 = 0x2222;
/// The GPU our displays are drawn on, once they are.
const GPU: u64 = 0x3333;

fn mode(width: u32, height: u32, hz: u32) -> Mode {
    Mode::new(width, height, hz)
}

/// What Windows does with a monitor that arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrives {
    /// Lights it by itself, a few looks later, at its own mode or at one it
    /// remembers for it.
    Lit(Option<Mode>),
    /// Leaves it dark: a program is to light it.
    Dark,
    /// Lights it as a copy of the panel, as Windows 10 does.
    Copied,
}

/// A monitor of the driver's.
#[derive(Debug, Clone)]
struct Monitor {
    target: u32,
    mode: Mode,
    modes: Vec<Mode>,
    kept: bool,
    ours: bool,
    name: Option<Name>,
    hdr: Option<bool>,
}

/// A display on the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lit {
    adapter: u64,
    target: u32,
    source: u32,
    x: i32,
    mode: Mode,
    turned: i32,
    /// The slot whose monitor it's a copy of the panel for.
    copy_of: Option<usize>,
}

#[derive(Debug)]
struct World {
    slots: [Option<Monitor>; 16],
    lit: Vec<Lit>,
    arrives: Arrives,
    /// Looks at the desktop until something happens of itself, and what: a
    /// slot's monitor lit or at another mode, a target dark.
    coming: Vec<(u32, usize, Mode)>,
    leaving: Vec<(u32, u32)>,
    /// Once a mode was put, Windows puts this one back, as when it restores
    /// what it remembers as the arrival completes.
    puts_back: Option<Mode>,
    /// It's taken off the desktop for that, and comes back by another name.
    away: bool,
    refuses: bool,
    /// With Windows 11 24H2's calls about HDR.
    newer: bool,
    targets: u32,
    /// What was done to the desktop, in order.
    done: Vec<String>,
}

impl World {
    fn new(arrives: Arrives) -> Self {
        Self {
            slots: [const { None }; 16],
            lit: vec![Lit {
                adapter: PANEL,
                target: 1,
                source: 0,
                x: 0,
                mode: mode(2560, 1440, 144),
                turned: 1,
                copy_of: None,
            }],
            arrives,
            coming: Vec::new(),
            leaving: Vec::new(),
            puts_back: None,
            away: false,
            refuses: false,
            newer: true,
            targets: 255,
            done: Vec::new(),
        }
    }

    /// What the header must not ask otherwise.
    fn check(&mut self, right: bool, what: &str) {
        if !right {
            self.done.push(format!("wrong: {what}"));
        }
    }

    fn arrive(&mut self, slot: usize) {
        let monitor = self.slots[slot].as_ref().unwrap();
        match self.arrives {
            Arrives::Lit(remembered) => {
                self.coming
                    .push((3, slot, remembered.unwrap_or(monitor.mode)));
            }
            Arrives::Dark => {}
            Arrives::Copied => self.copy(slot),
        }
    }

    /// Have the slot's monitor show a copy of the panel.
    fn copy(&mut self, slot: usize) {
        let target = self.slots[slot].as_ref().unwrap().target;
        self.lit.retain(|lit| lit.target != target);
        self.lit.push(Lit {
            adapter: PANEL,
            target: 70,
            source: 0,
            x: 0,
            mode: mode(2560, 1440, 144),
            turned: 1,
            copy_of: Some(slot),
        });
    }

    /// Light the slot's monitor on `source`, or on the first that's free.
    fn light(&mut self, slot: usize, mode: Mode, source: Option<u32>) {
        let Some(monitor) = &self.slots[slot] else {
            return;
        };
        let target = monitor.target;
        self.lit
            .retain(|lit| lit.copy_of != Some(slot) && lit.target != target);
        let used = |source: u32| {
            self.lit
                .iter()
                .any(|lit| (lit.adapter, lit.source) == (OURS, source))
        };
        let free = (u32::from(self.away)..).find(|source| !used(*source));
        let source = source.or(free).unwrap();
        let taken = used(source);
        self.check(!taken, "two displays on one source");
        self.lit.push(Lit {
            adapter: OURS,
            target,
            source,
            x: 2560,
            mode,
            turned: 1,
            copy_of: None,
        });
    }

    fn look(&mut self) {
        for (looks, _, _) in &mut self.coming {
            *looks -= 1;
        }
        for (looks, target) in &mut self.leaving {
            *looks -= 1;
            if *looks == 0 {
                self.lit.retain(|lit| lit.target != *target);
            }
        }
        self.leaving.retain(|(looks, _)| *looks > 0);
        let due: Vec<_> = self
            .coming
            .extract_if(.., |(left, ..)| *left == 0)
            .collect();
        for (_, slot, mode) in due {
            match self.lit_of(slot) {
                Some(lit) => lit.mode = mode,
                None => self.light(slot, mode, None),
            }
        }
    }

    fn lit_of(&mut self, slot: usize) -> Option<&mut Lit> {
        let target = self.slots[slot].as_ref()?.target;
        self.lit
            .iter_mut()
            .find(|lit| lit.adapter == OURS && lit.target == target)
    }

    /// The display GDI knows by `device`, and its monitor's modes.
    fn by_device(&mut self, device: &str) -> Option<(usize, Vec<Mode>)> {
        let at = self.lit.iter().position(|lit| device_of(lit) == device)?;
        let target = self.lit[at].target;
        let modes = self
            .slots
            .iter()
            .flatten()
            .find(|monitor| monitor.target == target)?
            .modes
            .clone();
        Some((at, modes))
    }

    /// The monitor's own name for the system, whichever path it's on.
    fn monitor_of(&self, adapter: u64, target: u32) -> Option<String> {
        if let Some(lit) = self.lit.iter().find(|lit| lit.target == target)
            && let Some(slot) = lit.copy_of
        {
            return Some(format!("\\\\?\\DISPLAY#OURS{slot}"));
        }
        if adapter == PANEL {
            return Some("\\\\?\\DISPLAY#PANEL".into());
        }
        let slot = self
            .slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|slot| slot.target == target))?;
        Some(format!("\\\\?\\DISPLAY#OURS{slot}"))
    }
}

fn device_of(lit: &Lit) -> String {
    format!(
        "\\\\.\\DISPLAY{}",
        lit.source + if lit.adapter == OURS { 10 } else { 1 }
    )
}

fn luid(value: u64) -> LUID {
    LUID {
        LowPart: value as u32,
        HighPart: ((value >> 32) as u32).cast_signed(),
    }
}

fn value(luid: LUID) -> u64 {
    u64::from(luid.LowPart) | (u64::from(luid.HighPart.cast_unsigned()) << 32)
}

thread_local! {
    static WORLD: RefCell<World> = RefCell::new(World::new(Arrives::Dark));
}

/// The world this test's thread is in.
fn world<T>(with: impl FnOnce(&mut World) -> T) -> T {
    WORLD.with_borrow_mut(with)
}

/// The driver of that world.
fn answers(code: u32, input: &[u8], output: &mut [u8]) -> Result<usize, u32> {
    world(|world| {
        let plugged = |world: &World, slot: usize, output: &mut [u8]| {
            Plugged {
                slot: slot as u32,
                os_target_id: world.slots[slot].as_ref().unwrap().target,
                os_adapter_luid: OURS,
            }
            .encode(output)
            .map_err(|_| ERROR_GEN_FAILURE)
        };
        match code {
            IOCTL_LIST => {
                let mut list = List::default();
                for (at, (entry, slot)) in list.entries.iter_mut().zip(&world.slots).enumerate() {
                    entry.slot = at as u32;
                    if let Some(monitor) = slot {
                        let lit = world.lit.iter().any(|lit| lit.target == monitor.target);
                        *entry = Entry {
                            slot: at as u32,
                            flags: Entry::IN_USE
                                | if monitor.ours { Entry::OWNED } else { 0 }
                                | if monitor.kept { Entry::KEPT } else { 0 }
                                | if lit { Entry::SWAPCHAIN } else { 0 },
                            width: monitor.mode.width,
                            height: monitor.mode.height,
                            refresh_hz: monitor.mode.refresh_hz,
                            os_target_id: monitor.target,
                            os_adapter_luid: OURS,
                            render_luid: if lit { GPU } else { 0 },
                            frames: 7,
                            name: monitor.name,
                        };
                    }
                }
                list.encode(output).map_err(|_| ERROR_GEN_FAILURE)
            }
            IOCTL_PLUG => {
                let plug = Plug::decode(input).map_err(|_| ERROR_INVALID_PARAMETER)?;
                world.check(!plug.restore, "a display that comes back");
                let slot = match plug.slot {
                    Some(slot) if world.slots[usize::from(slot)].is_some() => {
                        return Err(ERROR_BUSY);
                    }
                    Some(slot) => usize::from(slot),
                    None => world
                        .slots
                        .iter()
                        .position(Option::is_none)
                        .ok_or(ERROR_NO_SYSTEM_RESOURCES)?,
                };
                world.targets += 1;
                world.slots[slot] = Some(Monitor {
                    target: world.targets,
                    mode: plug.mode,
                    modes: vec![plug.mode, mode(1920, 1080, 60)],
                    kept: plug.lifetime == Lifetime::Kept,
                    ours: plug.lifetime == Lifetime::Bound,
                    name: plug.name,
                    hdr: Some(false),
                });
                world.done.push(format!("plug {slot}"));
                world.arrive(slot);
                plugged(world, slot, output)
            }
            IOCTL_REPLUG => {
                let replug = Replug::decode(input).map_err(|_| ERROR_INVALID_PARAMETER)?;
                let slot = usize::from(replug.slot);
                let target = world.slots[slot].as_ref().unwrap().target;
                world.lit.retain(|lit| lit.target != target);
                world.targets += 1;
                let targets = world.targets;
                let named = world.slots[slot].as_ref().unwrap().name == replug.name;
                world.check(named, "its name lost");
                let monitor = world.slots[slot].as_mut().unwrap();
                monitor.target = targets;
                monitor.mode = replug.mode;
                monitor.modes.insert(0, replug.mode);
                world.done.push(format!("replug {slot}"));
                world.arrive(slot);
                plugged(world, slot, output)
            }
            IOCTL_UNPLUG => {
                let unplug = Unplug::decode(input).map_err(|_| ERROR_INVALID_PARAMETER)?;
                let slot = usize::from(unplug.slot);
                let monitor = world.slots[slot].as_ref().ok_or(ERROR_INVALID_PARAMETER)?;
                if !monitor.kept && !monitor.ours {
                    return Err(ERROR_ACCESS_DENIED);
                }
                world.leaving.push((3, monitor.target));
                world.slots[slot] = None;
                world.done.push(format!("unplug {slot}"));
                Ok(0)
            }
            _ => Err(ERROR_INVALID_FUNCTION),
        }
    })
}

/// The desktop's configuration, its paths and their modes.
fn config(
    world: &World,
    active: bool,
) -> (Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>) {
    let (mut paths, mut modes) = (Vec::new(), Vec::new());
    let path = |adapter: u64, source: u32, target: u32| {
        // SAFETY: plain data, for which zero is a value.
        let mut path: DISPLAYCONFIG_PATH_INFO = unsafe { core::mem::zeroed() };
        path.sourceInfo.adapterId = luid(adapter);
        path.sourceInfo.id = source;
        path.sourceInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.adapterId = luid(adapter);
        path.targetInfo.id = target;
        path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.targetAvailable = 1;
        path
    };
    for lit in &world.lit {
        let mut now = path(lit.adapter, lit.source, lit.target);
        now.flags = DISPLAYCONFIG_PATH_ACTIVE;
        now.sourceInfo.Anonymous.modeInfoIdx = modes.len() as u32;
        now.targetInfo.rotation = lit.turned;
        // As Windows tells a rate: not a whole one.
        now.targetInfo.refreshRate = DISPLAYCONFIG_RATIONAL {
            Numerator: lit.mode.refresh_hz * 1000 - 3,
            Denominator: 1000,
        };
        paths.push(now);
        // SAFETY: plain data, for which zero is a value.
        let mut source: DISPLAYCONFIG_MODE_INFO = unsafe { core::mem::zeroed() };
        source.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
        source.id = lit.source;
        source.adapterId = luid(lit.adapter);
        source.Anonymous.sourceMode.width = lit.mode.width;
        source.Anonymous.sourceMode.height = lit.mode.height;
        source.Anonymous.sourceMode.position.x = lit.x;
        modes.push(source);
    }
    if !active {
        for monitor in world.slots.iter().flatten() {
            for source in 0..4 {
                paths.push(path(OURS, source, monitor.target));
            }
        }
    }
    (paths, modes)
}

#[unsafe(no_mangle)]
unsafe extern "system" fn test_sizes_of(flags: u32, paths: *mut u32, modes: *mut u32) -> i32 {
    let (all, held) = world(|world| config(world, flags == QDC_ONLY_ACTIVE_PATHS));
    // SAFETY: the header's own room.
    unsafe {
        *paths = all.len() as u32;
        *modes = held.len() as u32;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "system" fn test_query(
    flags: u32,
    path_count: *mut u32,
    paths: *mut DISPLAYCONFIG_PATH_INFO,
    mode_count: *mut u32,
    modes: *mut DISPLAYCONFIG_MODE_INFO,
    _topology: *mut c_void,
) -> i32 {
    let active = flags == QDC_ONLY_ACTIVE_PATHS;
    let (all, held) = world(|world| {
        let now = config(world, active);
        if active {
            world.look();
        }
        now
    });
    // SAFETY: the header's own arrays, of the lengths it was told.
    unsafe {
        assert!(all.len() <= *path_count as usize && held.len() <= *mode_count as usize);
        *path_count = all.len() as u32;
        *mode_count = held.len() as u32;
        core::ptr::copy_nonoverlapping(all.as_ptr(), paths, all.len());
        core::ptr::copy_nonoverlapping(held.as_ptr(), modes, held.len());
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "system" fn test_apply(
    path_count: u32,
    paths: *const DISPLAYCONFIG_PATH_INFO,
    mode_count: u32,
    modes: *const DISPLAYCONFIG_MODE_INFO,
    flags: u32,
) -> i32 {
    // SAFETY: the header's own arrays.
    let (paths, modes) = unsafe {
        (
            core::slice::from_raw_parts(paths, path_count as usize),
            core::slice::from_raw_parts(modes, mode_count as usize),
        )
    };
    let unsaved = SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
    world(|world| {
        world.check(flags == unsaved, "a layout saved");
        if world.refuses {
            world.done.push("refused".into());
            return ERROR_GEN_FAILURE.cast_signed();
        }
        let before = std::mem::take(&mut world.lit);
        let mut new = Vec::new();
        for path in paths {
            let (adapter, target) = (value(path.targetInfo.adapterId), path.targetInfo.id);
            // SAFETY: the plain index.
            let mode = unsafe { path.sourceInfo.Anonymous.modeInfoIdx };
            if mode == DISPLAYCONFIG_PATH_MODE_IDX_INVALID {
                new.push((target, path.sourceInfo.id));
                continue;
            }
            let same = before
                .iter()
                .find(|lit| (lit.adapter, lit.target) == (adapter, target));
            world.lit.extend(same);
            let its = modes[mode as usize].id == path.sourceInfo.id;
            world.check(same.is_some() && its, "a display there never was");
            let copy = same.is_some_and(|lit| lit.copy_of.is_some());
            world.check(!copy, "still a copy as well");
        }
        for (target, source) in new {
            let of =
                |slot: &Option<Monitor>| slot.as_ref().is_some_and(|slot| slot.target == target);
            let Some(slot) = world.slots.iter().position(of) else {
                world.check(false, "no monitor of the driver's");
                continue;
            };
            let mode = world.slots[slot].as_ref().unwrap().mode;
            world.done.push(format!("light {slot}"));
            world.light(slot, mode, Some(source));
        }
        0
    })
}

fn write<const N: usize>(into: &mut [u16; N], text: &str) {
    for (place, unit) in into.iter_mut().zip(text.encode_utf16().chain([0])) {
        *place = unit;
    }
}

/// `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2` and its older one, their first
/// word after the head being the flags.
#[repr(C)]
struct Colours {
    head: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
}

#[unsafe(no_mangle)]
unsafe extern "system" fn test_about(asked: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER) -> i32 {
    // SAFETY: the header's own request, of the kind it says.
    unsafe {
        let head = *asked;
        let (adapter, id) = (value(head.adapterId), head.id);
        world(|world| match head.r#type {
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME => {
                let name = &mut *asked.cast::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>();
                let lit = world
                    .lit
                    .iter()
                    .find(|lit| (lit.adapter, lit.source) == (adapter, id));
                let Some(lit) = lit else {
                    // It went since the query.
                    return ERROR_GEN_FAILURE.cast_signed();
                };
                write(&mut name.viewGdiDeviceName, &device_of(lit));
                0
            }
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME => {
                let name = &mut *asked.cast::<DISPLAYCONFIG_TARGET_DEVICE_NAME>();
                match world.monitor_of(adapter, id) {
                    Some(monitor) => {
                        write(&mut name.monitorDevicePath, &monitor);
                        0
                    }
                    None => ERROR_GEN_FAILURE.cast_signed(),
                }
            }
            15 | DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO => {
                let newer = head.r#type == 15;
                if newer && !world.newer {
                    return ERROR_INVALID_PARAMETER.cast_signed();
                }
                let hdr = world
                    .slots
                    .iter()
                    .flatten()
                    .find(|monitor| monitor.target == id)
                    .and_then(|monitor| monitor.hdr);
                (*asked.cast::<Colours>()).flags = match (newer, hdr) {
                    (_, None) => 0,
                    (true, Some(on)) => 0x10 | if on { 0x20 } else { 0 },
                    (false, Some(on)) => 0x1 | if on { 0x2 } else { 0 },
                };
                0
            }
            _ => ERROR_INVALID_PARAMETER.cast_signed(),
        })
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn test_set(change: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER) -> i32 {
    // SAFETY: the header's own request, a word after its head.
    let (head, on) = unsafe { (*change, (*change.cast::<Colours>()).flags) };
    world(|world| {
        let asked = match head.r#type {
            16 => true,
            DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE => false,
            _ => return ERROR_INVALID_PARAMETER.cast_signed(),
        };
        world.done.push(format!("hdr {on}"));
        world.check(asked == world.newer, "not the call this Windows has");
        let monitor = world
            .slots
            .iter_mut()
            .flatten()
            .find(|monitor| monitor.target == head.id);
        monitor.unwrap().hdr = Some(on == 1);
        0
    })
}

fn text(device: *const u16) -> String {
    let mut units = Vec::new();
    // SAFETY: a name ended by a zero.
    unsafe {
        while *device.add(units.len()) != 0 {
            units.push(*device.add(units.len()));
        }
    }
    String::from_utf16(&units).unwrap()
}

/// A mode's sides as GDI has them: traded on a display on its side.
fn sides(lit: &Lit, mode: Mode) -> (u32, u32) {
    match lit.turned {
        2 | 4 => (mode.height, mode.width),
        _ => (mode.width, mode.height),
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn test_modes(device: *const u16, at: u32, out: *mut DEVMODEW) -> i32 {
    world(|world| {
        let Some((display, modes)) = world.by_device(&text(device)) else {
            world.check(false, "the modes of a display that's dark");
            return 0;
        };
        let lit = world.lit[display];
        let mode = match at {
            u32::MAX => lit.mode,
            at => match modes.get(at as usize) {
                Some(mode) => *mode,
                None => return 0,
            },
        };
        // SAFETY: the header's own structure.
        unsafe {
            ((*out).dmPelsWidth, (*out).dmPelsHeight) = sides(&lit, mode);
            (*out).dmDisplayFrequency = mode.refresh_hz;
            (*out).Anonymous1.Anonymous2.dmDisplayOrientation = (lit.turned - 1).cast_unsigned();
        }
        1
    })
}

#[unsafe(no_mangle)]
unsafe extern "system" fn test_put(
    device: *const u16,
    asked: *const DEVMODEW,
    _window: *mut c_void,
    flags: u32,
    _more: *const c_void,
) -> i32 {
    // SAFETY: the header's own structure.
    let asked = unsafe {
        (
            (*asked).dmPelsWidth,
            (*asked).dmPelsHeight,
            (*asked).dmDisplayFrequency,
        )
    };
    world(|world| {
        world.check(flags == 0, "a mode saved");
        let Some((display, modes)) = world.by_device(&text(device)) else {
            world.check(false, "a mode for a display that's dark");
            return -1;
        };
        let lit = world.lit[display];
        let Some(mode) = modes.into_iter().find(|mode| {
            let (width, height) = sides(&lit, *mode);
            (width, height, mode.refresh_hz) == asked
        }) else {
            // DISP_CHANGE_BADMODE.
            return -2;
        };
        world.done.push(format!("put {mode:?}"));
        world.lit[display].mode = mode;
        if let Some(remembered) = world.puts_back.take() {
            world.lit[display].mode = remembered;
            if world.away {
                let target = world.lit.remove(display).target;
                let ours = |slot: &Option<Monitor>| {
                    slot.as_ref().is_some_and(|slot| slot.target == target)
                };
                let slot = world.slots.iter().position(ours).unwrap();
                world.coming.push((20, slot, remembered));
            }
        }
        0
    })
}

/// A driver in a world where monitors arrive so.
fn driver(arrives: Arrives) -> Driver {
    WORLD.set(World::new(arrives));
    Driver::new(Box::new(answers))
}

/// One in a world whose monitors are numbered from after `targets` on.
pub(super) fn numbering(targets: u32) -> Driver {
    let driver = driver(Arrives::Lit(None));
    world(|world| world.targets = targets);
    driver
}

/// Another program's, of the world this thread is in.
pub(super) fn another() -> Driver {
    Driver::new(Box::new(answers))
}

fn done() -> Vec<String> {
    world(|world| std::mem::take(&mut world.done))
}

const PHONE: Mode = Mode {
    width: 2340,
    height: 1080,
    refresh_hz: 120,
};

#[test]
fn a_display_is_added_as_planned() {
    let driver = driver(Arrives::Lit(None));
    let display = driver.add(PHONE, Some(c"Phone"), 0, 0).unwrap();
    assert_eq!((display.index, display.yours, display.shown), (0, 1, 1));
    assert_eq!(display.device(), "\\\\.\\DISPLAY10");
    assert_eq!((display.x, display.y), (2560, 0));
    assert_eq!(display.mode(), PHONE);
    assert_eq!((display.turned, display.hdr), (0, 0));
    assert_eq!((display.luids(), display.target), ([OURS, GPU], 256));
    assert_eq!(done(), ["plug 0"], "Windows did the rest");
    let monitor = world(|world| world.slots[0].clone().unwrap());
    assert_eq!(monitor.name.unwrap().as_str(), "Phone");
    assert!(!monitor.kept);
    // Another, at an index of its own, to stay.
    let kept = driver.add(PHONE, None, KEEP | AT_INDEX, 5).unwrap();
    assert_eq!((kept.index, kept.yours), (5, 0));
    assert_eq!(kept.device(), "\\\\.\\DISPLAY11");
    assert!(world(|world| world.slots[5].as_ref().unwrap().kept));
    let taken = driver.add(PHONE, None, AT_INDEX, 5);
    assert_eq!(taken.err(), Some(Said::Full), "the index is taken");
    let all = driver.list().unwrap();
    assert_eq!(all.iter().map(|one| one.index).collect::<Vec<_>>(), [0, 5]);
    assert_eq!(driver.find("\\\\.\\display11").unwrap().index, 5);
    assert_eq!(driver.find("\\\\.\\DISPLAY1").err(), Some(Said::NoDisplay));
}

#[test]
fn one_that_windows_leaves_dark_is_lit_beside_the_others() {
    let driver = driver(Arrives::Dark);
    let panel = world(|world| world.lit[0]);
    let display = driver.add(PHONE, None, 0, 0).unwrap();
    assert_eq!(display.mode(), PHONE);
    assert_eq!(done(), ["plug 0", "light 0"]);
    let second = driver.add(PHONE, None, 0, 0).unwrap();
    assert_eq!(done(), ["plug 1", "light 1"]);
    assert_ne!(display.device(), second.device());
    assert_eq!(world(|world| world.lit[0]), panel, "as it was");
    assert_eq!(world(|world| world.lit.len()), 3);
}

#[test]
fn a_copy_of_another_display_is_made_one_of_its_own() {
    let driver = driver(Arrives::Copied);
    let began = std::time::Instant::now();
    let display = driver.add(PHONE, None, 0, 0).unwrap();
    assert_eq!(display.mode(), PHONE);
    assert_eq!(done(), ["plug 0", "light 0"]);
    assert_eq!(world(|world| world.lit.len()), 2, "the panel, and it");
    // Windows won't make it one: no use waiting for that.
    assert!(began.elapsed() < std::time::Duration::from_millis(300));
    // Made a copy since, as with Windows' key and P, it's one no longer once
    // it's given a mode.
    world(|world| world.copy(0));
    assert_eq!(driver.set_mode(0, PHONE).unwrap().mode(), PHONE);
    assert_eq!(done(), ["light 0"]);
    assert_eq!(world(|world| world.lit.len()), 2);
}

#[test]
fn a_mode_windows_remembers_is_put_right() {
    let driver = driver(Arrives::Lit(Some(mode(1920, 1080, 60))));
    // Put back once more as the arrival completes.
    world(|world| world.puts_back = Some(mode(1920, 1080, 60)));
    let display = driver.add(PHONE, None, 0, 0).unwrap();
    assert_eq!(display.mode(), PHONE);
    let put = format!("put {PHONE:?}");
    assert_eq!(done(), ["plug 0", put.as_str(), put.as_str()]);
    // The same with the display off the desktop meanwhile, and another name's
    // after: what had its old one isn't it.
    world(|world| {
        world.puts_back = Some(mode(1920, 1080, 60));
        world.away = true;
    });
    let display = driver.set_mode(0, mode(3000, 2000, 60)).unwrap();
    assert_eq!(display.mode(), mode(3000, 2000, 60));
    assert_eq!(display.device(), "\\\\.\\DISPLAY11");
    assert!(done().iter().all(|done| !done.contains("wrong")));
}

#[test]
fn nothing_is_left_of_a_display_windows_refuses() {
    let driver = driver(Arrives::Dark);
    world(|world| world.refuses = true);
    let refused = driver.add(PHONE, None, 0, 0);
    assert_eq!(refused.err(), Some(Said::NotShown));
    assert_eq!(done(), ["plug 0", "refused", "unplug 0"]);
    assert!(driver.list().unwrap().is_empty());
}

#[test]
fn a_mode_it_lists_is_set_and_another_takes_a_replug() {
    let driver = driver(Arrives::Lit(None));
    driver.add(PHONE, Some(c"Phone"), 0, 0).unwrap();
    done();
    let listed = mode(1920, 1080, 60);
    assert_eq!(driver.set_mode(0, listed).unwrap().mode(), listed);
    assert_eq!(done(), [format!("put {listed:?}")]);
    let tablet = mode(2560, 1600, 90);
    let display = driver.set_mode(0, tablet).unwrap();
    assert_eq!((display.mode(), display.target), (tablet, 257));
    assert_eq!(done(), ["replug 0"]);
    // On its side, GDI has a mode's sides traded, and it's still the
    // monitor's own that the header speaks of.
    world(|world| world.lit_of(0).unwrap().turned = 2);
    let display = driver.set_mode(0, listed).unwrap();
    assert_eq!((display.mode(), display.turned), (listed, 1));
    assert_eq!(done(), [format!("put {listed:?}")]);
    assert_eq!(driver.set_mode(1, listed).err(), Some(Said::NoDisplay));
}

#[test]
fn hdr_is_turned_on_and_off_by_the_call_windows_has() {
    let driver = driver(Arrives::Lit(None));
    driver.add(PHONE, None, 0, 0).unwrap();
    done();
    for newer in [true, false] {
        world(|world| world.newer = newer);
        assert_eq!(driver.set_hdr(0, true), Said::Ok);
        assert_eq!(driver.list().unwrap()[0].hdr, 1);
        assert_eq!(driver.set_hdr(0, true), Said::Ok, "on already");
        assert_eq!(driver.set_hdr(0, false), Said::Ok);
        assert_eq!(driver.list().unwrap()[0].hdr, 0);
        assert_eq!(done(), ["hdr 1", "hdr 0"]);
    }
    world(|world| world.slots[0].as_mut().unwrap().hdr = None);
    assert_eq!(driver.list().unwrap()[0].hdr, -1);
    assert_eq!(driver.set_hdr(0, true), Said::BadArgument);
}

#[test]
fn a_display_is_removed_by_who_may() {
    let driver = driver(Arrives::Lit(None));
    driver.add(PHONE, None, 0, 0).unwrap();
    driver.add(PHONE, None, 0, 0).unwrap();
    world(|world| world.slots[1].as_mut().unwrap().ours = false);
    assert_eq!(driver.remove(0), Said::Ok);
    assert_eq!(world(|world| world.lit.len()), 2, "off the desktop by then");
    assert_eq!(driver.remove(0), Said::NoDisplay);
    assert_eq!(driver.remove(1), Said::NotYours);
    // Any that's kept.
    world(|world| world.slots[1].as_mut().unwrap().kept = true);
    assert_eq!(driver.remove(1), Said::Ok);
}

#[test]
fn a_plan_that_cannot_be_is_refused_before_anything_is_asked() {
    let driver = driver(Arrives::Lit(None));
    let long = c"fourteen chars";
    for (mode, name, flags, index) in [
        (mode(639, 480, 60), None, 0, 0),
        (mode(640, 479, 60), None, 0, 0),
        (mode(7681, 4320, 60), None, 0, 0),
        (mode(1920, 4321, 60), None, 0, 0),
        (mode(1920, 1080, 23), None, 0, 0),
        (mode(1920, 1080, 481), None, 0, 0),
        (PHONE, Some(c""), 0, 0),
        (PHONE, Some(c" Phone"), 0, 0),
        (PHONE, Some(c"Phone "), 0, 0),
        (PHONE, Some(c"T\xc3\xa9l"), 0, 0),
        (PHONE, Some(long), 0, 0),
        (PHONE, None, AT_INDEX, 16),
        (PHONE, None, AT_INDEX, -1),
        (PHONE, None, 4, 0),
    ] {
        let refused = driver.add(mode, name, flags, index);
        assert_eq!(refused.err(), Some(Said::BadArgument), "{mode:?} {name:?}");
        assert!(mode.is_valid() || name.is_none(), "as the driver has it");
    }
    let bad = driver.set_mode(0, mode(1920, 1080, 481));
    assert_eq!(bad.err(), Some(Said::BadArgument));
    assert!(done().is_empty());
    // At their edges they're a display's.
    assert!(
        driver
            .add(mode(640, 480, 24), Some(c"thirteen char"), 0, 0)
            .is_ok()
    );
    assert!(driver.add(mode(7680, 4320, 480), Some(c"X"), 0, 0).is_ok());
}

/// What `Display` holds, against the header's own.
#[test]
fn a_display_is_the_headers_structure() {
    assert_eq!(size_of::<Display>(), super::header::sizes()[0]);
    assert_eq!(size_of::<super::header::Plan>(), super::header::sizes()[1]);
}

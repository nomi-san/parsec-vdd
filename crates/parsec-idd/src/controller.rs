//! The driver's controller: the user-mode side of its control interface.
//!
//! A [`Controller`] is one handle on the driver. A monitor it plugs bound is
//! its own: only it unplugs or re-modes that one, and its close, or its
//! process's end, unplugs it. A kept monitor belongs to no handle and lives
//! until removed, plugged again when the driver starts if it is restored.
//!
//! **Every call waits for the system to finish what it asked, within
//! `BOUND`**: a plug until the monitor is active at its mode, a mode until
//! it is current, an unplug until the monitor has gone. Past the bound a
//! call answers [`Error::NotReady`].
//!
//! **The desktop isn't always the caller's to arrange**: not over Remote
//! Desktop, SSH or in a service, nor while the PC is locked. A monitor is
//! plugged all the same, and Windows shows it by itself; what can only be done
//! by arranging the desktop answers [`Error::NoDesktop`], and does nothing.
//!
//! **A kept monitor's arrangement is saved in the system's own store**, as any
//! monitor's is, so it comes back after a reboot at its mode and place --
//! unless only virtual displays would be active, an arrangement that holds a
//! later boot waiting for their driver. **A bound monitor's never is.**
//!
//! **A monitor's name goes with it.** A name given to one that comes back is
//! written beside its line in the file, and goes when the line does.

use std::time::{Duration, Instant};

use parsec_idd_proto::MAX_MONITORS;
use parsec_idd_proto::control::{Channel, Entry, Lifetime, Plug};
use parsec_idd_proto::edid::Name;
use parsec_idd_proto::modes::Mode;
use parsec_idd_proto::settings::Settings;
use vdd_core::topology::{self, Layout};

use crate::device::Device;
use crate::display;
use crate::file;

/// How long a call waits for the system.
const BOUND: Duration = Duration::from_secs(3);

/// How long a plug leaves the system to make the monitor active by itself --
/// at once for a set of monitors it has not seen or one it saved -- before
/// the controller does.
const THE_SYSTEMS_OWN: Duration = Duration::from_millis(400);

/// How often a wait looks again.
const POLL: Duration = Duration::from_millis(20);

/// How long a mode just put is given to show before the system is taken to
/// have put another back, and it is put again.
const RESETTLE: Duration = Duration::from_millis(300);

/// Why a call did not do what it asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The driver is not installed, or its device is not started.
    Absent,
    /// The driver speaks another protocol: it and this controller ship
    /// together.
    Version(u32),
    /// The device refused this account.
    Denied,
    /// The driver's adapter is still starting.
    Starting,
    /// Every slot is taken.
    Full,
    /// The slot asked for is taken.
    SlotTaken,
    /// The monitor is bound to another handle.
    NotOwner,
    /// No monitor at that slot.
    NoMonitor,
    /// A mode no monitor of this display may be.
    Mode,
    /// Arguments that contradict each other.
    Argument,
    /// The monitor is being plugged again; ask again shortly.
    Busy,
    /// The system's display configuration refused, with its code.
    Display(i32),
    /// This program may arrange no display now ([`topology::may_arrange`]).
    NoDesktop,
    /// The monitor at this slot is plugged but the system did not finish
    /// within the bound.
    NotReady(u8),
    /// The settings file could not be read or written.
    File,
    /// The settings file's folder is a link to another place, which nothing is
    /// written through.
    Linked,
    /// The EDID the driver shows has no descriptor to carry a name in.
    NoNameField,
    /// The driver is older than direct frames.
    NoFrames,
    /// Any other answer from the system, its error code.
    Io(u32),
}

/// A monitor of the driver, as the driver and the system see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    pub slot: u8,
    /// Plugged through this handle, bound to it.
    pub owned: bool,
    pub kept: bool,
    /// Kept, and plugged again when the driver starts: the file lists it.
    pub restore: bool,
    /// Shown on the desktop.
    pub active: bool,
    /// The mode now when shown, else the one the driver holds for it: the
    /// monitor's own, turned or not.
    pub mode: Mode,
    /// Turned on the desktop, by its display settings or a program.
    pub turned: bool,
    /// Its top left on the desktop, when shown.
    pub x: i32,
    pub y: i32,
    /// The system's name for the display when shown, `\\.\DISPLAYn`.
    pub name: String,
    /// The name it was given, which its EDID shows; none for the EDID's own.
    pub given_name: Option<Name>,
    /// The name it shows every program: the given one, else its EDID's own;
    /// none where the EDID carries none.
    pub monitor_name: Option<Name>,
    pub os_target_id: u32,
    pub os_adapter_luid: u64,
    /// Any program could open the buffers Windows draws it in now.
    pub exposed: bool,
    /// The GPU the system renders it on, from its last swapchain.
    pub render_luid: u64,
    /// Pictures the system handed over.
    pub frames: u64,
}

/// Whether the monitor at `slot` comes back when the driver starts. **The
/// file says**, as read: the driver's flag says only how the monitor was
/// plugged, which the restore setting may have changed since. The flag where
/// the file can't be read.
fn comes_back(file: Option<&Settings>, slot: u8, flags: u32) -> bool {
    match file {
        Some(settings) => settings
            .restore
            .get(usize::from(slot))
            .is_some_and(Option::is_some),
        None => flags & Entry::RESTORE != 0,
    }
}

/// Have no monitor come back when the driver starts: every line goes, a
/// plugged monitor's or one the driver could not bring back, and the names
/// with them. The file alone, so it holds with the driver stopped too. How
/// many lines went.
pub(crate) fn restore_none() -> Result<usize, Error> {
    let mut lines = 0;
    file::change(Instant::now() + BOUND, |settings| {
        lines = settings
            .restore
            .iter()
            .filter(|line| line.is_some())
            .count();
        settings.restore = [None; MAX_MONITORS];
        settings.names = [None; MAX_MONITORS];
    })?;
    Ok(lines)
}

/// Write the slot's lines: the mode it comes back at and its name, or none.
fn come_back(settings: &mut Settings, slot: u8, mode: Option<Mode>, name: Option<Name>) {
    let slot = usize::from(slot);
    if let (Some(line), Some(named)) =
        (settings.restore.get_mut(slot), settings.names.get_mut(slot))
    {
        *line = mode;
        *named = mode.and(name);
    }
}

/// Why the desktop wasn't arranged, the system having answered `code`: that
/// this program may arrange none now, or its word on this arrangement.
fn refused(code: i32) -> Error {
    if topology::may_arrange() {
        Error::Display(code)
    } else {
        Error::NoDesktop
    }
}

/// Wait until `ready` answers, or the deadline.
fn wait<T>(deadline: Instant, mut ready: impl FnMut() -> Option<T>) -> Option<T> {
    loop {
        if let Some(value) = ready() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(POLL);
    }
}

/// One handle on the driver.
#[derive(Debug)]
pub struct Controller {
    device: Device,
}

impl Controller {
    /// Open the driver.
    pub fn open() -> Result<Self, Error> {
        Ok(Self {
            device: Device::open()?,
        })
    }

    /// Plug a monitor at `mode`: bound to this handle, or kept and, with
    /// `restore`, plugged again whenever the driver starts. `slot` asks for
    /// a slot, whose identity the system remembers the monitor's place by;
    /// `name` is the one it shows, the EDID's own when none. Where this
    /// program may not arrange the desktop, the system shows the monitor at
    /// the mode it remembers for it, else at this one.
    pub fn plug(
        &mut self,
        mode: Mode,
        lifetime: Lifetime,
        restore: bool,
        slot: Option<u8>,
        name: Option<Name>,
    ) -> Result<Monitor, Error> {
        if !mode.is_valid() {
            return Err(Error::Mode);
        }
        if restore && lifetime == Lifetime::Bound {
            return Err(Error::Argument);
        }
        if slot.is_some_and(|slot| usize::from(slot) >= MAX_MONITORS) {
            return Err(Error::Argument);
        }
        let deadline = Instant::now() + BOUND;
        let before = topology::layout();
        let plugged = self.device.plug(Plug {
            mode,
            lifetime,
            restore,
            slot,
            name,
        })?;
        let slot = u8::try_from(plugged.slot).map_err(|_| Error::Version(0))?;
        if restore {
            let kept = file::change(deadline, |settings| {
                come_back(settings, slot, Some(mode), name);
            });
            if let Err(error) = kept {
                // Not plugged at all rather than plugged without coming back.
                let _ = self.device.unplug(slot);
                return Err(error);
            }
        }
        let kept = lifetime == Lifetime::Kept;
        let shown = self.show(
            slot,
            plugged.os_adapter_luid,
            plugged.os_target_id,
            Some(mode),
            kept,
            before.as_ref(),
            deadline,
        );
        match shown {
            Ok(()) | Err(Error::NoDesktop) => {}
            Err(refused @ Error::Display(_)) => {
                // **Not plugged at all rather than plugged and not shown**, as
                // for the file above: the system refused the monitor, so
                // nothing of the request stays behind -- neither the monitor
                // nor its line.
                if restore {
                    let _ = file::change(Instant::now() + BOUND, |settings| {
                        come_back(settings, slot, None, None);
                    });
                }
                let _ = self.device.unplug(slot);
                return Err(refused);
            }
            Err(error) => return Err(error),
        }
        self.monitor(slot)
    }

    /// Wait for the system to show the monitor at `slot`, making it active
    /// when the system does not, then put it at `mode` -- which a saved
    /// arrangement may have overruled. `before` is the layout it was plugged
    /// to, when it was just now.
    #[allow(
        clippy::too_many_arguments,
        reason = "one monitor, what it's to be put at, and what beside"
    )]
    fn show(
        &self,
        slot: u8,
        adapter: u64,
        target: u32,
        mode: Option<Mode>,
        kept: bool,
        before: Option<&Layout>,
        deadline: Instant,
    ) -> Result<(), Error> {
        let own = (Instant::now() + THE_SYSTEMS_OWN).min(deadline);
        // A copy of another monitor isn't shown: no use waiting on.
        let mut shown = wait(own, || match display::shown(adapter, target) {
            None if topology::is_copy(adapter, target) => Some(None),
            shown => shown.map(Some),
        })
        .flatten();
        if shown.is_none() {
            let save = kept && topology::others_active(adapter);
            topology::activate(adapter, target, before, save)
                .map_err(|code| refused(i32::try_from(code).unwrap_or(i32::MAX)))?;
            shown = wait(deadline, || display::shown(adapter, target));
        }
        let shown = shown.ok_or(Error::NotReady(slot))?;
        let Some(mode) = mode else {
            return Ok(());
        };
        let at = |shown: &display::Shown| shown.mode == mode;
        if at(&shown) {
            return Ok(());
        }
        let save = kept && topology::others_active(adapter);
        self.put_mode(&shown.name, mode, save, deadline)?;
        // **Put again while the system takes it back.** A monitor plugged
        // again is restored to its set's saved arrangement as its arrival
        // completes, which can come after the mode was put -- a second and
        // more later while a program presents on it, measured -- and an
        // unsaved mode does not survive that. So the mode is put again
        // whenever the system has the monitor at another, until the bound.
        loop {
            let settle = (Instant::now() + RESETTLE).min(deadline);
            if wait(settle, || display::shown(adapter, target).filter(at)).is_some() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Error::NotReady(slot));
            }
            if let Some(now) = display::shown(adapter, target) {
                self.put_mode(&now.name, mode, save, deadline)?;
            }
        }
    }

    /// Set a mode, again within the bound while the system refuses it: after
    /// a replug the system can take a while to list the new mode.
    fn put_mode(&self, name: &str, mode: Mode, save: bool, deadline: Instant) -> Result<(), Error> {
        loop {
            let Err(code) = display::set_mode(name, mode, save) else {
                return Ok(());
            };
            let why = refused(code);
            // Waiting helps only where the desktop is this program's to arrange.
            let again = Instant::now() + Duration::from_millis(100);
            if why == Error::NoDesktop || again >= deadline {
                return Err(why);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Unplug a monitor this handle plugged, or a kept one.
    pub fn unplug(&mut self, slot: u8) -> Result<(), Error> {
        let deadline = Instant::now() + BOUND;
        let entry = self.entry(slot)?;
        // **The file first**: a monitor the driver then refuses to unplug
        // stays plugged and no longer comes back, where the other order
        // would bring a removed one back at the driver's next start.
        if comes_back(file::read().ok().as_ref(), slot, entry.flags) {
            file::change(deadline, |settings| come_back(settings, slot, None, None))?;
        }
        self.device.unplug(slot)?;
        wait(deadline, || {
            display::shown(entry.os_adapter_luid, entry.os_target_id)
                .is_none()
                .then_some(())
        })
        .ok_or(Error::NotReady(slot))
    }

    /// Have the system show the monitor at `slot`, which is off, beside what
    /// is on now: at the mode and the place it chooses.
    pub fn turn_on(&mut self, slot: u8) -> Result<Monitor, Error> {
        let deadline = Instant::now() + BOUND;
        let entry = self.entry(slot)?;
        let kept = entry.flags & Entry::KEPT != 0;
        let (adapter, target) = (entry.os_adapter_luid, entry.os_target_id);
        self.show(slot, adapter, target, None, kept, None, deadline)?;
        self.monitor(slot)
    }

    /// Put a monitor this handle plugged, or a kept one, at `mode`: through
    /// the system's display configuration when the monitor lists it, by a
    /// replug with the mode added first when it does not.
    pub fn set_mode(&mut self, slot: u8, mode: Mode) -> Result<Monitor, Error> {
        if !mode.is_valid() {
            return Err(Error::Mode);
        }
        let deadline = Instant::now() + BOUND;
        let entry = self.entry(slot)?;
        let kept = entry.flags & Entry::KEPT != 0;
        if !kept && entry.flags & Entry::OWNED == 0 {
            return Err(Error::NotOwner);
        }
        let (adapter, target) = (entry.os_adapter_luid, entry.os_target_id);
        // Shown first, so the system can be asked what it offers.
        self.show(slot, adapter, target, None, kept, None, deadline)?;
        let name = display::shown(adapter, target)
            .ok_or(Error::NotReady(slot))?
            .name;
        if display::offers(&name, mode) {
            self.show(slot, adapter, target, Some(mode), kept, None, deadline)?;
        } else if !topology::may_arrange() {
            // Not plugged again for a mode it couldn't be put at after.
            return Err(Error::NoDesktop);
        } else {
            let before = topology::layout();
            let plugged = self.device.replug(slot, mode, entry.name)?;
            self.show(
                slot,
                plugged.os_adapter_luid,
                plugged.os_target_id,
                Some(mode),
                kept,
                before.as_ref(),
                deadline,
            )?;
        }
        if comes_back(file::read().ok().as_ref(), slot, entry.flags) {
            file::change(deadline, |settings| {
                come_back(settings, slot, Some(mode), entry.name);
            })?;
        }
        self.monitor(slot)
    }

    /// Give a monitor this handle plugged, or a kept one, another name --
    /// none for its EDID's own -- which every program then shows. **The
    /// system takes it for another monitor**, so it is plugged again at its
    /// slot and mode, and its arrangement put back: its place, its turn,
    /// whether it is primary. What the system keeps for a monitor alone, its
    /// scale among it, starts afresh. One that comes back when the driver
    /// starts comes back with the name.
    pub fn rename(&mut self, slot: u8, name: Option<Name>) -> Result<Monitor, Error> {
        let deadline = Instant::now() + BOUND;
        let entry = self.entry(slot)?;
        let kept = entry.flags & Entry::KEPT != 0;
        if !kept && entry.flags & Entry::OWNED == 0 {
            return Err(Error::NotOwner);
        }
        if entry.name == name {
            return self.monitor(slot);
        }
        // Its arrangement couldn't be put back.
        if !topology::may_arrange() {
            return Err(Error::NoDesktop);
        }
        let (adapter, target) = (entry.os_adapter_luid, entry.os_target_id);
        // What the driver holds: the mode the system committed it to, in the
        // monitor's own sides.
        let mode = Mode::new(entry.width, entry.height, entry.refresh_hz);
        let before = topology::layout();
        let plugged = self.device.replug(slot, mode, name)?;
        if comes_back(file::read().ok().as_ref(), slot, entry.flags) {
            file::change(deadline, |settings| {
                come_back(settings, slot, Some(mode), name);
            })?;
        }
        self.show(
            slot,
            plugged.os_adapter_luid,
            plugged.os_target_id,
            Some(mode),
            kept,
            before.as_ref(),
            deadline,
        )?;
        // The same driver's adapter, or the layout names none of it.
        if let Some(before) = &before
            && plugged.os_adapter_luid == adapter
        {
            self.put_back(
                slot,
                before,
                adapter,
                (target, plugged.os_target_id),
                kept,
                deadline,
            )?;
        }
        self.monitor(slot)
    }

    /// Put the arrangement `before` back, the monitor at target `moved.0`
    /// now at `moved.1`: again whenever the system has it elsewhere, until
    /// the bound. Nothing where it wasn't shown before.
    fn put_back(
        &self,
        slot: u8,
        before: &Layout,
        adapter: u64,
        moved: (u32, u32),
        kept: bool,
        deadline: Instant,
    ) -> Result<(), Error> {
        let (from, to) = moved;
        let Some(place) = display::place_in(before, adapter, from) else {
            return Ok(());
        };
        let save = kept && topology::others_active(adapter);
        loop {
            display::arrange(before, adapter, from, to, save)
                .map_err(|code| refused(i32::try_from(code).unwrap_or(i32::MAX)))?;
            let settle = (Instant::now() + RESETTLE).min(deadline);
            if wait(settle, || {
                display::place(adapter, to).filter(|now| *now == place)
            })
            .is_some()
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Error::NotReady(slot));
            }
        }
    }

    /// Have a kept monitor come back when the driver starts, at the mode it
    /// has now, or no longer. Its line in the file is all there is to it: the
    /// driver reads the file when it starts.
    pub fn set_restore(&mut self, slot: u8, restore: bool) -> Result<Monitor, Error> {
        let entry = self.entry(slot)?;
        if restore && entry.flags & Entry::KEPT == 0 {
            return Err(Error::Argument);
        }
        // What the driver holds: the mode the system committed it to, in the
        // monitor's own sides, which the driver plugs it at, and its name.
        let mode = Mode::new(entry.width, entry.height, entry.refresh_hz);
        file::change(Instant::now() + BOUND, |settings| {
            come_back(settings, slot, restore.then_some(mode), entry.name);
        })?;
        self.monitor(slot)
    }

    /// Have Windows draw the monitor at `slot` in buffers no program has
    /// opened: it makes others for another mode, so the monitor is put at one
    /// and back, whoever plugged it, its size the same where it can be. Where
    /// it isn't shown, or stays exposed for any other cause, it's told.
    pub fn renew(&mut self, slot: u8) -> Result<(), Error> {
        let deadline = Instant::now() + BOUND;
        let monitor = self.monitor(slot)?;
        let mode = monitor.mode;
        let other = display::another(&monitor.name, mode).ok_or(Error::NotReady(slot))?;
        let (adapter, target) = (monitor.os_adapter_luid, monitor.os_target_id);
        for mode in [other, mode] {
            self.show(slot, adapter, target, Some(mode), false, None, deadline)?;
        }
        if self.monitor(slot)?.exposed {
            return Err(Error::NotReady(slot));
        }
        Ok(())
    }

    /// Where the pictures of the monitor at `slot` are published.
    pub fn frames(&self, slot: u8) -> Result<Channel, Error> {
        let entry = self.entry(slot)?;
        self.device
            .frames(entry.os_adapter_luid, entry.os_target_id)
    }

    fn entry(&self, slot: u8) -> Result<Entry, Error> {
        let list = self.device.list()?;
        list.entries
            .get(usize::from(slot))
            .copied()
            .filter(|entry| entry.flags & Entry::IN_USE != 0)
            .ok_or(Error::NoMonitor)
    }

    /// The monitor of `entry`; `file`, the file as read, says whether it
    /// comes back.
    fn describe(entry: &Entry, file: Option<&Settings>) -> Option<Monitor> {
        if entry.flags & Entry::IN_USE == 0 {
            return None;
        }
        let shown = display::shown(entry.os_adapter_luid, entry.os_target_id);
        let held = Mode::new(entry.width, entry.height, entry.refresh_hz);
        let slot = u8::try_from(entry.slot).ok()?;
        Some(Monitor {
            slot,
            owned: entry.flags & Entry::OWNED != 0,
            kept: entry.flags & Entry::KEPT != 0,
            restore: comes_back(file, slot, entry.flags),
            active: shown.is_some(),
            mode: shown.as_ref().map_or(held, |shown| shown.mode),
            turned: shown.as_ref().is_some_and(|shown| shown.turned),
            x: shown.as_ref().map_or(0, |shown| shown.x),
            y: shown.as_ref().map_or(0, |shown| shown.y),
            name: shown.map(|shown| shown.name).unwrap_or_default(),
            given_name: entry.name,
            monitor_name: entry
                .name
                .or_else(|| file.and_then(|file| file.edid).unwrap_or_default().name()),
            os_target_id: entry.os_target_id,
            os_adapter_luid: entry.os_adapter_luid,
            exposed: entry.flags & Entry::EXPOSED != 0,
            render_luid: entry.render_luid,
            frames: entry.frames,
        })
    }

    /// The monitor at `slot`.
    pub fn monitor(&self, slot: u8) -> Result<Monitor, Error> {
        Self::describe(&self.entry(slot)?, file::read().ok().as_ref()).ok_or(Error::NoMonitor)
    }

    /// Every monitor the driver has, whoever plugged it.
    pub fn list(&self) -> Result<Vec<Monitor>, Error> {
        let file = file::read().ok();
        Ok(self
            .device
            .list()?
            .entries
            .iter()
            .filter_map(|entry| Self::describe(entry, file.as_ref()))
            .collect())
    }

    /// Change the file's settings -- the GPU, the pointer, the custom modes,
    /// the EDID -- and have the driver read them: the GPU at once, the rest
    /// for the monitors plugged after.
    pub fn change_settings(
        &mut self,
        change: impl FnOnce(&mut Settings),
    ) -> Result<Settings, Error> {
        let settings = file::change(Instant::now() + BOUND, change)?;
        self.device.reload()?;
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_says_what_comes_back() {
        let mut file = Settings::default();
        file.restore[3] = Some(Mode::new(1920, 1080, 60));
        // Listed or not, whatever the monitor was plugged with.
        assert!(comes_back(Some(&file), 3, 0));
        assert!(!comes_back(Some(&file), 2, Entry::RESTORE));
        // Past the slots there is nothing to bring back.
        assert!(!comes_back(Some(&file), 200, Entry::RESTORE));
        // No file to read: the driver's flag.
        assert!(comes_back(None, 2, Entry::KEPT | Entry::RESTORE));
        assert!(!comes_back(None, 2, Entry::KEPT));
    }

    /// **A name goes with its monitor's line**: written with it, gone with
    /// it, and never alone.
    #[test]
    fn a_name_comes_back_with_its_monitor_alone() {
        let mut file = Settings::default();
        let mode = Mode::new(1920, 1080, 60);
        let name = Name::new("Desk");
        come_back(&mut file, 3, Some(mode), name);
        assert_eq!((file.restore[3], file.names[3]), (Some(mode), name));
        come_back(&mut file, 3, None, name);
        assert_eq!((file.restore[3], file.names[3]), (None, None));
        come_back(&mut file, 4, Some(mode), None);
        assert_eq!((file.restore[4], file.names[4]), (Some(mode), None));
        // Past the slots, nothing.
        come_back(&mut file, 200, Some(mode), name);
        assert_eq!(file.restore.iter().filter(|line| line.is_some()).count(), 1);
    }
}

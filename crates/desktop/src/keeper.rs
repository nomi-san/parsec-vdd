//! The displays that are kept: added, changed and removed as asked, added
//! again when the desktop restarts, and the fallback display.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant, SystemTime};

use log::{info, warn};
use vdd_core::{Error, Mode, Orientation, VirtualDisplay};
use vdd_hyprland::Scale;
use vdd_session::Fault;

use crate::compositor::{Compositor, Event, New};
use crate::record::Entry;
use crate::{LONGEST_NAME, MOST, modes, shown_name, valid_name};

/// How long the service waits for one thing and another.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// How often to look at what no event tells.
    pub look: Duration,
    /// How long there must be no display at all before the fallback one comes:
    /// a monitor that sleeps or changes its input is gone for a moment too.
    pub alone: Duration,
    /// How long a display stays at least on a KWin that may be 6.5.0 or older.
    /// There, one that goes before the desktop's own programs have looked at
    /// it costs them their connection: KWin tells them its modes all the same,
    /// and they don't expect any by then. The panel is one of them, and
    /// systemd starts it again three times a minute at most.
    pub seen: Duration,
    /// How long GNOME has the same number of monitors at least, before another
    /// comes or goes because of us. Whatever has a window on each, as Ubuntu's
    /// desktop icons do, opens new ones at every change; and where the next
    /// change has them closed as they show up, GNOME Shell crashes (its issue
    /// 5144), and the person's session is over.
    pub calm: Duration,
    /// How long to stay with nothing to keep.
    pub idle: Duration,
    /// How long the desktop may take to be there and let us in, or to be
    /// back.
    pub start: Duration,
}

impl Pace {
    pub const USUAL: Self = Self {
        look: Duration::from_secs(5),
        alone: Duration::from_secs(5),
        seen: Duration::from_secs(1),
        calm: Duration::from_secs(1),
        idle: Duration::from_secs(10),
        start: Duration::from_secs(10),
    };
}

/// The scales a display may have.
const SCALES: RangeInclusive<f64> = 0.5..=4.0;

/// No fallback display this soon after the machine wakes: monitors take a
/// moment to show up.
const WAKING: Duration = Duration::from_secs(10);
/// A longer gap than this between looks means the machine slept.
const SLEPT: Duration = Duration::from_secs(30);

/// A display of ours.
#[derive(Debug, Clone)]
struct Held {
    /// The name a person gave it; none shows its own.
    name: Option<String>,
    /// As it was last seen.
    mode: Mode,
    /// Added because there was no other, and gone once there is.
    fallback: bool,
}

impl Held {
    fn entry(&self, number: u32) -> Entry {
        Entry {
            number,
            mode: self.mode,
            name: self.name.clone(),
        }
    }
}

impl From<Entry> for Held {
    fn from(entry: Entry) -> Self {
        Self {
            name: entry.name,
            mode: entry.mode,
            fallback: false,
        }
    }
}

/// What people are to see a display as.
fn shown_as(entry: &Entry) -> String {
    let name = entry.name.clone();
    name.unwrap_or_else(|| shown_name(entry.number))
}

#[derive(Debug)]
pub struct Keeper {
    desktop: Box<dyn Compositor>,
    /// By number.
    held: BTreeMap<u32, Held>,
    /// The ones that are to be there and couldn't be added yet, by number.
    owed: BTreeMap<u32, Entry>,
    /// When to try those again.
    again: Option<Instant>,
    lost: bool,
    alone_since: Option<Instant>,
    /// When the fallback display is due, while it's waited for.
    due: Option<Instant>,
    woke: Option<Instant>,
    looked: SystemTime,
    /// The failures told, so that a lasting one is told once.
    told: BTreeSet<String>,
    pace: Pace,
}

impl Keeper {
    pub fn new(desktop: Box<dyn Compositor>, pace: Pace) -> Self {
        Self {
            desktop,
            held: BTreeMap::new(),
            owed: BTreeMap::new(),
            again: None,
            lost: false,
            alone_since: None,
            due: None,
            woke: None,
            looked: SystemTime::now(),
            told: BTreeSet::new(),
            pace,
        }
    }

    /// The displays to bring back another time: all but the fallback one, and
    /// with those that couldn't be added yet.
    pub fn entries(&self) -> Vec<Entry> {
        let mut entries = self.owed.clone();
        for (number, held) in &self.held {
            if !held.fallback {
                entries.insert(*number, held.entry(*number));
            }
        }
        entries.into_values().collect()
    }

    /// The displays there are, for a desktop that can't tell others which are
    /// ours.
    pub fn displays(&mut self) -> Result<Vec<VirtualDisplay>, Error> {
        self.refresh()?;
        let displays = self.desktop.displays();
        let displays = displays.map_err(|fault| self.failed(fault))?;
        Ok(displays.unwrap_or_default())
    }

    /// Whether there is nothing to keep.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty() && self.owed.is_empty()
    }

    /// Whether the desktop lets us add displays. It may say so only to a
    /// program that connects.
    pub fn may_add(&self) -> bool {
        self.desktop.may_add()
    }

    /// Whether the desktop is gone, and [`Self::reconnected`] is due.
    pub fn is_lost(&self) -> bool {
        self.lost
    }

    /// Add a display, showing `name` where one is given: its number.
    pub fn add(&mut self, name: Option<&str>) -> Result<u32, Error> {
        let name = name.map(checked).transpose()?;
        self.refresh()?;
        self.add_one(name, false)
    }

    /// Add the display with the lowest free number, turned on.
    fn add_one(&mut self, name: Option<String>, fallback: bool) -> Result<u32, Error> {
        let number = self.free()?;
        self.plug(number, name, None, fallback)
            .map_err(|fault| self.failed(fault))?;
        // One that was turned off in the desktop's settings, and removed, may
        // still be off; but this one was asked for.
        if let Err(fault) = self.desktop.turn_on(number) {
            warn!("Display {number} is off, and stays so: {fault}");
            self.failed(fault);
        }
        Ok(number)
    }

    pub fn remove(&mut self, number: u32) -> Result<(), Error> {
        if self.owed.remove(&number).is_some() {
            return Ok(());
        }
        self.held.remove(&number).ok_or(Error::NotFound(number))?;
        let removed = self.desktop.remove(number);
        removed.map_err(|fault| self.failed(fault))
    }

    /// Remove every display, with those that couldn't be brought back yet.
    pub fn remove_all(&mut self) -> Result<(), Error> {
        self.owed.clear();
        // The newest first, so that what is left keeps its place meanwhile.
        let numbers: Vec<_> = self.held.keys().rev().copied().collect();
        self.held.clear();
        let removed = self.desktop.remove_all(&numbers);
        removed.map_err(|fault| self.failed(fault))
    }

    /// Give a display a name, or its own again. A desktop takes one only with
    /// a new display, so it's added again, and comes back where it was.
    pub fn rename(&mut self, number: u32, name: Option<&str>) -> Result<(), Error> {
        let name = name.map(checked).transpose()?;
        self.refresh()?;
        let held = self.held.get(&number).ok_or(Error::NotFound(number))?;
        if held.name == name {
            return Ok(());
        }
        let mode = held.mode;
        self.plug_again(number, name, mode)
    }

    /// Set a display to a mode, adding it again where only a new one could
    /// have it.
    pub fn set_mode(&mut self, number: u32, mode: Mode) -> Result<(), Error> {
        self.refresh()?;
        let held = self.held.get(&number).ok_or(Error::NotFound(number))?;
        if !modes::valid(mode) {
            return Err(Error::ModeRefused);
        }
        let name = held.name.clone();
        match self.desktop.set_mode(number, mode) {
            Ok(true) => {
                self.note();
                Ok(())
            }
            Ok(false) => self.plug_again(number, name, mode),
            Err(fault) => Err(self.failed(fault)),
        }
    }

    /// Set a display to a scale, or the nearest that its mode allows: the one
    /// it has then.
    pub fn set_scale(&mut self, number: u32, scale: Scale) -> Result<Scale, Error> {
        if !SCALES.contains(&scale.factor()) {
            let (least, most) = (SCALES.start() * 100.0, SCALES.end() * 100.0);
            return Err(Error::Failed(format!(
                "A display's scale is from {least}% to {most}%."
            )));
        }
        self.change(number, |desktop| desktop.set_scale(number, scale))
    }

    pub fn turn(&mut self, number: u32, to: Orientation) -> Result<(), Error> {
        self.change(number, |desktop| desktop.turn(number, to))
    }

    pub fn make_primary(&mut self, number: u32) -> Result<(), Error> {
        self.change(number, |desktop| desktop.make_primary(number))
    }

    fn change<T>(
        &mut self,
        number: u32,
        change: impl FnOnce(&mut dyn Compositor) -> Result<T, Fault>,
    ) -> Result<T, Error> {
        self.refresh()?;
        if !self.held.contains_key(&number) {
            return Err(Error::NotFound(number));
        }
        change(self.desktop.as_mut()).map_err(|fault| self.failed(fault))
    }

    /// Bring back recorded displays.
    pub fn restore(&mut self, entries: &[Entry]) {
        for entry in entries {
            if !self.held.contains_key(&entry.number) {
                self.owed.insert(entry.number, entry.clone());
            }
        }
        self.bring_back(Instant::now());
    }

    /// Keep the displays that are there from before, on a desktop that has them
    /// outlive a `vdd`: at the modes that were `recorded`. One that wasn't
    /// recorded was the fallback display, where that is `wanted` and there is
    /// no other.
    pub fn take_over(&mut self, recorded: &[Entry], wanted: bool) {
        for number in self.desktop.lasting() {
            if self.held.contains_key(&number) {
                continue;
            }
            let entry = recorded.iter().find(|entry| entry.number == number);
            let mode = entry.map(|entry| entry.mode);
            let fallback = entry.is_none() && wanted && self.desktop.others(Some(number)) == 0;
            match self.plug(number, None, mode, fallback) {
                Ok(()) => info!("Took over display {number}"),
                Err(fault) => {
                    warn!("Can't take over display {number}: {fault}");
                    self.failed(fault);
                }
            }
        }
    }

    /// Go on with another connection. The desktop restarted, and its displays
    /// went with it: add them again.
    pub fn reconnected(&mut self, desktop: Box<dyn Compositor>) {
        self.desktop = desktop;
        self.lost = false;
        let entries = self.entries().into_iter();
        self.owed = entries.map(|entry| (entry.number, entry)).collect();
        let held = std::mem::take(&mut self.held);
        self.bring_back(Instant::now());
        let fallback = held.into_iter().find(|(_, held)| held.fallback);
        if let Some((number, held)) = fallback
            && !self.lost
            && let Err(fault) = self.plug(number, held.name, Some(held.mode), true)
        {
            // It's added anew where there is no other.
            warn!("Can't add the fallback display {number} again: {fault}");
            self.failed(fault);
        }
    }

    /// Add the displays that are to be there and aren't. One that can't be yet
    /// is no reason to leave out the rest, and is tried again later.
    fn bring_back(&mut self, now: Instant) {
        let began = Instant::now();
        // Where the desktop is gone, none can be.
        let owed = if self.lost {
            Vec::new()
        } else {
            std::mem::take(&mut self.owed).into_values().collect()
        };
        let shown: Vec<_> = owed.iter().map(shown_as).collect();
        let new = owed.iter().zip(&shown).map(|(entry, shown)| New {
            number: entry.number,
            shown,
            mode: entry.mode,
        });
        let added = self.desktop.add_all(&new.collect::<Vec<_>>());
        for (entry, added) in owed.into_iter().zip(added) {
            let number = entry.number;
            match added {
                Ok(()) => {
                    info!("Brought back display {number} at {}", entry.mode);
                    self.told.clear();
                    self.held.insert(number, Held::from(entry));
                }
                Err(fault) => {
                    // That the desktop is gone is said once.
                    if !self.lost {
                        self.warn_once(format!("Can't bring back display {number} yet: {fault}"));
                    }
                    self.failed(fault);
                    self.owed.insert(number, entry);
                }
            }
        }
        self.note();
        self.again = Some(now + began.elapsed() + self.pace.look);
    }

    /// Hear what others changed before acting on it.
    fn refresh(&mut self) -> Result<(), Error> {
        self.desktop.refresh().map_err(|fault| self.failed(fault))?;
        self.note();
        Ok(())
    }

    /// Read what the desktop has to say, once [`vdd_session::wait`] says there
    /// is something.
    pub fn read(&mut self) {
        let read = self.desktop.read();
        self.heard(read);
    }

    /// Take in what it said beside its answers: whether that was anything.
    pub fn catch_up(&mut self) -> bool {
        let caught_up = self.desktop.catch_up();
        self.heard(caught_up)
    }

    fn heard(&mut self, heard: Result<(), Fault>) -> bool {
        if let Err(fault) = heard {
            warn!("{fault}");
            self.lost = true;
        }
        let events = self.desktop.take_events();
        for event in &events {
            match *event {
                Event::Changed => self.note(),
                Event::Ended(number) => {
                    if self.held.remove(&number).is_some() {
                        info!("Display {number} was ended on the desktop");
                    }
                }
                Event::TakenAway(number) => {
                    let Some(held) = self.held.remove(&number) else {
                        continue;
                    };
                    info!("The desktop took display {number} away for now");
                    if !held.fallback {
                        self.owed.insert(number, held.entry(number));
                    }
                    self.again = Some(Instant::now() + self.pace.look);
                }
                Event::Open => self.again = None,
            }
        }
        !events.is_empty()
    }

    /// Try again what couldn't be brought back. Add the fallback display while
    /// there is no other of any kind, and remove it once there is; `wanted`
    /// when the setting is on.
    pub fn tend(&mut self, wanted: bool, now: Instant, clock: SystemTime) {
        if !self.owed.is_empty() && self.again.is_none_or(|again| now >= again) {
            self.bring_back(now);
        }
        // A display that is there because we were asked is one too.
        let others = self.desktop.others(self.fallback());
        if clock
            .duration_since(self.looked)
            .is_ok_and(|gap| gap > SLEPT)
        {
            self.woke = Some(now);
        }
        self.looked = clock;
        if others > 0 {
            self.alone_since = None;
        } else if self.alone_since.is_none() {
            self.alone_since = Some(now);
        }
        self.due = None;
        let due = self.alone_since.map(|alone| {
            let awake = self.woke.map_or(alone, |woke| woke + WAKING);
            awake.max(alone + self.pace.alone)
        });
        match self.fallback() {
            Some(number) if !wanted || others > 0 => match self.remove(number) {
                Ok(()) => info!("Removed the fallback display {number}"),
                Err(error) => warn!("Can't remove the fallback display {number}: {error}"),
            },
            None if wanted && due.is_some_and(|due| now < due) => self.due = due,
            None if wanted && due.is_some() => match self.add_one(None, true) {
                Ok(number) => {
                    info!("No display is connected: added the fallback display {number}");
                    self.told.clear();
                }
                Err(error) => self.warn_once(format!("Can't add the fallback display: {error}")),
            },
            _ => {}
        }
    }

    /// When to [`Self::tend`] next, where that is before the next look.
    pub fn due(&self) -> Option<Instant> {
        let again = self.again.filter(|_| !self.owed.is_empty());
        [self.due, again].into_iter().flatten().min()
    }

    fn fallback(&self) -> Option<u32> {
        let held = self.held.iter().find(|(_, held)| held.fallback);
        held.map(|(number, _)| *number)
    }

    /// The lowest number that no display has, another program's included.
    fn free(&self) -> Result<u32, Error> {
        (1..=MOST)
            .find(|number| {
                let ours = self.held.contains_key(number) || self.owed.contains_key(number);
                !ours && !self.desktop.has(*number)
            })
            .ok_or(Error::Full(MOST as usize))
    }

    /// Add a display with this number, at the mode it's to have, or the one
    /// the desktop knows for it.
    fn plug(
        &mut self,
        number: u32,
        name: Option<String>,
        mode: Option<Mode>,
        fallback: bool,
    ) -> Result<(), Fault> {
        let shown = name.clone().unwrap_or_else(|| shown_name(number));
        self.desktop.add(number, &shown, mode)?;
        let held = Held {
            name,
            mode: mode.unwrap_or(modes::FIRST),
            fallback,
        };
        self.held.insert(number, held);
        self.note();
        Ok(())
    }

    /// Have a new display in the place of one, with another name or mode. It
    /// comes back as it was when that can't be.
    fn plug_again(&mut self, number: u32, name: Option<String>, mode: Mode) -> Result<(), Error> {
        let entry = Entry { number, mode, name };
        let shown = shown_as(&entry);
        let new = New {
            number,
            shown: &shown,
            mode,
        };
        let changed = self.desktop.replace(new);
        let changed = changed.map_err(|fault| self.failed(fault));
        if changed.is_err() && self.desktop.holds(number) {
            return changed;
        }
        let Some(before) = self.held.remove(&number) else {
            return changed;
        };
        if changed.is_ok() {
            let fallback = before.fallback;
            let held = Held::from(entry);
            self.held.insert(number, Held { fallback, ..held });
            self.note();
        } else if !before.fallback {
            // A fallback display is added anew where there is no other.
            self.owed.insert(number, before.entry(number));
            self.bring_back(Instant::now());
        }
        changed
    }

    /// Note the modes the displays have now: a person changes them in the
    /// desktop's settings too.
    fn note(&mut self) {
        for (number, held) in &mut self.held {
            if let Some(mode) = self.desktop.mode(*number) {
                held.mode = mode;
            }
        }
    }

    fn warn_once(&mut self, text: String) {
        if !self.told.contains(&text) {
            warn!("{text}");
            self.told.insert(text);
        }
    }

    fn failed(&mut self, fault: Fault) -> Error {
        self.lost |= matches!(fault, Fault::Lost(_));
        Error::Failed(fault.to_string())
    }
}

impl AsFd for Keeper {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.desktop.as_fd()
    }
}

/// A name as a display shows it, or why it's none.
fn checked(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if valid_name(name) {
        Ok(name.to_string())
    } else {
        Err(Error::Failed(format!(
            "A display's name has 1 to {LONGEST_NAME} characters, all on one line."
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kde::Kde;
    use vdd_kwin::KWin;
    use vdd_kwin::fake::{Fake, Plasma, mode};

    const ONE: &str = "Virtual-ParsecDisplay-1";
    const TWO: &str = "Virtual-ParsecDisplay-2";

    /// One that has no patience for what KWin's programs have yet to see.
    fn over(kwin: KWin) -> Box<dyn Compositor> {
        Box::new(Kde::over(kwin, Duration::ZERO))
    }

    fn keeper(fake: &Fake) -> Keeper {
        Keeper::new(over(fake.connect()), Pace::USUAL)
    }

    /// Wait for what the made-up KWin does in its own time.
    fn soon(what: &str, mut is: impl FnMut() -> bool) {
        let late = Instant::now() + Duration::from_secs(5);
        while !is() {
            assert!(Instant::now() < late, "{what}: never");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn at(fake: &Fake, name: &str) -> ((u32, u32), u32) {
        let output = fake.output(name).unwrap();
        let (size, rate, _) = output.modes[output.current];
        (size, rate)
    }

    #[test]
    fn numbers_displays_from_one_and_fills_gaps() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let mut keeper = keeper(&fake);
            assert_eq!(keeper.add(None), Ok(1));
            assert_eq!(keeper.add(Some(" Living room ")), Ok(2));
            assert_eq!(fake.output(ONE).unwrap().shown, "ParsecDisplay 1");
            assert_eq!(fake.output(TWO).unwrap().shown, "Living room");
            keeper.remove(1).unwrap();
            assert!(fake.output(ONE).is_none());
            assert_eq!(keeper.add(None), Ok(1));
            assert_eq!(keeper.remove(3), Err(Error::NotFound(3)));
            // One that another program made has its number.
            let mut other = fake.connect();
            other.add("ParsecDisplay-3", "x", (800, 600)).unwrap();
            assert_eq!(keeper.add(None), Ok(4));
        }
    }

    #[test]
    fn adds_no_more_than_may_be() {
        let fake = Fake::new(Plasma::V6_8);
        let mut keeper = keeper(&fake);
        for number in 1..=MOST {
            assert_eq!(keeper.add(None), Ok(number));
        }
        assert_eq!(keeper.add(None), Err(Error::Full(16)));
        assert!(matches!(keeper.add(Some("a\nb")), Err(Error::Failed(_))));
    }

    #[test]
    fn sets_a_mode_in_place_or_adds_the_display_again() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let mut keeper = keeper(&fake);
            keeper.add(Some("Desk")).unwrap();
            fake.change(ONE, |output| output.position = (5000, 70));
            let first = fake.output(ONE).unwrap().number;
            keeper.set_mode(1, mode(1284, 2778, 60)).unwrap();
            assert_eq!(at(&fake, ONE), ((1284, 2778), 60_000), "{plasma:?}");
            let stays = fake.output(ONE).unwrap().number == first;
            assert_eq!(stays, plasma.takes_modes(), "{plasma:?}");
            let output = fake.output(ONE).unwrap();
            assert_eq!(output.position, (5000, 70), "KWin keeps its place");
            assert_eq!(output.shown, "Desk");

            let fast = keeper.set_mode(1, mode(1280, 720, 144));
            if plasma.takes_modes() {
                assert_eq!(fast, Ok(()));
                assert_eq!(at(&fake, ONE), ((1280, 720), 144_000));
            } else {
                assert!(matches!(fast, Err(Error::Failed(_))), "{fast:?}");
                assert_eq!(at(&fake, ONE), ((1284, 2778), 60_000), "as it was");
            }
            assert_eq!(
                keeper.set_mode(1, mode(100, 100, 60)),
                Err(Error::ModeRefused)
            );
        }
    }

    #[test]
    fn offers_the_modes_windows_has() {
        let fake = Fake::new(Plasma::V6_7);
        keeper(&fake).add(None).unwrap();
        let fake = Fake::new(Plasma::V6_8);
        let mut keeper = keeper(&fake);
        keeper.add(None).unwrap();
        let modes = fake.output(ONE).unwrap().modes;
        assert!(modes.contains(&((3840, 2160), 144_000, true)));
        // A second one of the same name has them already.
        keeper.remove(1).unwrap();
        keeper.add(None).unwrap();
        assert_eq!(fake.output(ONE).unwrap().modes.len(), modes.len());
    }

    #[test]
    fn renames_by_adding_it_again() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let mut keeper = keeper(&fake);
            keeper.add(None).unwrap();
            keeper.set_mode(1, mode(2560, 1600, 60)).unwrap();
            fake.change(ONE, |output| output.scale = 1.5);
            keeper.rename(1, Some("Tablet")).unwrap();
            let output = fake.output(ONE).unwrap();
            assert_eq!((output.shown.as_str(), output.scale), ("Tablet", 1.5));
            assert_eq!(at(&fake, ONE), ((2560, 1600), 60_000));
            let same = output.number;
            keeper.rename(1, Some("Tablet")).unwrap();
            assert_eq!(fake.output(ONE).unwrap().number, same, "nothing to do");
            keeper.rename(1, None).unwrap();
            assert_eq!(fake.output(ONE).unwrap().shown, "ParsecDisplay 1");
        }
    }

    #[test]
    fn turns_on_what_it_is_asked_for() {
        let fake = Fake::new(Plasma::V6_3);
        let mut keeper = keeper(&fake);
        keeper.add(None).unwrap();
        fake.change(ONE, |output| output.on = false);
        // It stays as its person wants it, a new size or a sign-in later.
        keeper.set_mode(1, mode(1280, 720, 60)).unwrap();
        assert!(!fake.output(ONE).unwrap().on);
        let entries = keeper.entries();
        keeper.remove(1).unwrap();
        keeper.restore(&entries);
        assert!(!fake.output(ONE).unwrap().on);
        // A new one is wanted.
        keeper.remove(1).unwrap();
        assert_eq!(keeper.add(None), Ok(1));
        assert!(fake.output(ONE).unwrap().on);
        // It is there all the same where KWin can't turn it on now.
        fake.state().away = true;
        assert_eq!(keeper.add(None), Ok(2));
        assert!(!fake.output(TWO).unwrap().on);
        assert!(!keeper.is_lost());
    }

    #[test]
    fn lets_the_desktop_see_a_display_before_it_goes() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let seen = Duration::from_millis(if plasma.takes_modes() { 10_000 } else { 100 });
            let kde = Kde::over(fake.connect(), seen);
            let mut keeper = Keeper::new(Box::new(kde), Pace::USUAL);
            let start = Instant::now();
            keeper.add(None).unwrap();
            // The one that takes its place stays as long.
            keeper.rename(1, Some("Desk")).unwrap();
            keeper.remove(1).unwrap();
            let waited = start.elapsed() >= 2 * seen;
            assert_eq!(waited, !plasma.takes_modes(), "{plasma:?}");
        }
    }

    #[test]
    fn puts_a_display_back_when_its_change_fails() {
        let fake = Fake::new(Plasma::V6_3);
        let mut keeper = keeper(&fake);
        keeper.add(Some("Desk")).unwrap();
        fake.state().fails = Some("no more".into());
        let failed = keeper.set_mode(1, mode(1280, 720, 60));
        assert_eq!(failed, Err(Error::Failed("no more".into())));
        assert_eq!(at(&fake, ONE), ((1920, 1080), 60_000));
        assert_eq!(fake.output(ONE).unwrap().shown, "Desk");
    }

    #[test]
    fn adds_everything_again_when_kwin_restarts() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let mut keeper = keeper(&fake);
            keeper.add(None).unwrap();
            keeper.add(Some("Desk")).unwrap();
            keeper.set_mode(2, mode(1280, 720, 60)).unwrap();
            fake.hang_up();
            soon("it hears", || {
                keeper.read();
                keeper.is_lost()
            });
            soon("they go", || {
                fake.output(ONE).or(fake.output(TWO)).is_none()
            });
            keeper.reconnected(over(fake.connect()));
            assert!(!keeper.is_lost());
            assert_eq!(at(&fake, ONE), ((1920, 1080), 60_000));
            assert_eq!(at(&fake, TWO), ((1280, 720), 60_000));
            assert_eq!(fake.output(TWO).unwrap().shown, "Desk");
        }
    }

    #[test]
    fn loses_nothing_to_a_kwin_that_crashes_twice() {
        let fake = Fake::new(Plasma::V6_8);
        let mut keeper = keeper(&fake);
        keeper.add(None).unwrap();
        keeper.add(Some("Desk")).unwrap();
        keeper.set_mode(2, mode(1280, 720, 144)).unwrap();
        let entries = keeper.entries();
        fake.hang_up();
        // This one is gone before it has added any.
        let next = fake.connect();
        fake.hang_up();
        keeper.reconnected(over(next));
        assert!(keeper.is_lost());
        assert_eq!(keeper.entries(), entries, "they are still to be there");
        keeper.reconnected(over(fake.connect()));
        assert!(!keeper.is_lost());
        assert_eq!(keeper.entries(), entries);
        assert_eq!(at(&fake, ONE), ((1920, 1080), 60_000));
        assert_eq!(at(&fake, TWO), ((1280, 720), 144_000));
    }

    #[test]
    fn removes_every_display_and_what_waits_to_come_back() {
        let fake = Fake::new(Plasma::V6_8);
        let mut keeper = keeper(&fake);
        keeper.add(None).unwrap();
        fake.state().fails = Some("not now".into());
        let waits = Entry {
            number: 2,
            mode: modes::FIRST,
            name: None,
        };
        keeper.restore(&[waits]);
        soon("it is taken back", || fake.output(TWO).is_none());
        assert_eq!(keeper.entries().len(), 2);
        assert_eq!(keeper.add(None), Ok(3), "its number stays its own");
        // One that waits can be removed by itself, and all of them at once.
        keeper.remove(2).unwrap();
        assert_eq!(keeper.entries().len(), 2);
        assert_eq!(keeper.remove_all(), Ok(()));
        assert!(keeper.is_empty());
        assert_eq!(fake.state().outputs.len(), 1, "the monitor");
    }

    #[test]
    fn asks_a_slow_kwin_once_to_remove_a_display() {
        let fake = Fake::new(Plasma::V6_8);
        let kwin = fake.connect_hasty(Duration::from_millis(200));
        let mut keeper = Keeper::new(over(kwin), Pace::USUAL);
        keeper.add(None).unwrap();
        keeper.add(None).unwrap();
        fake.state().busy = true;
        assert!(matches!(keeper.remove(1), Err(Error::Failed(_))));
        assert_eq!(keeper.remove(1), Err(Error::NotFound(1)), "it is told");
        fake.state().busy = false;
        soon("it goes", || fake.output(ONE).is_none());
        assert_eq!(keeper.add(None), Ok(1));
        assert!(!keeper.is_lost());
        assert!(fake.output(TWO).is_some());
    }

    #[test]
    fn brings_back_what_it_recorded() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let mut first = keeper(&fake);
            first.add(None).unwrap();
            first.add(Some("Desk")).unwrap();
            first.remove(1).unwrap();
            first.set_mode(2, mode(1600, 900, 60)).unwrap();
            // As a person sets it in System Settings.
            if plasma.takes_modes() {
                fake.change(TWO, |output| {
                    let fast = |m: &(_, _, _)| (m.0, m.1) == ((2560, 1440), 120_000);
                    output.current = output.modes.iter().position(fast).unwrap();
                });
                soon("it hears", || {
                    first.read();
                    first.entries()[0].mode.hz == 120
                });
            }
            let entries = first.entries();
            drop(first);

            // On a KWin that knows nothing of them.
            let fake = Fake::new(plasma);
            let mut second = keeper(&fake);
            second.restore(&entries);
            assert_eq!(second.entries(), entries);
            assert!(fake.output(ONE).is_none());
            let expected = if plasma.takes_modes() {
                ((2560, 1440), 120_000)
            } else {
                ((1600, 900), 60_000)
            };
            assert_eq!(at(&fake, TWO), expected, "{plasma:?}");
            assert_eq!(fake.output(TWO).unwrap().shown, "Desk");
        }
    }

    #[test]
    fn has_a_fallback_display_while_there_is_no_other() {
        let fake = Fake::new(Plasma::V6_8);
        let mut keeper = keeper(&fake);
        let start = Instant::now();
        let clock = SystemTime::now();
        let look = |keeper: &mut Keeper, seconds: u64, slept: u64| {
            // What the made-up KWin has to say by then.
            std::thread::sleep(Duration::from_millis(30));
            keeper.read();
            let gone_by = Duration::from_secs(seconds);
            let clock = clock + gone_by + Duration::from_secs(slept);
            keeper.tend(true, start + gone_by, clock);
            fake.output(ONE).is_some()
        };
        assert!(!look(&mut keeper, 1, 0), "a monitor is there");
        fake.unplug("DP-1");
        assert!(!look(&mut keeper, 2, 0), "gone for a moment, maybe");
        assert_eq!(keeper.due(), Some(start + Duration::from_secs(7)));
        assert!(look(&mut keeper, 7, 0));
        assert_eq!(keeper.due(), None);
        assert_eq!(keeper.entries(), [], "not to be brought back");
        assert!(look(&mut keeper, 8, 0), "it is no other display itself");
        fake.plug("DP-1");
        assert!(!look(&mut keeper, 9, 0));

        // After a sleep the monitors get longer.
        fake.unplug("DP-1");
        assert!(!look(&mut keeper, 10, 3600));
        assert!(!look(&mut keeper, 16, 3600));
        assert_eq!(keeper.due(), Some(start + Duration::from_secs(20)));
        assert!(look(&mut keeper, 20, 3600));
        // One that was asked for is another, and turning it off removes it.
        assert_eq!(keeper.add(None), Ok(2));
        assert!(!look(&mut keeper, 21, 3600));
        keeper.remove(2).unwrap();
        assert!(!look(&mut keeper, 22, 3600));
        assert!(look(&mut keeper, 27, 3600));
        keeper.tend(false, Instant::now(), SystemTime::now());
        assert!(fake.output(ONE).is_none());
    }
}

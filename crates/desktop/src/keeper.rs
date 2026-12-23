//! The displays that are kept: added, changed and removed as asked, added
//! again when KWin restarts, and the fallback display.

use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant, SystemTime};

use log::{info, warn};
use vdd_core::{Error, Mode};
use vdd_kwin::{Fault, KWin, ONLY_RATE, output_name};

use crate::record::Entry;
use crate::{LONGEST_NAME, MOST, modes, own_name, shown_name, valid_name};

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
    /// How long to stay with nothing to keep.
    pub idle: Duration,
    /// How long KWin may take to be there and let us in, or to be back.
    pub start: Duration,
}

impl Pace {
    pub const USUAL: Self = Self {
        look: Duration::from_secs(5),
        alone: Duration::from_secs(5),
        seen: Duration::from_secs(1),
        idle: Duration::from_secs(10),
        start: Duration::from_secs(10),
    };
}

/// No fallback display this soon after the machine wakes: monitors take a
/// moment to show up.
const WAKING: Duration = Duration::from_secs(10);
/// A longer gap than this between looks means the machine slept.
const SLEPT: Duration = Duration::from_secs(30);

/// A display of ours.
#[derive(Debug, Clone)]
struct Held {
    /// What removes it.
    stream: u32,
    /// When it was added.
    since: Instant,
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

#[derive(Debug)]
pub struct Keeper {
    kwin: KWin,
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
    pub fn new(kwin: KWin, pace: Pace) -> Self {
        Self {
            kwin,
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

    /// Whether there is nothing to keep.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty() && self.owed.is_empty()
    }

    /// Whether KWin lets us add displays. It says so only to a program that
    /// connects.
    pub fn may_add(&self) -> bool {
        self.kwin.may_add()
    }

    /// Whether KWin is gone, and [`Self::reconnected`] is due.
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
        // One that was turned off in System Settings, and removed, is still off
        // to KWin; but this one was asked for.
        let output = output_name(&own_name(number));
        if self.kwin.output(&output).is_some_and(|one| !one.enabled)
            && let Err(fault) = self.kwin.enable(&output)
        {
            warn!("Display {number} is off, and stays so: {fault}");
            self.failed(fault);
        }
        Ok(number)
    }

    pub fn remove(&mut self, number: u32) -> Result<(), Error> {
        if self.owed.remove(&number).is_some() {
            return Ok(());
        }
        let held = self.held.get(&number).ok_or(Error::NotFound(number))?;
        let own = own_name(number);
        let output = self.kwin.output(&output_name(&own));
        // A KWin that takes modes for it is newer than that fault.
        if output.is_some_and(|output| !output.takes_modes()) {
            std::thread::sleep(self.pace.seen.saturating_sub(held.since.elapsed()));
        }
        let removed = self.kwin.remove(&own, held.stream);
        // KWin was told, and hangs up on whoever tells it twice: where it
        // takes its time, the display goes later.
        self.held.remove(&number);
        removed.map_err(|fault| self.failed(fault))
    }

    /// Give a display a name, or its own again. KWin takes one only with a new
    /// display, so it's added again: KWin puts it where it was.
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

    /// Set a display to a mode. Where KWin takes no modes for it, a new size
    /// adds it again, and there is one rate.
    pub fn set_mode(&mut self, number: u32, mode: Mode) -> Result<(), Error> {
        self.refresh()?;
        let held = self.held.get(&number).ok_or(Error::NotFound(number))?;
        if !modes::valid(mode) {
            return Err(Error::ModeRefused);
        }
        let output = output_name(&own_name(number));
        let shown = self.kwin.output(&output);
        if shown.is_some_and(|output| !output.takes_modes()) {
            if mode.hz != ONLY_RATE {
                return Err(Error::Failed(format!(
                    "KWin shows virtual displays at {} Hz alone before Plasma 6.6.1.",
                    ONLY_RATE
                )));
            }
            if held.mode == mode {
                return Ok(());
            }
            let name = held.name.clone();
            return self.plug_again(number, name, mode);
        }
        self.switch(&output, mode)
            .map_err(|fault| self.failed(fault))?;
        self.note();
        Ok(())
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

    /// Go on with another connection. KWin restarted, and its displays went
    /// with it: add them again.
    pub fn reconnected(&mut self, kwin: KWin) {
        self.kwin = kwin;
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
        for (number, entry) in std::mem::take(&mut self.owed) {
            // Where KWin is gone, none can be.
            if !self.lost {
                match self.plug(number, entry.name.clone(), Some(entry.mode), false) {
                    Ok(()) => {
                        info!("Brought back display {number} at {}", entry.mode);
                        self.told.clear();
                        continue;
                    }
                    Err(fault) => {
                        self.warn_once(format!("Can't bring back display {number} yet: {fault}"));
                        self.failed(fault);
                    }
                }
            }
            self.owed.insert(number, entry);
        }
        self.again = Some(now + began.elapsed() + self.pace.look);
    }

    /// Hear what others changed before acting on it.
    fn refresh(&mut self) -> Result<(), Error> {
        self.kwin.refresh().map_err(|fault| self.failed(fault))?;
        self.note();
        Ok(())
    }

    /// Read what KWin has to say, once [`vdd_session::wait`] says there is
    /// something.
    pub fn read(&mut self) {
        let read = self.kwin.read();
        self.heard(read);
    }

    /// Take in what KWin said beside its answers.
    pub fn catch_up(&mut self) {
        let caught_up = self.kwin.catch_up();
        self.heard(caught_up);
    }

    fn heard(&mut self, heard: Result<(), Fault>) {
        if let Err(fault) = heard {
            warn!("{fault}");
            self.lost = true;
        }
        if self.kwin.take_changed() {
            self.note();
        }
    }

    /// Try again what couldn't be brought back. Add the fallback display while
    /// there is no other of any kind, and remove it once there is; `wanted`
    /// when the setting is on.
    pub fn tend(&mut self, wanted: bool, now: Instant, clock: SystemTime) {
        if !self.owed.is_empty() && self.again.is_none_or(|again| now >= again) {
            self.bring_back(now);
        }
        // A display that is there because we were asked is one too.
        let fallback = self.fallback().map(|number| output_name(&own_name(number)));
        let is_other = |name: &String| Some(name) != fallback.as_ref();
        let others = self.kwin.outputs().filter(|o| is_other(&o.name)).count();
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
        self.due
    }

    fn fallback(&self) -> Option<u32> {
        let held = self.held.iter().find(|(_, held)| held.fallback);
        held.map(|(number, _)| *number)
    }

    /// The lowest number that no display has, another program's included.
    fn free(&self) -> Result<u32, Error> {
        (1..=MOST)
            .find(|number| {
                let output = output_name(&own_name(*number));
                let ours = self.held.contains_key(number) || self.owed.contains_key(number);
                !ours && self.kwin.output(&output).is_none()
            })
            .ok_or(Error::Full(MOST as usize))
    }

    /// Add a display with this number, at the mode it's to have, or the one
    /// KWin knows for it.
    fn plug(
        &mut self,
        number: u32,
        name: Option<String>,
        mode: Option<Mode>,
        fallback: bool,
    ) -> Result<(), Fault> {
        let own = own_name(number);
        let shown = name.clone().unwrap_or_else(|| shown_name(number));
        let first = Mode {
            hz: ONLY_RATE,
            ..mode.unwrap_or(modes::FIRST)
        };
        let stream = self.kwin.add(&own, &shown, (first.width, first.height))?;
        let held = Held {
            stream,
            since: Instant::now(),
            name,
            mode: first,
            fallback,
        };
        self.held.insert(number, held);
        self.note();
        // The display is there: that its modes aren't is no reason to lose it.
        let output = output_name(&own);
        if let Err(fault) = self.fit_out(&output, mode) {
            warn!("Display {number} has not all its modes: {fault}");
            if matches!(fault, Fault::Lost(_)) {
                // And the display with it.
                self.held.remove(&number);
                return Err(fault);
            }
        }
        self.note();
        Ok(())
    }

    /// Have a new display offer every mode, and set it to the one it's to
    /// have where KWin didn't know.
    fn fit_out(&mut self, output: &str, mode: Option<Mode>) -> Result<(), Fault> {
        let Some(shown) = self.kwin.output(output).filter(|o| o.takes_modes()) else {
            return Ok(());
        };
        let now = shown.mode();
        let offered = modes::offered(mode.into_iter().chain(now));
        // KWin keeps the modes of a display it knows.
        if !offered.iter().all(|mode| shown.modes().any(|m| m == *mode)) {
            self.kwin.offer(output, &offered)?;
        }
        match mode {
            Some(mode) if now != Some(mode) => self.kwin.set_mode(output, mode),
            _ => Ok(()),
        }
    }

    /// Set an output to a mode, offered first where it isn't yet.
    fn switch(&mut self, output: &str, mode: Mode) -> Result<(), Fault> {
        let shown = self.kwin.output(output);
        if !shown.is_some_and(|output| output.modes().any(|m| m == mode)) {
            let now = shown.and_then(|output| output.mode());
            let offered = modes::offered([mode].into_iter().chain(now));
            self.kwin.offer(output, &offered)?;
        }
        self.kwin.set_mode(output, mode)
    }

    /// Remove a display and add it with another name or mode. It comes back as
    /// it was when that can't be.
    fn plug_again(&mut self, number: u32, name: Option<String>, mode: Mode) -> Result<(), Error> {
        let before = self.held[&number].clone();
        let changed = self.remove(number).and_then(|()| {
            let added = self.plug(number, name, Some(mode), before.fallback);
            added.map_err(|fault| self.failed(fault))
        });
        // A fallback display is added anew where there is no other.
        if changed.is_err() && !before.fallback && !self.held.contains_key(&number) {
            self.owed.insert(number, before.entry(number));
            self.bring_back(Instant::now());
        }
        changed
    }

    /// Note the modes the displays have now: a person changes them in System
    /// Settings too.
    fn note(&mut self) {
        for (number, held) in &mut self.held {
            let output = self.kwin.output(&output_name(&own_name(*number)));
            if let Some(mode) = output.and_then(|output| output.mode()) {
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
        self.kwin.as_fd()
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
    use vdd_kwin::fake::{Fake, Plasma, mode};

    const ONE: &str = "Virtual-ParsecDisplay-1";
    const TWO: &str = "Virtual-ParsecDisplay-2";

    fn keeper(fake: &Fake) -> Keeper {
        let pace = Pace {
            seen: Duration::ZERO,
            ..Pace::USUAL
        };
        Keeper::new(fake.connect(), pace)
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
            let first = keeper.held[&1].stream;
            keeper.set_mode(1, mode(1284, 2778, 60)).unwrap();
            assert_eq!(at(&fake, ONE), ((1284, 2778), 60_000), "{plasma:?}");
            let stays = keeper.held[&1].stream == first;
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
            let stream = keeper.held[&1].stream;
            keeper.rename(1, Some("Tablet")).unwrap();
            assert_eq!(keeper.held[&1].stream, stream, "nothing to do");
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
            let pace = Pace {
                seen,
                ..Pace::USUAL
            };
            let mut keeper = Keeper::new(fake.connect(), pace);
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
            let patience = Instant::now() + Duration::from_secs(5);
            while !keeper.is_lost() {
                assert!(Instant::now() < patience, "it never heard");
                keeper.read();
            }
            while fake.output(ONE).is_some() || fake.output(TWO).is_some() {
                assert!(Instant::now() < patience, "they never went");
            }
            keeper.reconnected(fake.connect());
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
        keeper.reconnected(next);
        assert!(keeper.is_lost());
        assert_eq!(keeper.entries(), entries, "they are still to be there");
        keeper.reconnected(fake.connect());
        assert!(!keeper.is_lost());
        assert_eq!(keeper.entries(), entries);
        assert_eq!(at(&fake, ONE), ((1920, 1080), 60_000));
        assert_eq!(at(&fake, TWO), ((1280, 720), 144_000));
    }

    #[test]
    fn asks_a_slow_kwin_once_to_remove_a_display() {
        let fake = Fake::new(Plasma::V6_8);
        let kwin = fake.connect_hasty(Duration::from_millis(200));
        let mut keeper = Keeper::new(kwin, Pace::USUAL);
        keeper.add(None).unwrap();
        keeper.add(None).unwrap();
        fake.state().busy = true;
        assert!(matches!(keeper.remove(1), Err(Error::Failed(_))));
        assert_eq!(keeper.remove(1), Err(Error::NotFound(1)), "it is told");
        fake.state().busy = false;
        let patience = Instant::now() + Duration::from_secs(5);
        while fake.output(ONE).is_some() {
            assert!(Instant::now() < patience, "it never went");
        }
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
                let patience = Instant::now() + Duration::from_secs(5);
                while first.entries()[0].mode.hz != 120 {
                    assert!(Instant::now() < patience, "it never heard");
                    first.read();
                }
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

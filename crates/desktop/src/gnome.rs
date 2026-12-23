//! GNOME's displays. It gives them no name of ours and knows none of them
//! again, so what is to last of them is kept here, and so is how the person's
//! own monitors were: Mutter lays all of them out anew whenever a display
//! comes or goes.

mod layout;

use std::collections::BTreeMap;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;
use std::time::Duration;

use log::warn;
use vdd_core::{DriverKind, Mode, Orientation, VirtualDisplay};
use vdd_mutter::{self as mutter, Area, Lease, Mutter, State, Timing};
use vdd_session::{Fault, Picture};

use self::layout::{Layout, Layouts};
use crate::compositor::{Compositor, Event};
use crate::{Offer, modes, shown_name};

/// How often to put the monitors back where they were, as somebody else may
/// change them just then.
const TRIES: usize = 3;
/// How long a recording may take to show something.
const SHOWN_WITHIN: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(crate) struct Gnome {
    mutter: Mutter,
    /// What each display of ours is there by, by number.
    leases: BTreeMap<u32, Lease>,
    /// The monitors when they were last looked at.
    state: State,
    /// How they were arranged then.
    before: Layout,
    layouts: Layouts,
    /// Where the layouts are kept; nowhere without a home folder.
    folder: Option<PathBuf>,
    events: Vec<Event>,
}

impl Gnome {
    pub fn over(mut mutter: Mutter, folder: Option<PathBuf>) -> Result<Self, Fault> {
        let state = mutter.state()?;
        let leases = BTreeMap::new();
        let layouts = folder.as_deref().map(Layouts::read);
        Ok(Self {
            mutter,
            before: Layout::of(&state, &leases),
            leases,
            state,
            layouts: layouts.unwrap_or_default(),
            folder,
            events: Vec::new(),
        })
    }

    /// Look at the monitors. Where others are there than before, Mutter has
    /// laid them out anew: put them back where they were. With none of ours
    /// among them it knows by itself.
    fn settle(&mut self) -> Result<(), Fault> {
        let mut tries = 0;
        loop {
            self.state = self.mutter.state()?;
            let now = Layout::of(&self.state, &self.leases);
            let ours = now.has_ours() || self.before.has_ours();
            if now.is_of_the_same(&self.before) || !ours {
                self.before = now;
                break;
            }
            let areas = self
                .layouts
                .arrange(&self.state, &self.leases, &self.before);
            if areas.is_empty() || self.state.is_arranged(&areas) {
                self.before = now;
                break;
            }
            tries += 1;
            match self.mutter.apply(&self.state, &areas) {
                Ok(()) => {
                    self.state = self.mutter.state()?;
                    self.before = Layout::of(&self.state, &self.leases);
                    break;
                }
                Err(Fault::Refused(_)) if tries < TRIES => {}
                Err(Fault::Refused(why)) => {
                    warn!("The monitors stay as GNOME laid them out: {why}");
                    // And that is nothing to remember.
                    self.before = now;
                    return Ok(());
                }
                Err(lost) => return Err(lost),
            }
        }
        if self.layouts.remember(&self.before)
            && let Some(folder) = &self.folder
            && let Err(error) = self.layouts.write(folder)
        {
            warn!("Can't keep where the monitors are: {error}");
        }
        Ok(())
    }

    fn connector(&self, number: u32) -> Result<String, Fault> {
        let lease = self.leases.get(&number);
        let connector = lease.map(|lease| lease.connector.clone());
        connector.ok_or_else(|| Fault::Refused(format!("Display {number} is gone.")))
    }

    fn timing(&self, area: &Area, connector: &str) -> Option<&Timing> {
        let mut shown = area.monitors.iter();
        self.state
            .timing(shown.find(|one| one.connector == connector)?)
    }

    fn display(&self, number: u32, connector: &str) -> VirtualDisplay {
        let area = self.state.area(connector);
        let timing = area.and_then(|area| self.timing(area, connector));
        VirtualDisplay {
            driver: DriverKind::Mutter,
            index: number,
            device_name: connector.into(),
            number,
            monitor_id: connector.into(),
            active: area.is_some(),
            primary: area.is_some_and(|area| area.primary),
            mode: timing.map(Timing::mode),
            orientation: Orientation::from_raw(area.map_or(0, |area| area.transform)),
            hdr: None,
            restore: None,
            monitor_name: Some(shown_name(number)),
        }
    }
}

impl Compositor for Gnome {
    fn driver(&self) -> DriverKind {
        DriverKind::Mutter
    }

    fn version(&self) -> Option<String> {
        Some(self.mutter.version().to_string())
    }

    /// GNOME says of a virtual monitor whose it is to nobody.
    fn displays(&mut self) -> Result<Option<Vec<VirtualDisplay>>, Fault> {
        let displays = self.leases.iter();
        let displays = displays.map(|(number, lease)| self.display(*number, &lease.connector));
        Ok((!self.leases.is_empty()).then(|| displays.collect()))
    }

    fn offer(&self, output: &str) -> Option<Offer> {
        let modes = &self.state.monitor(output)?.modes;
        Some(Offer::new(modes.iter().map(Timing::mode).collect(), None))
    }

    /// GNOME takes screenshots for programs of its own alone, but records a
    /// monitor for any: that has its first picture at once.
    fn capture(&mut self, output: &str) -> Result<Picture, Fault> {
        let recording = self.mutter.record(output)?;
        let picture = vdd_pipewire::picture(recording.node, SHOWN_WITHIN);
        self.mutter.stop(recording)?;
        picture.map_err(Fault::Refused)
    }

    fn may_add(&self) -> bool {
        true
    }

    fn has(&self, number: u32) -> bool {
        self.leases.contains_key(&number)
    }

    fn mode(&self, number: u32) -> Option<Mode> {
        let connector = &self.leases.get(&number)?.connector;
        let area = self.state.area(connector)?;
        self.timing(area, connector).map(Timing::mode)
    }

    fn others(&self, but: Option<u32>) -> usize {
        let but = but.and_then(|number| self.leases.get(&number));
        let others = self.state.monitors.iter().filter(|one| {
            let same = but.is_some_and(|lease| lease.connector == one.connector);
            !same && !one.leased
        });
        others.count()
    }

    fn add(&mut self, number: u32, _: &str, mode: Option<Mode>) -> Result<(), Fault> {
        self.settle()?;
        let mode = mode.or_else(|| self.layouts.mode_of(number));
        let modes = modes::offered([mode.unwrap_or(modes::FIRST)]);
        let lease = self.mutter.add(&modes)?;
        self.leases.insert(number, lease);
        self.settle()
    }

    fn remove(&mut self, number: u32) -> Result<(), Fault> {
        self.settle()?;
        let Some(lease) = self.leases.remove(&number) else {
            return Ok(());
        };
        let removed = self.mutter.remove(&lease);
        self.settle()?;
        removed
    }

    fn turn_on(&mut self, number: u32) -> Result<(), Fault> {
        let connector = self.connector(number)?;
        if self.state.area(&connector).is_some() {
            return Ok(());
        }
        let areas = self.layouts.turned_on(&self.state, number, &connector);
        self.mutter.apply(&self.state, &areas)?;
        self.settle()
    }

    /// A mode that a monitor wasn't given as it was added takes a new one.
    fn set_mode(&mut self, number: u32, mode: Mode) -> Result<bool, Fault> {
        let connector = self.connector(number)?;
        let has = self.mutter.set_mode(&connector, mode)?;
        self.settle()?;
        Ok(has)
    }

    fn turn(&mut self, number: u32, to: Orientation) -> Result<(), Fault> {
        let connector = self.connector(number)?;
        self.mutter.turn(&connector, to)?;
        self.settle()
    }

    fn make_primary(&mut self, number: u32) -> Result<(), Fault> {
        let connector = self.connector(number)?;
        self.mutter.make_primary(&connector)?;
        self.settle()
    }

    fn refresh(&mut self) -> Result<(), Fault> {
        self.catch_up()?;
        self.settle()
    }

    fn read(&mut self) -> Result<(), Fault> {
        self.mutter.read()
    }

    fn catch_up(&mut self) -> Result<(), Fault> {
        self.mutter.catch_up()?;
        let said = self.mutter.take_events();
        if said.is_empty() {
            return Ok(());
        }
        let ended = self.leases.extract_if(.., |_, lease| {
            let mut said = said.iter();
            said.any(|one| matches!(one, mutter::Event::Closed(it) if *it == lease.session))
        });
        let ended: Vec<u32> = ended.map(|(number, _)| number).collect();
        let unlocked = said.contains(&mutter::Event::Unlocked);
        if !ended.is_empty() {
            // The lock screen ends them, and lets nobody add others. Where one
            // may, a person ended them, with the button that stops sharing.
            let locked = unlocked || !self.mutter.lets_in()?;
            let what = if locked {
                Event::TakenAway
            } else {
                Event::Ended
            };
            self.events.extend(ended.into_iter().map(what));
        }
        self.settle()?;
        self.events.push(Event::Changed);
        self.events.extend(unlocked.then_some(Event::Open));
        Ok(())
    }

    fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}

impl AsFd for Gnome {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.mutter.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::{Instant, SystemTime};

    use vdd_core::Error;
    use vdd_mutter::fake::{Fake, FakeMonitor, mode};

    use crate::keeper::{Keeper, Pace};

    /// A folder that is gone after the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("pd-gnome-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn keeper(fake: &Fake, folder: &Path) -> Keeper {
        let gnome = Gnome::over(fake.connect(), Some(folder.into())).unwrap();
        Keeper::new(Box::new(gnome), Pace::USUAL)
    }

    /// Have a keeper hear what was said by now.
    fn hear(keeper: &mut Keeper) {
        std::thread::sleep(Duration::from_millis(30));
        keeper.read();
        keeper.catch_up();
        assert!(!keeper.is_lost());
    }

    /// A person's own monitor, not as it comes from its maker.
    fn settled(fake: &Fake, connector: &str, place: (i32, i32)) -> FakeMonitor {
        fake.change(connector, |one| {
            (one.mode, one.scale) = (mode(2560, 1440, 144), 1.25);
            (one.place, one.color) = (place, 1);
        });
        fake.monitor(connector).unwrap()
    }

    #[test]
    fn leaves_the_other_monitors_as_they_are() {
        let folder = Folder::new("others");
        let fake = Fake::new();
        let main = settled(&fake, "DP-1", (0, 0));
        let mut keeper = keeper(&fake, &folder.0);
        let same = |what: &str| {
            let now = fake.monitor("DP-1").unwrap();
            assert_eq!((now.mode, now.scale), (main.mode, main.scale), "{what}");
            assert_eq!((now.color, now.primary), (1, true), "{what}");
            now.place
        };
        assert_eq!(keeper.add(None), Ok(1));
        assert_eq!(same("one more"), (0, 0));
        let ours = fake.monitor("Meta-0").unwrap();
        assert_eq!((ours.mode, ours.place), (modes::FIRST, (2048, 0)));
        assert_eq!(keeper.add(None), Ok(2));
        same("two more");
        // In place, by adding it anew, and by turning it.
        keeper.set_mode(1, mode(3840, 2160, 60)).unwrap();
        same("a mode it has");
        assert_eq!(fake.monitor("Meta-1").unwrap().place, (2048 + 3840, 0));
        keeper.set_mode(1, mode(1284, 2778, 120)).unwrap();
        same("a mode it has not");
        assert_eq!(fake.monitor("Meta-0").unwrap().mode, mode(1284, 2778, 120));
        keeper.turn(1, Orientation::Portrait).unwrap();
        same("a turn");
        // A person's other monitor comes and goes.
        fake.plug("DP-2");
        hear(&mut keeper);
        same("another monitor");
        fake.unplug("DP-2");
        hear(&mut keeper);
        same("and it's gone");
        keeper.remove_all().unwrap();
        assert_eq!(same("none of ours"), (0, 0));
        assert_eq!(fake.state().monitors.len(), 1);

        // Without one of ours GNOME is left to itself.
        let applied = fake.state().applied;
        fake.plug("DP-2");
        hear(&mut keeper);
        assert_eq!(fake.state().applied, applied);
    }

    #[test]
    fn puts_a_display_back_where_it_was() {
        let folder = Folder::new("back");
        let fake = Fake::new();
        settled(&fake, "DP-1", (0, 0));
        let mut first = keeper(&fake, &folder.0);
        first.add(None).unwrap();
        // As a person arranges them in Settings: ours on the left, turned,
        // scaled, and the primary one.
        let arrange = |fake: &Fake, ours: &str| {
            fake.arrange(|one| {
                one.primary = one.connector == ours;
                if one.primary {
                    (one.mode, one.scale) = (mode(2560, 1440, 120), 2.0);
                    (one.transform, one.place) = (1, (0, 40));
                } else {
                    one.place = (720, 0);
                }
            });
            fake.state().monitors.clone()
        };
        let as_set = arrange(&fake, "Meta-0");
        hear(&mut first);
        let same = |what: &str| {
            let now = fake.state().monitors.clone();
            for (one, was) in now.iter().zip(&as_set) {
                let of = |one: &FakeMonitor| (one.mode, one.place, one.scale, one.transform);
                assert_eq!(of(one), of(was), "{what}");
                assert_eq!((one.primary, one.color), (was.primary, was.color), "{what}");
            }
        };
        // Another comes and goes, and it itself.
        first.add(None).unwrap();
        first.remove(2).unwrap();
        same("another went");
        let entries = first.entries();
        assert_eq!(entries[0].mode, mode(2560, 1440, 120));
        first.remove(1).unwrap();
        assert!(fake.monitor("DP-1").unwrap().primary);
        assert_eq!(first.add(None), Ok(1));
        same("added again");
        // And at the next sign-in, by what was kept.
        drop(first);
        let late = Instant::now() + Duration::from_secs(5);
        while fake.state().monitors.len() > 1 {
            assert!(Instant::now() < late, "ours outlived us");
        }
        let mut second = keeper(&fake, &folder.0);
        second.restore(&entries);
        same("brought back");
        assert_eq!(second.entries(), entries);
    }

    #[test]
    fn remembers_a_monitor_that_was_away() {
        let folder = Folder::new("away");
        let fake = Fake::new();
        let mut keeper = keeper(&fake, &folder.0);
        keeper.add(None).unwrap();
        fake.plug("DP-2");
        hear(&mut keeper);
        fake.arrange(|one| {
            if one.connector == "DP-2" {
                (one.mode, one.transform) = (mode(1920, 1080, 60), 1);
            }
        });
        let was = fake.monitor("DP-2").unwrap();
        hear(&mut keeper);
        fake.unplug("DP-2");
        hear(&mut keeper);
        fake.plug("DP-2");
        hear(&mut keeper);
        let now = fake.monitor("DP-2").unwrap();
        assert_eq!((now.mode, now.transform), (was.mode, was.transform));
        assert_eq!(now.place, was.place);
        // One of ours that a person turned off is on again once it's asked for.
        fake.arrange(|one| match one.connector.as_str() {
            "Meta-0" => one.on = false,
            "DP-2" => one.place = (2560, 0),
            _ => {}
        });
        hear(&mut keeper);
        keeper.remove(1).unwrap();
        assert_eq!(keeper.add(None), Ok(1));
        assert!(fake.monitor("Meta-0").unwrap().on);
    }

    #[test]
    fn leaves_a_gnome_that_takes_nothing_as_it_is() {
        let folder = Folder::new("stubborn");
        let fake = Fake::new();
        settled(&fake, "DP-1", (0, 0));
        let mut keeper = keeper(&fake, &folder.0);
        keeper.add(None).unwrap();
        keeper.remove(1).unwrap();
        fake.state().stubborn = true;
        let applied = fake.state().applied;
        assert_eq!(keeper.add(None), Ok(1), "it's there all the same");
        assert_eq!(fake.state().applied, applied + TRIES);
        hear(&mut keeper);
        assert_eq!(fake.state().applied, applied + TRIES, "once is enough");
        // What was before is still known, once it takes something again.
        keeper.remove(1).unwrap();
        fake.state().stubborn = false;
        settled(&fake, "DP-1", (0, 0));
        keeper.add(None).unwrap();
        assert_eq!(fake.monitor("DP-1").unwrap().mode, mode(2560, 1440, 144));
    }

    /// While the screen is locked there is none, and none can be added.
    #[test]
    fn brings_displays_back_when_the_screen_is_unlocked() {
        let folder = Folder::new("locked");
        let fake = Fake::new();
        settled(&fake, "DP-1", (0, 0));
        let mut keeper = keeper(&fake, &folder.0);
        keeper.add(None).unwrap();
        keeper.add(None).unwrap();
        keeper.set_mode(2, mode(1280, 720, 60)).unwrap();
        keeper.make_primary(2).unwrap();
        let (monitors, entries) = (fake.state().monitors.clone(), keeper.entries());
        let same = || {
            let now = fake.state().monitors.clone();
            for (one, was) in now.iter().zip(&monitors) {
                let of = |one: &FakeMonitor| (one.mode, one.place, one.primary, one.color);
                assert_eq!(of(one), of(was));
            }
            now.len()
        };
        let mut now = Instant::now();
        let mut look = |keeper: &mut Keeper, after: u64| {
            hear(keeper);
            now += Duration::from_secs(after);
            keeper.tend(false, now, SystemTime::now());
        };

        fake.lock();
        look(&mut keeper, 0);
        assert_eq!(fake.state().monitors.len(), 1);
        assert_eq!(keeper.entries(), entries, "they are to come back");
        let refused = keeper.add(None);
        assert!(matches!(&refused, Err(Error::Failed(why)) if why.contains("locked")));
        look(&mut keeper, 60);
        assert_eq!(fake.state().monitors.len(), 1, "not yet");
        fake.unlock();
        look(&mut keeper, 0);
        assert_eq!(same(), 3);
        assert_eq!(keeper.entries(), entries);

        // All of it before it was heard.
        fake.lock();
        fake.unlock();
        look(&mut keeper, 0);
        assert_eq!(same(), 3);
        // One that was removed meanwhile stays away.
        fake.lock();
        look(&mut keeper, 0);
        keeper.remove(1).unwrap();
        fake.unlock();
        look(&mut keeper, 0);
        assert_eq!(keeper.entries(), entries[1..]);
    }

    #[test]
    fn takes_the_button_that_stops_sharing_for_a_removal() {
        let folder = Folder::new("stopped");
        let fake = Fake::new();
        let main = settled(&fake, "DP-1", (0, 0));
        let mut keeper = keeper(&fake, &folder.0);
        keeper.add(None).unwrap();
        keeper.add(None).unwrap();
        fake.stop_sharing();
        hear(&mut keeper);
        assert!(keeper.is_empty());
        assert_eq!(fake.monitor("DP-1").unwrap().mode, main.mode);
        keeper.tend(false, Instant::now(), SystemTime::now());
        assert_eq!(fake.state().monitors.len(), 1);
        assert_eq!(keeper.add(None), Ok(1), "which is no reason to refuse one");
    }

    #[test]
    fn says_what_it_cannot() {
        let fake = Fake::new();
        let folder = Folder::new("cannot");
        let mut keeper = keeper(&fake, &folder.0);
        keeper.add(None).unwrap();
        assert_eq!(
            keeper.set_mode(1, mode(10, 10, 60)),
            Err(Error::ModeRefused)
        );
        let gone = Err(Error::NotFound(2));
        assert_eq!(keeper.turn(2, Orientation::Portrait), gone);
        assert_eq!(keeper.make_primary(2), gone);
    }
}

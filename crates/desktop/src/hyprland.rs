//! Hyprland's displays. It keeps them until it's told to remove them, whether
//! the `vdd` that added them runs or not, but not how they were set: that is
//! kept here. So a `vdd` takes over the ones that are there.

mod kept;

use std::collections::BTreeSet;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;

use log::warn;
use vdd_core::{DriverKind, Mode, Orientation, VirtualDisplay};
use vdd_hyprland::{Change, Hyprland, Output, Scale};
use vdd_session::{Fault, Picture};

use self::kept::Kept;
use crate::compositor::{Compositor, Event};
use crate::{Offer, Scales, modes, number_of, own_name};

/// The scale Hyprland gives an output of no size in millimetres, where the
/// person's configuration leaves it to Hyprland.
const AUTO: Scale = Scale::DOUBLE;

#[derive(Debug)]
pub(crate) struct Hypr {
    hyprland: Hyprland,
    /// The displays that are kept here, by number.
    held: BTreeSet<u32>,
    kept: Kept,
}

impl Hypr {
    /// `folder` has what was kept of them.
    pub fn over(hyprland: Hyprland, folder: Option<PathBuf>) -> Self {
        Self {
            hyprland,
            held: BTreeSet::new(),
            kept: Kept::read(folder),
        }
    }

    fn output(&self, number: u32) -> Option<&Output> {
        self.hyprland.output(&own_name(number))
    }

    /// Set a display that is new here to `mode`, else to the one it had. What
    /// a person set once is set again. The rest is as the rules in their
    /// configuration have it, but for a scale that they leave to Hyprland.
    fn fit_out(&mut self, number: u32, mode: Option<Mode>) -> Result<(), Fault> {
        let name = own_name(number);
        let kept = self.kept.of(number);
        let found = self.output(number).and_then(Output::mode);
        let found = found.filter(|mode| modes::valid(*mode));
        let mode = mode.or(kept.mode).or(found).unwrap_or(modes::FIRST);
        // One that another vdd left at 1 is to stay so, too.
        let now = self.hyprland.scale(&name);
        let plain = now.is_none_or(|scale| scale == AUTO || scale == Scale::PLAIN);
        let set = kept.scale.map(|scale| scale.fitting(mode));
        let change = Change {
            mode: Some(mode),
            scale: set.or(plain.then_some(Scale::PLAIN)),
            orientation: kept.orientation,
        };
        self.hyprland.set(&name, change)
    }
}

impl Compositor for Hypr {
    fn driver(&self) -> DriverKind {
        DriverKind::Hyprland
    }

    fn version(&self) -> Option<String> {
        Some(self.hyprland.version().to_string())
    }

    /// Any program can tell ours by their names.
    fn displays(&mut self) -> Result<Option<Vec<VirtualDisplay>>, Fault> {
        let numbers = self.lasting().into_iter();
        let displays = numbers.map(|number| display(number, self.output(number)));
        Ok(Some(displays.collect()))
    }

    fn lasting(&self) -> Vec<u32> {
        let mut numbers: Vec<_> = self.hyprland.names().filter_map(number_of).collect();
        numbers.sort_unstable();
        numbers
    }

    /// Hyprland takes any mode.
    fn offer(&self, output: &str) -> Option<Offer> {
        let mode = self.hyprland.output(output)?.mode();
        let offer = Offer::new(modes::offered(mode), None);
        let now = self.hyprland.scale(output)?;
        let scales = Scales::new(now, mode.unwrap_or(modes::FIRST));
        Some(Offer {
            scales: Some(scales),
            ..offer
        })
    }

    fn capture(&mut self, _: &str) -> Result<Picture, Fault> {
        Err(Fault::Refused("There are no pictures here yet.".into()))
    }

    fn may_add(&self) -> bool {
        true
    }

    fn has(&self, number: u32) -> bool {
        self.hyprland.has(&own_name(number))
    }

    fn holds(&self, number: u32) -> bool {
        self.held.contains(&number)
    }

    fn mode(&self, number: u32) -> Option<Mode> {
        self.output(number)?.mode()
    }

    fn others(&self, but: Option<u32>) -> usize {
        let but = but.map(own_name);
        let is_other = |output: &&Output| Some(&output.name) != but.as_ref();
        self.hyprland.outputs().filter(is_other).count()
    }

    /// One that is there already is taken over.
    fn add(&mut self, number: u32, _: &str, mode: Option<Mode>) -> Result<(), Fault> {
        if !self.has(number) {
            self.hyprland.add(&own_name(number))?;
        }
        self.held.insert(number);
        match self.fit_out(number, mode) {
            // The display is there: that it isn't as it's to be is no reason
            // to lose it.
            Err(Fault::Refused(why)) => {
                warn!("Display {number} is not as it was: {why}");
                Ok(())
            }
            fitted => fitted,
        }
    }

    fn remove(&mut self, number: u32) -> Result<(), Fault> {
        self.remove_all(&[number])
    }

    fn remove_all(&mut self, numbers: &[u32]) -> Result<(), Fault> {
        self.held.retain(|number| !numbers.contains(number));
        let names: Vec<_> = numbers.iter().map(|number| own_name(*number)).collect();
        self.hyprland.remove(&names)
    }

    /// Setting its mode did that.
    fn turn_on(&mut self, _: u32) -> Result<(), Fault> {
        Ok(())
    }

    fn set_mode(&mut self, number: u32, mode: Mode) -> Result<bool, Fault> {
        let wanted = Change {
            mode: Some(mode),
            ..Change::default()
        };
        // The scale that was asked for may fit this mode where it didn't fit
        // the one before, and the other way round.
        let scale = self.kept.of(number).scale;
        let scale = scale.map(|scale| scale.fitting(mode));
        let whole = Change { scale, ..wanted };
        self.hyprland.set(&own_name(number), whole)?;
        self.kept.note(number, wanted);
        Ok(true)
    }

    fn set_scale(&mut self, number: u32, scale: Scale) -> Result<Scale, Fault> {
        let mode = self.mode(number).unwrap_or(modes::FIRST);
        let of = |scale| Change {
            scale: Some(scale),
            ..Change::default()
        };
        let fitting = scale.fitting(mode);
        self.hyprland.set(&own_name(number), of(fitting))?;
        self.kept.note(number, of(scale));
        Ok(fitting)
    }

    fn turn(&mut self, number: u32, to: Orientation) -> Result<(), Fault> {
        let turned = Change {
            orientation: Some(to),
            ..Change::default()
        };
        self.hyprland.set(&own_name(number), turned)?;
        self.kept.note(number, turned);
        Ok(())
    }

    fn make_primary(&mut self, _: u32) -> Result<(), Fault> {
        Err(Fault::Refused("Hyprland has no primary monitor.".into()))
    }

    fn refresh(&mut self) -> Result<(), Fault> {
        self.hyprland.refresh()
    }

    fn read(&mut self) -> Result<(), Fault> {
        self.hyprland.read()
    }

    fn catch_up(&mut self) -> Result<(), Fault> {
        self.hyprland.catch_up()
    }

    fn take_events(&mut self) -> Vec<Event> {
        if !self.hyprland.take_changed() {
            return Vec::new();
        }
        // One that is gone and wasn't removed here: a person can do that too,
        // with `hyprctl`.
        let hyprland = &self.hyprland;
        let gone = self
            .held
            .extract_if(.., |number| !hyprland.has(&own_name(*number)));
        let ended = gone.map(Event::Ended);
        std::iter::once(Event::Changed).chain(ended).collect()
    }
}

impl AsFd for Hypr {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.hyprland.as_fd()
    }
}

/// A display, and the output it has where it's on. Its name is all that
/// Hyprland shows of it.
fn display(number: u32, output: Option<&Output>) -> VirtualDisplay {
    let name = own_name(number);
    VirtualDisplay {
        driver: DriverKind::Hyprland,
        index: number,
        device_name: name.clone(),
        number,
        monitor_id: name.clone(),
        active: output.is_some(),
        primary: false,
        mode: output.and_then(Output::mode),
        orientation: output.map(|output| output.orientation).unwrap_or_default(),
        hdr: None,
        restore: None,
        monitor_name: Some(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant, SystemTime};

    use vdd_core::Error;
    use vdd_hyprland::fake::{Fake, FakeOutput, Rule, V0_53, V0_57};

    use crate::keeper::{Keeper, Pace};
    use crate::record::Entry;

    const ONE: &str = "ParsecDisplay-1";
    const TWO: &str = "ParsecDisplay-2";

    /// A folder that is gone after the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("pd-hypr-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }

        fn keeper(&self, fake: &Fake) -> Keeper {
            let hypr = Hypr::over(fake.connect(), Some(self.0.clone()));
            Keeper::new(Box::new(hypr), Pace::USUAL)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz }
    }

    /// Its size, its rate, its scale and its turn.
    fn how(output: Option<FakeOutput>) -> (u32, u32, u32, f64, u32) {
        let output = output.unwrap();
        let ((width, height), rate) = output.mode;
        (width, height, rate / 1000, output.scale, output.transform)
    }

    #[test]
    fn starts_a_display_at_its_plain_size() {
        for version in [V0_53, V0_57] {
            let (fake, folder) = (Fake::new(version), Folder::new("plain"));
            let mut keeper = folder.keeper(&fake);
            assert_eq!(keeper.add(None), Ok(1));
            assert_eq!(how(fake.output(ONE)), (1920, 1080, 60, 1.0, 0));
            // And it stays so, whatever the configuration says of all others.
            fake.reload();
            assert_eq!(how(fake.output(ONE)), (1920, 1080, 60, 1.0, 0));
            let display = &keeper.displays().unwrap()[0];
            assert_eq!(display.device_name, ONE);
            assert!(display.active && !display.primary);
            assert!(matches!(keeper.make_primary(1), Err(Error::Failed(_))));
        }
    }

    #[test]
    fn heeds_a_rule_for_its_display() {
        let (fake, folder) = (Fake::new(V0_57), Folder::new("rule"));
        let rule = Rule {
            mode: Some(((2560, 1440), 75_000)),
            scale: Some(1.25),
            transform: Some(3),
            off: false,
        };
        fake.state().rules.insert(ONE.into(), rule);
        let mut keeper = folder.keeper(&fake);
        keeper.add(None).unwrap();
        assert_eq!(how(fake.output(ONE)), (2560, 1440, 75, 1.25, 3));
        // But for what was set.
        keeper.set_mode(1, mode(1280, 720, 60)).unwrap();
        assert_eq!(how(fake.output(ONE)), (1280, 720, 60, 1.25, 3));
        keeper.turn(1, Orientation::Landscape).unwrap();
        assert_eq!(how(fake.output(ONE)), (1280, 720, 60, 1.25, 0));
    }

    #[test]
    fn scales_a_display_as_its_size_allows() {
        let (fake, folder) = (Fake::new(V0_57), Folder::new("scale"));
        let mut keeper = folder.keeper(&fake);
        keeper.add(None).unwrap();
        let scale = |factor| Scale::new(factor).unwrap();
        assert_eq!(keeper.set_scale(1, scale(1.5)), Ok(scale(1.5)));
        assert_eq!(how(fake.output(ONE)), (1920, 1080, 60, 1.5, 0));
        // At another size it's the nearest that fits, and then again itself.
        keeper.set_mode(1, mode(2560, 1440, 60)).unwrap();
        assert_eq!(how(fake.output(ONE)), (2560, 1440, 60, 1.6, 0));
        keeper.set_mode(1, mode(3840, 2160, 60)).unwrap();
        assert_eq!(how(fake.output(ONE)), (3840, 2160, 60, 1.5, 0));
        assert_eq!(keeper.set_scale(1, scale(1.45)), Ok(scale(1.5)));
        // It lasts, and what makes no sense is refused.
        keeper.remove(1).unwrap();
        keeper.add(None).unwrap();
        assert_eq!(how(fake.output(ONE)), (3840, 2160, 60, 1.5, 0));
        assert!(matches!(
            keeper.set_scale(1, scale(9.0)),
            Err(Error::Failed(_))
        ));
        assert_eq!(keeper.set_scale(2, scale(1.0)), Err(Error::NotFound(2)));
    }

    #[test]
    fn brings_a_display_back_as_it_was() {
        let folder = Folder::new("back");
        let fake = Fake::new(V0_57);
        let mut keeper = folder.keeper(&fake);
        keeper.add(None).unwrap();
        keeper.set_mode(1, mode(1284, 2778, 120)).unwrap();
        keeper.turn(1, Orientation::PortraitFlipped).unwrap();
        let entries = keeper.entries();
        let expected = (1284, 2778, 120, 1.0, 3);
        keeper.remove(1).unwrap();
        assert!(fake.output(ONE).is_none());
        keeper.add(None).unwrap();
        assert_eq!(how(fake.output(ONE)), expected);
        // Also at the next sign-in.
        let fake = Fake::new(V0_57);
        let mut keeper = folder.keeper(&fake);
        keeper.restore(&entries);
        assert_eq!(how(fake.output(ONE)), expected);
        assert_eq!(keeper.entries(), entries);
    }

    #[test]
    fn takes_over_what_another_left() {
        let (fake, folder) = (Fake::new(V0_57), Folder::new("left"));
        let mut first = folder.keeper(&fake);
        first.add(None).unwrap();
        first.add(None).unwrap();
        first.set_mode(2, mode(2560, 1600, 120)).unwrap();
        let mut entries = first.entries();
        drop(first);
        // With nobody to hold them so, they go back to what the rules say.
        soon("it hears", || {
            fake.reload();
            fake.output(TWO).unwrap().scale == 2.0
        });
        let there = fake.output(TWO).unwrap().number;

        // One that wasn't recorded is kept too, as it is.
        entries.remove(0);
        let mut second = folder.keeper(&fake);
        second.take_over(&entries, false);
        assert_eq!(fake.output(TWO).unwrap().number, there, "the same one");
        assert_eq!(how(fake.output(TWO)), (2560, 1600, 120, 1.0, 0));
        assert_eq!(how(fake.output(ONE)), (1920, 1080, 60, 1.0, 0));
        let kept: Vec<_> = second.entries().iter().map(|one| one.number).collect();
        assert_eq!(kept, [1, 2]);
        // What is restored needs no taking over.
        let mut third = folder.keeper(&fake);
        third.restore(&second.entries());
        third.take_over(&second.entries(), false);
        assert_eq!(fake.state().outputs.len(), 3);
        third.remove_all().unwrap();
        assert_eq!(fake.state().outputs.len(), 1, "the monitor");
    }

    #[test]
    fn has_a_fallback_display_while_there_is_no_other() {
        let (fake, folder) = (Fake::new(V0_57), Folder::new("fallback"));
        fake.unplug("DP-1");
        // Hyprland's own stand-in is no monitor.
        fake.plug("FALLBACK");
        let mut keeper = folder.keeper(&fake);
        let (start, clock) = (Instant::now(), SystemTime::now());
        keeper.tend(true, start, clock);
        assert!(fake.output(ONE).is_none(), "gone for a moment, maybe");
        keeper.tend(true, start + Pace::USUAL.alone, clock);
        assert!(fake.output(ONE).is_some());
        assert_eq!(keeper.entries(), []);

        // It is one still to a vdd that finds it there.
        let mut next = folder.keeper(&fake);
        next.take_over(&[], true);
        assert_eq!(next.entries(), []);
        fake.plug("DP-1");
        soon("the monitor", || {
            next.read();
            next.tend(true, Instant::now(), SystemTime::now());
            fake.output(ONE).is_none()
        });
    }

    #[test]
    fn hears_of_a_display_that_a_person_removed() {
        let (fake, folder) = (Fake::new(V0_57), Folder::new("removed"));
        let mut keeper = folder.keeper(&fake);
        keeper.add(None).unwrap();
        keeper.add(None).unwrap();
        fake.unplug(ONE);
        let two = Entry {
            number: 2,
            mode: modes::FIRST,
            name: None,
        };
        soon("it hears", || {
            keeper.read();
            keeper.entries() == [two.clone()]
        });
        assert_eq!(keeper.remove(1), Err(Error::NotFound(1)));
        assert_eq!(keeper.add(None), Ok(1));
    }

    /// Wait for what the made-up Hyprland does in its own time.
    fn soon(what: &str, mut is: impl FnMut() -> bool) {
        let late = Instant::now() + Duration::from_secs(5);
        while !is() {
            assert!(Instant::now() < late, "{what}: never");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

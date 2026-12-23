//! KDE Plasma's displays. KWin keeps what it knows of each by its name: its
//! mode, its place, and whether it's on.

use std::collections::BTreeMap;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use log::warn;
use vdd_core::{DriverKind, Mode, Orientation, VirtualDisplay};
use vdd_kwin::{KWin, ONLY_RATE, Output, output_name};
use vdd_session::bus::{Bus, In, Out, Peer};
use vdd_session::{Fault, Picture, folders};

use crate::compositor::{Compositor, Event};
use crate::record::{self, Entry};
use crate::{MOST, Offer, modes, shown_name};

/// How long KWin may take to say its version.
const WITHIN: Duration = Duration::from_secs(5);

/// The name a display has for KWin, after its `Virtual-`: what KWin keeps its
/// mode and its place by, so it's never to change.
fn own_name(number: u32) -> String {
    format!("ParsecDisplay-{number}")
}

/// The number of the display of ours that KWin calls `output`.
fn number_of(output: &str) -> Option<u32> {
    let number = output
        .strip_prefix("Virtual-ParsecDisplay-")?
        .parse()
        .ok()?;
    // One of ours is written one way.
    ((1..=MOST).contains(&number) && output_name(&own_name(number)) == output).then_some(number)
}

#[derive(Debug)]
pub(crate) struct Kde {
    kwin: KWin,
    /// What removes each display of ours, by number, and when it was added.
    streams: BTreeMap<u32, (u32, Instant)>,
    /// See [`crate::keeper::Pace::seen`].
    seen: Duration,
}

impl Kde {
    pub fn over(kwin: KWin, seen: Duration) -> Self {
        Self {
            kwin,
            streams: BTreeMap::new(),
            seen,
        }
    }

    fn output(&self, number: u32) -> Option<&Output> {
        self.kwin.output(&output_name(&own_name(number)))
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
}

impl Compositor for Kde {
    fn driver(&self) -> DriverKind {
        DriverKind::Kwin
    }

    fn version(&self) -> Option<String> {
        version()
    }

    /// Any program can tell ours by their names.
    fn displays(&mut self) -> Result<Option<Vec<VirtualDisplay>>, Fault> {
        let recorded = folders::state().map(|folder| record::read(&folder));
        let recorded = recorded.unwrap_or_default();
        let outputs = self.kwin.outputs().filter_map(|output| {
            let number = number_of(&output.name)?;
            let primary = self.kwin.primary() == Some(&output.name);
            let name = name_of(number, &output.shown, &recorded);
            Some(display(number, output, primary, name))
        });
        let mut displays: Vec<_> = outputs.collect();
        displays.sort_by_key(|display| display.index);
        Ok(Some(displays))
    }

    fn offer(&self, output: &str) -> Option<Offer> {
        let output = self.kwin.output(output)?;
        let takes_modes = output.takes_modes();
        let modes = if takes_modes {
            output.modes().collect()
        } else {
            let mut modes = modes::offered(output.mode());
            modes.retain(|mode| mode.hz == ONLY_RATE);
            modes
        };
        Some(Offer::new(modes, (!takes_modes).then_some(ONLY_RATE)))
    }

    fn capture(&mut self, output: &str) -> Result<Picture, Fault> {
        vdd_kwin::capture(output).map_err(|fault| Fault::Refused(fault.to_string()))
    }

    fn may_add(&self) -> bool {
        self.kwin.may_add()
    }

    fn has(&self, number: u32) -> bool {
        self.output(number).is_some()
    }

    fn holds(&self, number: u32) -> bool {
        self.streams.contains_key(&number)
    }

    fn mode(&self, number: u32) -> Option<Mode> {
        self.output(number)?.mode()
    }

    fn others(&self, but: Option<u32>) -> usize {
        let but = but.map(|number| output_name(&own_name(number)));
        let is_other = |output: &&Output| Some(&output.name) != but.as_ref();
        self.kwin.outputs().filter(is_other).count()
    }

    fn add(&mut self, number: u32, shown: &str, mode: Option<Mode>) -> Result<(), Fault> {
        let own = own_name(number);
        let first = mode.unwrap_or(modes::FIRST);
        let stream = self.kwin.add(&own, shown, (first.width, first.height))?;
        self.streams.insert(number, (stream, Instant::now()));
        match self.fit_out(&output_name(&own), mode) {
            // The display is there: that its modes aren't is no reason to lose
            // it.
            Err(Fault::Refused(why)) => {
                warn!("Display {number} has not all its modes: {why}");
                Ok(())
            }
            fitted => fitted,
        }
    }

    fn remove(&mut self, number: u32) -> Result<(), Fault> {
        // KWin hangs up on whoever tells it twice.
        let Some((stream, since)) = self.streams.remove(&number) else {
            return Ok(());
        };
        // A KWin that takes modes for it is newer than that fault.
        if self.output(number).is_some_and(|o| !o.takes_modes()) {
            std::thread::sleep(self.seen.saturating_sub(since.elapsed()));
        }
        self.kwin.remove(&own_name(number), stream)
    }

    fn turn_on(&mut self, number: u32) -> Result<(), Fault> {
        if self.output(number).is_some_and(|output| !output.enabled) {
            self.kwin.enable(&output_name(&own_name(number)))?;
        }
        Ok(())
    }

    /// Where KWin takes no modes for a display, a new size takes a new one,
    /// and there is one rate.
    fn set_mode(&mut self, number: u32, mode: Mode) -> Result<bool, Fault> {
        let name = output_name(&own_name(number));
        let output = self.kwin.output(&name);
        if output.is_some_and(|output| !output.takes_modes()) {
            if mode.hz != ONLY_RATE {
                return Err(Fault::Refused(format!(
                    "KWin shows virtual displays at {ONLY_RATE} Hz alone before Plasma 6.6.1."
                )));
            }
            return Ok(output.and_then(Output::mode) == Some(mode));
        }
        // Offered first where it isn't yet.
        if !output.is_some_and(|output| output.modes().any(|m| m == mode)) {
            let now = output.and_then(Output::mode);
            let offered = modes::offered([mode].into_iter().chain(now));
            self.kwin.offer(&name, &offered)?;
        }
        self.kwin.set_mode(&name, mode)?;
        Ok(true)
    }

    fn turn(&mut self, number: u32, to: Orientation) -> Result<(), Fault> {
        self.kwin.turn(&output_name(&own_name(number)), to)
    }

    fn make_primary(&mut self, number: u32) -> Result<(), Fault> {
        self.kwin.make_primary(&output_name(&own_name(number)))
    }

    fn refresh(&mut self) -> Result<(), Fault> {
        self.kwin.refresh()
    }

    fn read(&mut self) -> Result<(), Fault> {
        self.kwin.read()
    }

    fn catch_up(&mut self) -> Result<(), Fault> {
        self.kwin.catch_up()
    }

    fn take_events(&mut self) -> Vec<Event> {
        let changed = self.kwin.take_changed();
        changed.then_some(Event::Changed).into_iter().collect()
    }
}

impl AsFd for Kde {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.kwin.as_fd()
    }
}

/// The name display `number` shows: KWin's word, or what is recorded where it
/// has none, as without a screen and from Plasma 6.9.
fn name_of(number: u32, shown: &str, recorded: &[Entry]) -> String {
    if !shown.is_empty() {
        return shown.to_string();
    }
    let entry = recorded.iter().find(|entry| entry.number == number);
    let given = entry.and_then(|entry| entry.name.clone());
    given.unwrap_or_else(|| shown_name(number))
}

fn display(number: u32, output: &Output, primary: bool, name: String) -> VirtualDisplay {
    VirtualDisplay {
        driver: DriverKind::Kwin,
        index: number,
        device_name: output.name.clone(),
        number,
        monitor_id: output.name.clone(),
        active: output.enabled,
        primary,
        mode: output.mode(),
        orientation: output.orientation,
        hdr: None,
        restore: None,
        monitor_name: Some(name),
    }
}

/// KWin's version, as it says on the bus.
fn version() -> Option<String> {
    const KWIN: Peer<'static> = Peer {
        name: "org.kde.KWin",
        path: "/KWin",
        interface: "org.kde.KWin",
    };
    let mut bus = Bus::open().ok()?;
    let about = bus
        .call(KWIN, "supportInformation", &Out::default(), WITHIN)
        .ok()?;
    let about = In::new(&about).string()?;
    let line = |line: &str| line.strip_prefix("KWin version: ").map(str::to_string);
    about.lines().find_map(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_display_kwin_has_no_name_for() {
        let named = |number, name: Option<&str>| Entry {
            number,
            mode: modes::FIRST,
            name: name.map(str::to_string),
        };
        let recorded = [named(1, Some("Living room")), named(2, None)];
        assert_eq!(name_of(1, "Desk", &recorded), "Desk");
        assert_eq!(name_of(1, "", &recorded), "Living room");
        assert_eq!(name_of(2, "", &recorded), "ParsecDisplay 2");
        assert_eq!(name_of(3, "", &recorded), "ParsecDisplay 3");
    }

    #[test]
    fn tells_its_displays_from_others() {
        assert_eq!(number_of("Virtual-ParsecDisplay-1"), Some(1));
        assert_eq!(number_of("Virtual-ParsecDisplay-16"), Some(16));
        // A virtual machine's own monitor among them.
        for other in [
            "Virtual-1",
            "DP-1",
            "Virtual-ParsecDisplay-",
            "Virtual-ParsecDisplay-0",
        ] {
            assert_eq!(number_of(other), None, "{other}");
        }
        assert_eq!(number_of("Virtual-ParsecDisplay-01"), None);
        assert_eq!(number_of("Virtual-ParsecDisplay-17"), None);
    }
}

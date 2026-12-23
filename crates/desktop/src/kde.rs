//! KDE Plasma's displays. KWin keeps what it knows of each by its name: its
//! mode, its place, and whether it's on.

use std::collections::BTreeMap;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use log::warn;
use vdd_core::Mode;
use vdd_kwin::{KWin, ONLY_RATE, Output, output_name};
use vdd_session::Fault;

use crate::compositor::Compositor;
use crate::{MOST, modes};

/// The name a display has for KWin, after its `Virtual-`: what KWin keeps its
/// mode and its place by, so it's never to change.
fn own_name(number: u32) -> String {
    format!("ParsecDisplay-{number}")
}

/// The number of the display of ours that KWin calls `output`.
pub(crate) fn number_of(output: &str) -> Option<u32> {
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
    fn may_add(&self) -> bool {
        self.kwin.may_add()
    }

    fn has(&self, number: u32) -> bool {
        self.output(number).is_some()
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

    fn refresh(&mut self) -> Result<(), Fault> {
        self.kwin.refresh()
    }

    fn read(&mut self) -> Result<(), Fault> {
        self.kwin.read()
    }

    fn catch_up(&mut self) -> Result<(), Fault> {
        self.kwin.catch_up()
    }

    fn take_changed(&mut self) -> bool {
        self.kwin.take_changed()
    }
}

impl AsFd for Kde {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.kwin.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

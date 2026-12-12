//! lowlat-idd's fallback display, which the app runs after sign-in where
//! lowlat-idd takes new displays: a display while no monitor of any kind is
//! connected, removed once one is, as the service runs Parsec VDD's. It's
//! bound to the app, so it goes with the app and never comes back by itself
//! when the machine starts: a machine that needs a display before sign-in
//! keeps one in lowlat-idd's own settings.

use std::time::{Duration, Instant, SystemTime};

use log::{info, warn};
use vdd_core::display;
use vdd_lowlat::Bound;

/// No fallback display this soon after the app starts or the machine wakes:
/// monitors take a moment to show up.
const GRACE: Duration = Duration::from_secs(10);
/// A longer gap than this between looks means the machine slept.
const SLEPT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    Keep,
    Add,
    Remove,
}

/// What to do: add only when it's wanted, the grace is over and no monitor
/// of any kind is there; remove once another is there or it's not wanted.
/// `present` counts every present monitor, the fallback among them.
fn plan(wanted: bool, have: bool, present: usize, grace_over: bool) -> Plan {
    if have {
        let others = present.saturating_sub(1);
        if !wanted || others > 0 {
            Plan::Remove
        } else {
            Plan::Keep
        }
    } else if wanted && present == 0 && grace_over {
        Plan::Add
    } else {
        Plan::Keep
    }
}

pub struct Fallback {
    display: Option<Bound>,
    grace_until: Instant,
    last_look: SystemTime,
    /// The last failure told, so a lasting one is told once.
    told: Option<String>,
}

impl Default for Fallback {
    fn default() -> Self {
        Self {
            display: None,
            grace_until: Instant::now() + GRACE,
            last_look: SystemTime::now(),
            told: None,
        }
    }
}

impl Fallback {
    /// Look at the monitors and add or remove the fallback display; `wanted`
    /// when the fallback setting is on and lowlat-idd takes new displays.
    pub fn check(&mut self, wanted: bool) {
        let now = SystemTime::now();
        if now
            .duration_since(self.last_look)
            .is_ok_and(|gap| gap > SLEPT)
        {
            // Woken: give the monitors their moment again.
            self.grace_until = Instant::now() + GRACE;
        }
        self.last_look = now;
        if !wanted && self.display.is_none() {
            return;
        }
        let present = display::present_monitors().len();
        let grace_over = Instant::now() >= self.grace_until;
        match plan(wanted, self.display.is_some(), present, grace_over) {
            Plan::Keep => {}
            Plan::Add => match Bound::plug() {
                Ok(display) => {
                    info!(
                        "No display is connected: added lowlat-idd's fallback display {}",
                        display.slot()
                    );
                    self.display = Some(display);
                    self.told = None;
                }
                Err(error) => self.tell(format!(
                    "Adding lowlat-idd's fallback display failed ({error})"
                )),
            },
            Plan::Remove => self.stop(),
        }
    }

    /// Remove the fallback display, if there is one.
    pub fn stop(&mut self) {
        let Some(display) = self.display.take() else {
            return;
        };
        let slot = display.slot();
        match display.unplug() {
            Ok(()) => info!("Removed lowlat-idd's fallback display {slot}"),
            // Its handle closed with it: the driver unplugs it all the same.
            Err(error) => warn!("Removing lowlat-idd's fallback display {slot} failed ({error})"),
        }
    }

    fn tell(&mut self, text: String) {
        if self.told.as_ref() != Some(&text) {
            warn!("{text}");
            self.told = Some(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Plan, plan};

    #[test]
    fn adds_only_with_nothing_there() {
        assert_eq!(plan(true, false, 0, true), Plan::Add);
        assert_eq!(plan(true, false, 0, false), Plan::Keep);
        assert_eq!(plan(true, false, 1, true), Plan::Keep);
        assert_eq!(plan(false, false, 0, true), Plan::Keep);
    }

    #[test]
    fn removes_once_another_comes_or_it_is_off() {
        // Its own monitor alone, or not shown yet.
        assert_eq!(plan(true, true, 1, true), Plan::Keep);
        assert_eq!(plan(true, true, 0, true), Plan::Keep);
        assert_eq!(plan(true, true, 2, true), Plan::Remove);
        assert_eq!(plan(false, true, 1, true), Plan::Remove);
    }
}

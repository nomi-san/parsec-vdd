//! Removing one virtual display, the others staying as they are.
//!
//! Windows arranges the monitors that are left as it last saw just those, so
//! the others can change with a removal: to another mode, off, or no longer
//! the primary one. Seen on Windows 10 1809: with the middle one of three gone,
//! 1280x720 and 2560x1440 both went to the 1920x1080 they once had as a pair.
//! The virtual displays are put back. **The real monitors are Windows' to
//! arrange**: how they are without the display is the person's own setup, such
//! as a monitor that is off only beside it.

use std::time::Duration;

use log::{info, warn};
use parsec_vdd::INDEX_BASE;

use crate::driver::{Driver, Error, VirtualDisplay};
use crate::mode::{Mode, Orientation};
use crate::{display, topology};

/// How long a removed display may take to go.
const GOING: Duration = Duration::from_secs(3);

/// Remove `driver`'s display at `index`. `drivers` are all there are, as the
/// others may be another one's.
pub fn remove(driver: &dyn Driver, index: u32, drivers: &[Box<dyn Driver>]) -> Result<(), Error> {
    let staying: Vec<VirtualDisplay> = if topology::may_arrange() {
        drivers
            .iter()
            .flat_map(|driver| driver.displays().unwrap_or_default())
            .filter(|display| display.active)
            .filter(|display| display.driver != driver.kind() || display.index != index)
            .collect()
    } else {
        Vec::new()
    };
    driver.remove(index)?;
    // Once it's gone, the others are where Windows has them. IddCx numbers a
    // monitor's connector by its index from this base, with either driver.
    if staying.is_empty() || !topology::goes(driver.monitor_id(), INDEX_BASE + index, GOING) {
        return Ok(());
    }
    for was in &staying {
        let of = drivers.iter().find(|driver| driver.kind() == was.driver);
        if let Some(of) = of
            && !put_back(&**of, was)
        {
            warn!("Can't have {} as it was before a removal", was.device_name);
        }
    }
    Ok(())
}

/// Have a display as it `was`; false where Windows refused.
fn put_back(driver: &dyn Driver, was: &VirtualDisplay) -> bool {
    let look = || {
        let displays = driver.displays().ok()?;
        displays
            .into_iter()
            .find(|display| display.index == was.index)
    };
    // Gone as well meanwhile: nothing to put back.
    let Some(mut now) = look() else {
        return true;
    };
    if !now.active {
        if driver.turn_on(&now).is_err() {
            return false;
        }
        match look() {
            Some(on) if on.active => now = on,
            _ => return false,
        }
    }
    let steps = steps(was, &now);
    if !steps.is_empty() {
        info!("A removal changed {}: {steps:?}", now.device_name);
    }
    steps.into_iter().all(|step| match step {
        Step::Turn(orientation) => display::change(&now.device_name, None, None, Some(orientation)),
        Step::Mode(mode) => display::change(
            &now.device_name,
            Some((mode.width, mode.height)),
            Some(mode.hz),
            None,
        ),
        Step::Primary => display::set_primary(&now.device_name),
    })
}

/// Something about a display to put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Turn(Orientation),
    Mode(Mode),
    Primary,
}

/// What has to be done, in this order, for a display that is on to be as it
/// `was`.
fn steps(was: &VirtualDisplay, now: &VirtualDisplay) -> Vec<Step> {
    let mut steps = Vec::new();
    let turned = was.orientation != now.orientation;
    if turned {
        steps.push(Step::Turn(was.orientation));
    }
    // Turning it can trade its sides, so its mode is said again after.
    if let Some(mode) = was.mode.filter(|_| turned || was.mode != now.mode) {
        steps.push(Step::Mode(mode));
    }
    if was.primary && !now.primary {
        steps.push(Step::Primary);
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::DriverKind;

    fn shown(width: u32, height: u32, orientation: Orientation, primary: bool) -> VirtualDisplay {
        VirtualDisplay {
            driver: DriverKind::Idd,
            index: 0,
            device_name: r"\\.\DISPLAY9".into(),
            number: 2,
            monitor_id: "PDD0001".into(),
            active: true,
            primary,
            mode: Some(Mode {
                width,
                height,
                hz: 60,
            }),
            orientation,
            hdr: None,
            restore: None,
            monitor_name: None,
        }
    }

    #[test]
    fn puts_back_what_a_removal_changed_and_no_more() {
        let was = shown(1280, 720, Orientation::Landscape, true);
        assert!(steps(&was, &was).is_empty());
        let now = shown(1920, 1080, Orientation::Landscape, false);
        assert_eq!(
            steps(&was, &now),
            [Step::Mode(was.mode.unwrap()), Step::Primary]
        );
        // Another display became the primary one of its own: not its doing.
        let other = shown(1280, 720, Orientation::Landscape, false);
        assert!(steps(&other, &was).is_empty());
    }

    #[test]
    fn says_the_mode_again_after_turning() {
        let was = shown(1080, 1920, Orientation::Portrait, false);
        // Its sides are already as they were, and trade when it's turned.
        let now = shown(1080, 1920, Orientation::Landscape, false);
        assert_eq!(
            steps(&was, &now),
            [
                Step::Turn(Orientation::Portrait),
                Step::Mode(was.mode.unwrap())
            ]
        );
    }
}

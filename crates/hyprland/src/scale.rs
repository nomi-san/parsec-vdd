//! How large a display shows things.

use std::fmt;

use vdd_core::Mode;

/// Wayland counts a scale in 120ths.
const STEPS: u32 = 120;

/// A scale: how many pixels of the screen, each way, one of the desktop has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scale(u32);

impl Scale {
    pub const PLAIN: Self = Self(STEPS);
    pub const DOUBLE: Self = Self(2 * STEPS);

    /// None for one that no compositor takes.
    pub fn new(factor: f64) -> Option<Self> {
        let steps = (factor * f64::from(STEPS)).round();
        Self::of_steps(steps as u32)
    }

    pub fn factor(self) -> f64 {
        f64::from(self.0) / f64::from(STEPS)
    }

    /// The same as a whole number, by which it stays exact.
    pub fn of_steps(steps: u32) -> Option<Self> {
        (STEPS / 10..=10 * STEPS)
            .contains(&steps)
            .then_some(Self(steps))
    }

    pub fn steps(self) -> u32 {
        self.0
    }

    /// What can be said for it in the 256ths of a request, the nearest last:
    /// Hyprland takes either for this scale.
    pub(crate) fn sayings(self) -> [i32; 2] {
        let nearest = (self.factor() * 256.0).round() as i32;
        let same = |saying: &i32| Self::new(f64::from(*saying) / 256.0) == Some(self);
        let other = [nearest - 1, nearest + 1].into_iter().find(same);
        [other.unwrap_or(nearest), nearest]
    }

    /// As a person writes it: `1.5` or `150%`.
    pub fn parse(text: &str) -> Option<Self> {
        let (number, whole) = match text.trim().strip_suffix('%') {
            Some(percent) => (percent, 100.0),
            None => (text, 1.0),
        };
        Self::new(number.trim().parse::<f64>().ok()? / whole)
    }

    /// The nearest to this one at which a display of this mode is of whole
    /// pixels on the desktop. Hyprland makes it that by itself, and complains
    /// about it on the screen.
    pub fn fitting(self, mode: Mode) -> Self {
        let fits = |steps: u32| {
            let whole = |pixels: u32| (pixels * STEPS).is_multiple_of(steps);
            steps > 0 && whole(mode.width) && whole(mode.height)
        };
        // The plain one always does.
        (0..=self.0.abs_diff(STEPS))
            .flat_map(|off| [self.0 + off, self.0.saturating_sub(off)])
            .find(|steps| fits(*steps))
            .map_or(Self::PLAIN, Self)
    }
}

/// In percent, as people know it from other desktops.
impl fmt::Display for Scale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.0}%", self.factor() * 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_people_write() {
        for (text, steps) in [
            ("1", 120),
            ("1.5", 180),
            ("150%", 180),
            (" 125 % ", 150),
            ("1.67", 200),
            ("1.6667", 200),
        ] {
            assert_eq!(Scale::parse(text).map(Scale::steps), Some(steps), "{text}");
        }
        for odd in ["", "%", "x", "0", "-1", "150", "NaN", "inf", "1,5"] {
            assert_eq!(Scale::parse(odd), None, "{odd:?}");
        }
        let odd = Scale::new(5.0 / 3.0).unwrap();
        assert_eq!((odd.to_string().as_str(), odd.steps()), ("167%", 200));
    }

    #[test]
    fn can_be_said_in_two_ways() {
        for steps in 60..=480 {
            let scale = Scale::of_steps(steps).unwrap();
            let [other, nearest] = scale.sayings();
            assert_ne!(other, nearest);
            for saying in [other, nearest] {
                assert_eq!(Scale::new(f64::from(saying) / 256.0), Some(scale));
            }
        }
    }

    /// As Hyprland itself was seen to change them.
    #[test]
    fn finds_the_nearest_that_leaves_pixels_whole() {
        let nearest = |factor, width, height| {
            let hz = 60;
            let mode = Mode { width, height, hz };
            Scale::new(factor).unwrap().fitting(mode).steps()
        };
        for (factor, steps) in [(1.0, 120), (1.25, 150), (1.5, 180), (1.75, 200), (2.0, 240)] {
            assert_eq!(nearest(factor, 1920, 1080), steps, "{factor}");
        }
        assert_eq!(nearest(1.5, 2560, 1440), 192, "1.6");
        assert_eq!(nearest(1.25, 1284, 2778), 144, "1.2");
        // Some sizes fit few.
        assert_eq!(nearest(1.25, 1366, 768), 120);
        assert_eq!(nearest(1.5, 1366, 768), 240, "the larger of two as near");
        assert_eq!(nearest(1.75, 1367, 769), 120);
        assert_eq!(nearest(0.5, 1920, 1080), 60);
    }
}

//! The modes a virtual display offers on Linux, where the desktop takes any:
//! the ones Open Parsec Display lists on Windows, so that the desktop's own
//! settings have them to pick from, and whatever else was asked for.

use parsec_idd_proto::modes::{self, RATES, SIZES};
use vdd_core::Mode;

/// What a display is added at.
pub const FIRST: Mode = Mode {
    width: modes::DEFAULT.width,
    height: modes::DEFAULT.height,
    hz: modes::DEFAULT.refresh_hz,
};

/// Whether a display may be `mode`: the bounds are Windows' driver's.
pub fn valid(mode: Mode) -> bool {
    modes::Mode::new(mode.width, mode.height, mode.hz).is_valid()
}

/// The modes to offer: `also`, then every listed size at every listed rate,
/// each once.
pub fn offered(also: impl IntoIterator<Item = Mode>) -> Vec<Mode> {
    let listed = SIZES
        .into_iter()
        .flat_map(|(width, height)| RATES.into_iter().map(move |hz| Mode { width, height, hz }));
    let mut offered = Vec::new();
    for mode in also.into_iter().chain(listed) {
        if !offered.contains(&mode) {
            offered.push(mode);
        }
    }
    offered
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz }
    }

    #[test]
    fn offers_what_was_asked_for_first_and_each_once() {
        let asked = [mode(1284, 2778, 60), mode(1920, 1080, 60)];
        let offered = offered(asked);
        assert_eq!(offered[..2], asked);
        assert_eq!(offered.len(), SIZES.len() * RATES.len() + 1);
        let mut once = offered.clone();
        once.sort_by_key(|m| (m.width, m.height, m.hz));
        once.dedup();
        assert_eq!(once.len(), offered.len());
        assert!(offered.iter().all(|mode| valid(*mode)));
        assert!(valid(FIRST));
        assert!(!valid(mode(320, 200, 60)));
    }
}

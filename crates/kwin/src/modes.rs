//! Modes as KWin takes them for a virtual output.

use vdd_core::Mode;

/// The one rate of a virtual output where KWin takes no modes for it.
pub const ONLY_RATE: u32 = 60;

/// The timings of a mode as KWin takes them from 6.8 on: the pixel clock in
/// kHz, the four of a line and its skew, the four of a frame and its scan,
/// and the flags.
///
/// KWin's own timings round: 120 Hz comes out as 119.88, and 1284 pixels as
/// 1280. No monitor is there to need them, so these are made to come out
/// exact: the clock is a whole number of kHz, so a line gets as long as it
/// takes for that.
pub fn timings(mode: Mode) -> [u32; 12] {
    let Mode { width, height, hz } = mode;
    let frame = height + 40;
    // Found within 1000: a multiple of 1000 does it whatever the rest is.
    let line = (width + 80..)
        .find(|line| (u64::from(*line) * u64::from(frame * hz)).is_multiple_of(1000))
        .unwrap_or(width + 80);
    let clock = u64::from(line) * u64::from(frame * hz) / 1000;
    let clock = u32::try_from(clock).unwrap_or(u32::MAX);
    [
        clock,
        width,
        width + 8,
        width + 40,
        line,
        0,
        height,
        height + 1,
        height + 9,
        frame,
        1,
        0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use parsec_idd_proto::modes::{RATES, SIZES};

    const fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz }
    }

    /// The rate in mHz, as KWin works it out.
    fn rate(timings: [u32; 12]) -> u64 {
        let [clock, _, _, _, line, _, _, _, _, frame, _, _] = timings.map(u64::from);
        (clock * 1_000_000 / line + frame / 2) / frame
    }

    #[test]
    fn timings_come_out_exact() {
        let phones = [
            mode(1284, 2778, 60),
            mode(2868, 1320, 120),
            mode(1366, 768, 75),
        ];
        let edges = [
            mode(640, 480, 24),
            mode(7680, 4320, 480),
            mode(7680, 4320, 59),
        ];
        let listed = SIZES.into_iter().flat_map(|(width, height)| {
            RATES.into_iter().map(move |hz| Mode { width, height, hz })
        });
        for mode in phones.into_iter().chain(edges).chain(listed) {
            let timings = timings(mode);
            assert_eq!(rate(timings), u64::from(mode.hz) * 1000, "{mode}");
            assert_eq!((timings[1], timings[6]), (mode.width, mode.height));
            // KWin keeps all but the clock and the flags in 16 bits.
            assert!(timings[1..11].iter().all(|n| *n <= 0xFFFF), "{mode}");
            assert!(timings[4] < mode.width + 80 + 1000, "{mode}");
        }
    }
}

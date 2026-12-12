//! Display modes and orientations.

use std::fmt;

/// A size and a whole refresh rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} x {} @ {} Hz", self.width, self.height, self.hz)
    }
}

/// What `vdd set` changes: the size, the refresh rate, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeChange {
    pub size: Option<(u32, u32)>,
    pub hz: Option<u32>,
}

impl ModeChange {
    /// Parse `WxH`, `@R` or `WxH@R`, as v1 did: `r` may take the place of
    /// `@` (PowerShell reads `@` itself), and spaces are allowed around the
    /// separators.
    pub fn parse(text: &str) -> Option<Self> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let (size, hz) = match text.find(['@', 'r']) {
            Some(at) => (&text[..at], Some(number(&text[at + 1..])?)),
            None => (text.as_str(), None),
        };
        let size = if size.is_empty() {
            None
        } else {
            let (width, height) = size.split_once(['x', 'X'])?;
            Some((number(width)?, number(height)?))
        };
        (size.is_some() || hz.is_some()).then_some(Self { size, hz })
    }

    /// The mode this change makes of `current`.
    pub fn apply(&self, current: Mode) -> Mode {
        let (width, height) = self.size.unwrap_or((current.width, current.height));
        Mode {
            width,
            height,
            hz: self.hz.unwrap_or(current.hz),
        }
    }
}

fn number(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// How a display is turned, numbered as `DEVMODE` numbers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Orientation {
    #[default]
    Landscape = 0,
    Portrait = 1,
    LandscapeFlipped = 2,
    PortraitFlipped = 3,
}

impl Orientation {
    pub fn from_raw(value: u32) -> Self {
        match value % 4 {
            1 => Self::Portrait,
            2 => Self::LandscapeFlipped,
            3 => Self::PortraitFlipped,
            _ => Self::Landscape,
        }
    }

    /// v1's names for them.
    pub fn name(self) -> &'static str {
        match self {
            Self::Landscape => "Landscape",
            Self::Portrait => "Portrait",
            Self::LandscapeFlipped => "Landscape_Flipped",
            Self::PortraitFlipped => "Portrait_Flipped",
        }
    }

    pub fn degrees(self) -> u32 {
        self as u32 * 90
    }

    /// Turned a quarter one way or the other: width and height trade places.
    pub fn is_portrait(self) -> bool {
        matches!(self, Self::Portrait | Self::PortraitFlipped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_what_v1_parsed() {
        let size = |w, h| {
            Some(ModeChange {
                size: Some((w, h)),
                hz: None,
            })
        };
        assert_eq!(ModeChange::parse("1920x1080"), size(1920, 1080));
        assert_eq!(ModeChange::parse("1920 X 1080"), size(1920, 1080));
        assert_eq!(
            ModeChange::parse("@144"),
            Some(ModeChange {
                size: None,
                hz: Some(144)
            })
        );
        assert_eq!(
            ModeChange::parse("r60"),
            Some(ModeChange {
                size: None,
                hz: Some(60)
            })
        );
        assert_eq!(
            ModeChange::parse("2560x1440 @ 120"),
            Some(ModeChange {
                size: Some((2560, 1440)),
                hz: Some(120)
            })
        );
        assert_eq!(
            ModeChange::parse("2560x1440r120").and_then(|c| c.hz),
            Some(120)
        );
    }

    #[test]
    fn refuses_the_rest() {
        for text in [
            "",
            "x",
            "1920",
            "1920x",
            "@",
            "1920x1080@",
            "big",
            "-1x2",
            "1920x1080@60Hz",
        ] {
            assert_eq!(ModeChange::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn applies_to_the_current_mode() {
        let now = Mode {
            width: 1920,
            height: 1080,
            hz: 60,
        };
        let rate = ModeChange::parse("@120").unwrap();
        assert_eq!(rate.apply(now), Mode { hz: 120, ..now });
        let size = ModeChange::parse("1280x720").unwrap();
        assert_eq!(
            size.apply(now),
            Mode {
                width: 1280,
                height: 720,
                hz: 60
            }
        );
    }
}

//! The interface each virtual display driver implements, and what it answers.

use std::fmt;

use crate::gpu::Gpu;
use crate::mode::{Mode, ModeChange, Orientation};

/// The drivers ParsecDisplay drives: Windows' two, or the desktop's own
/// virtual displays elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriverKind {
    #[cfg(windows)]
    Parsec,
    #[cfg(windows)]
    Idd,
    /// KDE Plasma's, which its compositor makes.
    #[cfg(not(windows))]
    Kwin,
    /// GNOME's, likewise.
    #[cfg(not(windows))]
    Mutter,
    #[cfg(not(windows))]
    Hyprland,
}

impl DriverKind {
    #[cfg(windows)]
    pub const ALL: [Self; 2] = [Self::Parsec, Self::Idd];
    #[cfg(not(windows))]
    pub const ALL: [Self; 3] = [Self::Kwin, Self::Mutter, Self::Hyprland];

    /// The name `--driver` and the settings take.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            #[cfg(windows)]
            "parsec" | "parsec-vdd" => Some(Self::Parsec),
            #[cfg(windows)]
            "idd" | "parsec-idd" => Some(Self::Idd),
            #[cfg(not(windows))]
            "kwin" => Some(Self::Kwin),
            #[cfg(not(windows))]
            "mutter" => Some(Self::Mutter),
            #[cfg(not(windows))]
            "hyprland" => Some(Self::Hyprland),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            #[cfg(windows)]
            Self::Parsec => "parsec",
            #[cfg(windows)]
            Self::Idd => "idd",
            #[cfg(not(windows))]
            Self::Kwin => "kwin",
            #[cfg(not(windows))]
            Self::Mutter => "mutter",
            #[cfg(not(windows))]
            Self::Hyprland => "hyprland",
        }
    }

    /// The name a person reads, as the setup's driver page has it.
    pub fn name(self) -> &'static str {
        match self {
            #[cfg(windows)]
            Self::Parsec => "Parsec VDD",
            #[cfg(windows)]
            Self::Idd => "Open Parsec Display",
            #[cfg(not(windows))]
            Self::Kwin => "KWin",
            #[cfg(not(windows))]
            Self::Mutter => "GNOME",
            #[cfg(not(windows))]
            Self::Hyprland => "Hyprland",
        }
    }

    /// Whether its displays can be given a name, which their monitors show
    /// every program: not Parsec VDD's, whose EDID is its own, nor GNOME's and
    /// Hyprland's.
    pub fn names_displays(self) -> bool {
        match self {
            #[cfg(windows)]
            Self::Parsec => false,
            #[cfg(windows)]
            Self::Idd => true,
            #[cfg(not(windows))]
            Self::Kwin => true,
            #[cfg(not(windows))]
            Self::Mutter | Self::Hyprland => false,
        }
    }

    /// The driver a new display goes on: the one a person chose, else our own,
    /// unless it isn't installed and Parsec VDD can take the display.
    #[cfg(windows)]
    pub fn for_new(chosen: Option<Self>, ours_installed: bool, parsec_takes: bool) -> Self {
        chosen.unwrap_or(if !ours_installed && parsec_takes {
            Self::Parsec
        } else {
            Self::Idd
        })
    }
}

/// Where a driver's device stands. The numbers and names are v1's, which
/// `vdd version` prints and answers as its exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceState {
    Ok = 0,
    Inaccessible = 1,
    Unknown = 2,
    UnknownProblem = 3,
    Disabled = 4,
    DriverError = 5,
    RestartRequired = 6,
    DisabledService = 7,
    NotInstalled = 8,
}

impl fmt::Display for DeviceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ok => "OK",
            Self::Inaccessible => "INACCESSIBLE",
            Self::Unknown => "UNKNOWN",
            Self::UnknownProblem => "UNKNOWN_PROBLEM",
            Self::Disabled => "DISABLED",
            Self::DriverError => "DRIVER_ERROR",
            Self::RestartRequired => "RESTART_REQUIRED",
            Self::DisabledService => "DISABLED_SERVICE",
            Self::NotInstalled => "NOT_INSTALLED",
        })
    }
}

/// A driver's device: its state, and the driver's version when installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverStatus {
    pub state: DeviceState,
    pub version: Option<String>,
}

/// One display of a driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDisplay {
    pub driver: DriverKind,
    /// Parsec VDD's index, or parsec-idd's slot; on Linux, its number, from 1.
    pub index: u32,
    /// `\\.\DISPLAYn`; empty when this session's desktop doesn't show it. On
    /// Linux, the output's name, such as `Virtual-ParsecDisplay-1`.
    pub device_name: String,
    /// Its number among every display, as v1 numbered them; 0 when unknown.
    pub number: u32,
    /// The code in its monitor's hardware ID, such as `PSCCDD0`.
    pub monitor_id: String,
    /// Shown on the desktop.
    pub active: bool,
    /// The primary display.
    pub primary: bool,
    pub mode: Option<Mode>,
    pub orientation: Orientation,
    /// Whether HDR is on, where Windows offers HDR on it; none where it
    /// doesn't, or this desktop doesn't show the display.
    pub hdr: Option<bool>,
    /// Comes back when Windows starts: parsec-idd says so for each display;
    /// none where the driver doesn't, as Parsec VDD, whose displays the
    /// service brings back.
    pub restore: Option<bool>,
    /// The name its monitor shows every program, from its EDID: the one it
    /// was given, else the EDID's own. None where the driver doesn't say, as
    /// Parsec VDD, or the EDID carries no name.
    pub monitor_name: Option<String>,
}

/// A GPU to render a driver's displays on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuTarget {
    /// This GPU.
    Gpu(Gpu),
    /// The first GPU of this vendor.
    Maker(u16),
    /// Whichever the driver picks itself.
    Auto,
    /// The power-saving GPU, the integrated one where there is one.
    PowerSaving,
}

/// What a GPU switch did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuApplied {
    /// The driver keeps the choice across its restarts; else it lasts until then.
    pub saved: bool,
}

/// Why a driver did not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// On Linux, the desktop is none that has virtual displays.
    NotInstalled,
    NotOk(DeviceState),
    /// The device could not be opened.
    Open,
    /// Nothing pings Parsec VDD, so a display added now would be gone in a
    /// second: the service doesn't run.
    NoKeeper,
    /// Every display the driver allows is there.
    Full(usize),
    /// No display at this index.
    NotFound(u32),
    /// The system refused the mode.
    ModeRefused,
    /// Windows lets this program arrange no display now: its session isn't the
    /// one on the PC's screens, or the PC is locked.
    NoDesktop,
    /// The driver's displays can't be given a name.
    Unnamed,
    /// The driver is older than this program, which can't speak to it: it
    /// needs updating.
    Outdated,
    /// Anything else, as a person reads it.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            #[cfg(windows)]
            Self::NotInstalled => f.write_str("The driver is not found, please install it first"),
            #[cfg(not(windows))]
            Self::NotInstalled => f.write_str(
                "This desktop has no virtual displays for vdd. KDE Plasma 6.3, GNOME 50 and \
                 Hyprland 0.53 or newer have, on Wayland.",
            ),
            Self::NotOk(state) => write!(f, "The driver is not OK, got status {state}"),
            Self::Open => f.write_str("Failed to obtain the driver device handle"),
            Self::NoKeeper => f.write_str(
                "Parsec VDD needs the ParsecDisplay service, which keeps its displays alive \
                 and is not running",
            ),
            Self::Full(limit) => {
                write!(f, "Exceeded limit ({limit}), could not add more displays")
            }
            Self::NotFound(index) => write!(f, "Display index {index} is not found."),
            Self::ModeRefused => f.write_str("The display mode is not supported."),
            Self::NoDesktop => f.write_str(
                "Windows lets no program here change a display now: the PC is locked, or this \
                 session isn't the one on its screen, as over Remote Desktop or SSH.",
            ),
            Self::Unnamed => f.write_str("This driver's displays can't be given a name."),
            Self::Outdated => f.write_str("The driver is older than this program: update it."),
            Self::Failed(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Error {}

/// A virtual display driver.
pub trait Driver {
    fn kind(&self) -> DriverKind;

    /// The adapter's name in the device list.
    fn adapter_name(&self) -> &str;

    /// The adapter's hardware ID.
    fn hardware_id(&self) -> &str;

    /// The code in its monitors' hardware IDs.
    fn monitor_id(&self) -> &str;

    fn status(&self) -> DriverStatus;

    /// How many displays a person may add.
    fn max_displays(&self) -> usize;

    /// Its displays, in the order they were numbered.
    fn displays(&self) -> Result<Vec<VirtualDisplay>, Error>;

    /// Add a display, showing `name` where one is given ([`Self::rename`]);
    /// answers its index.
    fn add(&self, name: Option<&str>) -> Result<u32, Error>;

    fn remove(&self, index: u32) -> Result<(), Error>;

    /// Turn on a display that's off, beside what is on: Windows leaves one off
    /// where somebody turned it off once beside the same monitors.
    fn turn_on(&self, display: &VirtualDisplay) -> Result<(), Error>;

    /// Set a display's mode; one that's off is turned on.
    fn set_mode(&self, display: &VirtualDisplay, change: ModeChange) -> Result<(), Error>;

    /// Give a display a name its monitor shows every program, or its own
    /// again with none: [`Error::Unnamed`] where the driver can't
    /// ([`DriverKind::names_displays`]).
    fn rename(&self, display: &VirtualDisplay, name: Option<&str>) -> Result<(), Error>;

    /// One line on the GPU the driver itself saves, for `vdd gpu`.
    fn saved_gpu(&self) -> String;

    /// Render the displays on `target`. `gpus` is the list it was picked from.
    fn set_gpu(&self, target: &GpuTarget, gpus: &[Gpu]) -> Result<GpuApplied, Error>;
}

#[cfg(all(test, windows))]
mod tests {
    use super::DriverKind::{self, Idd, Parsec};

    #[test]
    fn a_new_display_goes_on_ours_unless_only_parsec_vdd_takes_it() {
        // A person's choice stands, whatever is installed.
        assert_eq!(DriverKind::for_new(Some(Parsec), true, false), Parsec);
        assert_eq!(DriverKind::for_new(Some(Idd), false, true), Idd);
        // Nobody chose: ours where it's installed, Parsec VDD beside it or not.
        assert_eq!(DriverKind::for_new(None, true, true), Idd);
        assert_eq!(DriverKind::for_new(None, true, false), Idd);
        // Ours missing: Parsec VDD when it can take the display, else ours,
        // which the app then offers to install.
        assert_eq!(DriverKind::for_new(None, false, true), Parsec);
        assert_eq!(DriverKind::for_new(None, false, false), Idd);
    }
}

//! The interface each virtual display driver implements, and what it answers.

use std::fmt;

use crate::gpu::Gpu;
use crate::mode::{Mode, ModeChange, Orientation};

/// The drivers ParsecDisplay drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DriverKind {
    Parsec,
    Lowlat,
}

impl DriverKind {
    pub const ALL: [Self; 2] = [Self::Parsec, Self::Lowlat];

    /// The name `--driver` and the settings take.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "parsec" | "parsec-vdd" => Some(Self::Parsec),
            "lowlat" | "lowlat-idd" => Some(Self::Lowlat),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Parsec => "parsec",
            Self::Lowlat => "lowlat",
        }
    }

    /// The name a person reads.
    pub fn name(self) -> &'static str {
        match self {
            Self::Parsec => "Parsec VDD",
            Self::Lowlat => "lowlat-idd",
        }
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
    /// Parsec VDD's index, or lowlat-idd's slot.
    pub index: u32,
    /// `\\.\DISPLAYn`; empty when this session's desktop doesn't show it.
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
    NotInstalled,
    NotOk(DeviceState),
    /// The device could not be opened.
    Open,
    /// Nothing pings Parsec VDD, so a display added now would be gone in a second.
    NoKeeper,
    /// Every display the driver allows is there.
    Full(usize),
    /// No display at this index.
    NotFound(u32),
    /// The system refused the mode.
    ModeRefused,
    /// Anything else, as a person reads it.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled => f.write_str("The driver is not found, please install it first"),
            Self::NotOk(state) => write!(f, "The driver is not OK, got status {state}"),
            Self::Open => f.write_str("Failed to obtain the driver device handle"),
            Self::NoKeeper => f.write_str(
                "ParsecDisplay is not running and no service keeps Parsec displays alive",
            ),
            Self::Full(limit) => {
                write!(f, "Exceeded limit ({limit}), could not add more displays")
            }
            Self::NotFound(index) => write!(f, "Display index {index} is not found."),
            Self::ModeRefused => f.write_str("The display mode is not supported."),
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

    /// The code in its monitors' hardware IDs.
    fn monitor_id(&self) -> &str;

    fn status(&self) -> DriverStatus;

    /// How many displays a person may add.
    fn max_displays(&self) -> usize;

    /// Its displays, in the order they were numbered.
    fn displays(&self) -> Result<Vec<VirtualDisplay>, Error>;

    /// Add a display; answers its index.
    fn add(&self) -> Result<u32, Error>;

    fn remove(&self, index: u32) -> Result<(), Error>;

    fn set_mode(&self, display: &VirtualDisplay, change: ModeChange) -> Result<(), Error>;

    /// One line on the GPU the driver itself saves, for `vdd gpu`.
    fn saved_gpu(&self) -> String;

    /// Render the displays on `target`. `gpus` is the list it was picked from.
    fn set_gpu(&self, target: &GpuTarget, gpus: &[Gpu]) -> Result<GpuApplied, Error>;
}

//! lowlat-idd as a [`Driver`], through lowlat's own controller
//! (`lowlat-vdd-ctl`), pinned with lowlat's brand in the workspace.
//!
//! Its monitors need no pings: the ones added here are kept, owned by no
//! handle, and live until removed or until the driver stops. The GPU is a
//! line in the driver's settings file, which the driver reads again at once.

#![cfg(windows)]

use lowlat_vdd_ctl::{
    Controller, Edid, Error as Refusal, Gpu as FileGpu, GpuChoice, Lifetime, Monitor, Pointer,
};
use vdd_core::display;
use vdd_core::gpu::vendor;
use vdd_core::{
    DeviceState, Driver, DriverKind, DriverStatus, Error, Gpu, GpuApplied, GpuTarget, Mode,
    ModeChange, VirtualDisplay,
};

/// The adapter's name in the device list, from lowlat's brand.
pub const ADAPTER_NAME: &str = lowlat_brand::display::DEVICE;

/// The adapter's hardware ID, from lowlat's brand.
pub const HARDWARE_ID: &str = lowlat_brand::display::HARDWARE_ID;

/// The mode a display is added at.
pub const ADD_MODE: Mode = Mode {
    width: 1920,
    height: 1080,
    hz: 60,
};

/// How many custom modes the driver's settings file takes.
pub const MAX_CUSTOM_MODES: usize = 16;

/// The settings a person changes on lowlat-idd's settings page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// Custom modes every display added after lists.
    pub modes: Vec<Mode>,
    pub gpu: GpuSetting,
    /// The pointer drawn into the pictures, where the hardware cursor is
    /// reported beside them.
    pub pointer_drawn: bool,
    /// A dumped EDID every display added after shows; the driver's own when none.
    pub edid: Option<Vec<u8>>,
}

/// Which GPU the displays render on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GpuSetting {
    /// The high-performance one.
    #[default]
    Auto,
    /// The power-saving one: the integrated GPU where there is one.
    PowerSaving,
    /// The first of this vendor.
    Maker(u16),
    /// This GPU, by its vendor and device numbers.
    Exact { vendor: u16, device: u16 },
}

/// A GPU the settings may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuName {
    pub name: String,
    pub vendor: u16,
    pub device: u16,
}

/// The settings in the driver's file.
pub fn settings() -> Result<Settings, Error> {
    let file = lowlat_vdd_ctl::settings().map_err(refused)?;
    Ok(Settings {
        modes: file
            .modes()
            .iter()
            .map(|mode| Mode {
                width: mode.width,
                height: mode.height,
                hz: mode.refresh_hz,
            })
            .collect(),
        gpu: match file.gpu {
            None => GpuSetting::Auto,
            Some(GpuChoice::PowerSaving) => GpuSetting::PowerSaving,
            Some(GpuChoice::Maker(maker)) => GpuSetting::Maker(maker),
            Some(GpuChoice::Exact(gpu)) => GpuSetting::Exact {
                vendor: gpu.vendor,
                device: gpu.device,
            },
        },
        pointer_drawn: file.pointer == Pointer::Drawn,
        edid: file.edid.map(|edid| edid.as_slice().to_vec()),
    })
}

/// Whether a display of this driver may be `mode`.
pub fn valid_mode(mode: Mode) -> bool {
    lowlat_vdd_ctl::Mode::new(mode.width, mode.height, mode.hz).is_valid()
}

/// Whether `bytes` are an EDID the driver takes: one block or two, each
/// checksum right.
pub fn valid_edid(bytes: &[u8]) -> bool {
    Edid::parse(bytes).is_some()
}

/// Write the settings and have the driver read them: the GPU moves the
/// displays at once; the modes, the pointer and the EDID are for displays
/// added after.
pub fn change_settings(wanted: &Settings) -> Result<(), Error> {
    if wanted.modes.len() > MAX_CUSTOM_MODES {
        return Err(Error::Failed(format!(
            "At most {MAX_CUSTOM_MODES} custom modes."
        )));
    }
    if let Some(mode) = wanted.modes.iter().find(|mode| !valid_mode(**mode)) {
        return Err(Error::Failed(format!(
            "{mode} is no mode a display may be: 640 x 480 to 7680 x 4320, 24 to 480 Hz."
        )));
    }
    let edid = match &wanted.edid {
        Some(bytes) => Some(
            Edid::parse(bytes).ok_or_else(|| Error::Failed("That file is not an EDID.".into()))?,
        ),
        None => None,
    };
    let modes: Vec<lowlat_vdd_ctl::Mode> = wanted
        .modes
        .iter()
        .map(|mode| lowlat_vdd_ctl::Mode::new(mode.width, mode.height, mode.hz))
        .collect();
    let gpu = match wanted.gpu {
        GpuSetting::Auto => None,
        GpuSetting::PowerSaving => Some(GpuChoice::PowerSaving),
        GpuSetting::Maker(maker) => Some(GpuChoice::Maker(maker)),
        GpuSetting::Exact { vendor, device } => Some(GpuChoice::Exact(FileGpu { vendor, device })),
    };
    open()?
        .change_settings(|file| {
            for mode in file.modes().to_vec() {
                file.remove_mode(mode);
            }
            for mode in modes {
                file.add_mode(mode);
            }
            file.gpu = gpu;
            file.pointer = if wanted.pointer_drawn {
                Pointer::Drawn
            } else {
                Pointer::Hardware
            };
            file.edid = edid;
        })
        .map(drop)
        .map_err(refused)
}

/// The GPUs the settings may name, in the system's high-performance order.
pub fn gpus() -> Vec<GpuName> {
    lowlat_vdd_ctl::gpus()
        .into_iter()
        .map(|info| GpuName {
            name: info.name,
            vendor: info.gpu.vendor,
            device: info.gpu.device,
        })
        .collect()
}

/// A display bound to a handle of its own: it goes when the handle does,
/// the program that holds it ending or crashing included, and never comes
/// back by itself when the driver starts.
pub struct Bound {
    controller: Controller,
    slot: u8,
}

impl Bound {
    /// Plug a display at [`ADD_MODE`].
    pub fn plug() -> Result<Self, Error> {
        let mut controller = open()?;
        let mode = lowlat_vdd_ctl::Mode::new(ADD_MODE.width, ADD_MODE.height, ADD_MODE.hz);
        let monitor = controller
            .plug(mode, Lifetime::Bound, false, None)
            .map_err(refused)?;
        Ok(Self {
            controller,
            slot: monitor.slot,
        })
    }

    /// Its slot, the index `vdd` and the app show it by.
    pub fn slot(&self) -> u32 {
        u32::from(self.slot)
    }

    /// Unplug it now, rather than when it's dropped.
    pub fn unplug(mut self) -> Result<(), Error> {
        self.controller.unplug(self.slot).map_err(refused)
    }
}

/// lowlat-idd.
#[derive(Debug, Clone)]
pub struct Lowlat {
    monitor_id: String,
}

impl Default for Lowlat {
    fn default() -> Self {
        Self::new()
    }
}

impl Lowlat {
    pub fn new() -> Self {
        Self {
            monitor_id: monitor_id(lowlat_brand::display::EDID),
        }
    }
}

impl Driver for Lowlat {
    fn kind(&self) -> DriverKind {
        DriverKind::Lowlat
    }

    fn adapter_name(&self) -> &str {
        ADAPTER_NAME
    }

    fn monitor_id(&self) -> &str {
        &self.monitor_id
    }

    fn status(&self) -> DriverStatus {
        vdd_core::pnp::device_status(HARDWARE_ID)
    }

    fn max_displays(&self) -> usize {
        lowlat_vdd_ctl::MAX_MONITORS
    }

    fn displays(&self) -> Result<Vec<VirtualDisplay>, Error> {
        let monitors = open()?.list().map_err(refused)?;
        let desktop = display::all(&[]);
        Ok(monitors
            .iter()
            .map(|monitor| {
                let shown = desktop.iter().find(|d| {
                    !monitor.name.is_empty() && d.device_name.eq_ignore_ascii_case(&monitor.name)
                });
                VirtualDisplay {
                    driver: DriverKind::Lowlat,
                    index: u32::from(monitor.slot),
                    device_name: monitor.name.clone(),
                    number: shown.map_or(0, |d| d.number),
                    monitor_id: self.monitor_id.clone(),
                    active: monitor.active,
                    primary: shown.is_some_and(|d| d.primary),
                    mode: shown.and_then(|d| d.mode).or(Some(mode_of(monitor))),
                    orientation: shown.map(|d| d.orientation).unwrap_or_default(),
                }
            })
            .collect())
    }

    fn add(&self) -> Result<u32, Error> {
        let mode = lowlat_vdd_ctl::Mode::new(ADD_MODE.width, ADD_MODE.height, ADD_MODE.hz);
        let monitor = open()?
            .plug(mode, Lifetime::Kept, false, None)
            .map_err(refused)?;
        Ok(u32::from(monitor.slot))
    }

    fn remove(&self, index: u32) -> Result<(), Error> {
        let slot = u8::try_from(index).map_err(|_| Error::NotFound(index))?;
        open()?.unplug(slot).map_err(refused)
    }

    /// The controller takes the monitor's own sides: a display turned a
    /// quarter shows them traded on the desktop, where the change was read.
    fn set_mode(&self, display: &VirtualDisplay, change: ModeChange) -> Result<(), Error> {
        let slot = u8::try_from(display.index).map_err(|_| Error::NotFound(display.index))?;
        let wanted = change.apply(display.mode.unwrap_or(ADD_MODE));
        let (width, height) = if display.orientation.is_portrait() {
            (wanted.height, wanted.width)
        } else {
            (wanted.width, wanted.height)
        };
        open()?
            .set_mode(slot, lowlat_vdd_ctl::Mode::new(width, height, wanted.hz))
            .map(drop)
            .map_err(|refusal| match refusal {
                Refusal::Mode | Refusal::Display(_) => Error::ModeRefused,
                other => refused(other),
            })
    }

    fn saved_gpu(&self) -> String {
        let choice = match lowlat_vdd_ctl::settings() {
            Ok(settings) => describe(settings.gpu),
            Err(refusal) => format!("unreadable ({})", refused(refusal)),
        };
        format!("GPU in the driver's settings, kept across its restarts: {choice}")
    }

    /// Written to the driver's settings file, which the driver reads again at
    /// once: the displays move now, and the choice stays.
    fn set_gpu(&self, target: &GpuTarget, _gpus: &[Gpu]) -> Result<GpuApplied, Error> {
        let choice = match target {
            GpuTarget::Gpu(gpu) => Some(GpuChoice::Exact(FileGpu {
                vendor: gpu.vendor_id as u16,
                device: gpu.device_id as u16,
            })),
            GpuTarget::Maker(maker) => Some(GpuChoice::Maker(*maker)),
            GpuTarget::Auto => None,
            GpuTarget::PowerSaving => Some(GpuChoice::PowerSaving),
        };
        open()?
            .change_settings(|settings| settings.gpu = choice)
            .map_err(refused)?;
        Ok(GpuApplied { saved: true })
    }
}

/// The driver, open, after the same checks as Parsec VDD's.
fn open() -> Result<Controller, Error> {
    match vdd_core::pnp::device_status(HARDWARE_ID).state {
        DeviceState::Ok => Controller::open().map_err(|refusal| match refusal {
            Refusal::Absent | Refusal::Denied => Error::Open,
            other => refused(other),
        }),
        DeviceState::NotInstalled => Err(Error::NotInstalled),
        state => Err(Error::NotOk(state)),
    }
}

fn mode_of(monitor: &Monitor) -> Mode {
    Mode {
        width: monitor.mode.width,
        height: monitor.mode.height,
        hz: monitor.mode.refresh_hz,
    }
}

fn describe(choice: Option<GpuChoice>) -> String {
    match choice {
        None => "Auto (the high-performance GPU)".into(),
        Some(GpuChoice::Maker(maker)) => {
            vendor::name(u32::from(maker)).map_or_else(|| format!("{maker:04X}"), str::to_string)
        }
        Some(GpuChoice::PowerSaving) => "the power-saving GPU".into(),
        Some(GpuChoice::Exact(gpu)) => lowlat_vdd_ctl::gpus()
            .into_iter()
            .find(|info| info.gpu == gpu)
            .map_or_else(
                || format!("{:04X}:{:04X}", gpu.vendor, gpu.device),
                |info| info.name,
            ),
    }
}

/// What the controller refused, as a person reads it.
fn refused(refusal: Refusal) -> Error {
    let text = match refusal {
        Refusal::Full => return Error::Full(lowlat_vdd_ctl::MAX_MONITORS),
        Refusal::NoMonitor => "No display at that slot.".into(),
        Refusal::Absent => "The driver is not installed or not started.".into(),
        Refusal::Version(version) => {
            format!("The driver speaks protocol {version}, not this build's.")
        }
        Refusal::Denied => "The driver refused this account.".into(),
        Refusal::Starting => "The driver is still starting; try again.".into(),
        Refusal::SlotTaken => "That slot is taken.".into(),
        Refusal::NotOwner => "That display belongs to another program.".into(),
        Refusal::Mode => "No display can be that mode.".into(),
        Refusal::Argument => "Those options contradict each other.".into(),
        Refusal::Busy => "That display is being plugged again; try again.".into(),
        Refusal::Display(code) => format!("The system's display configuration refused ({code})."),
        Refusal::NotReady(slot) => {
            format!("The display at slot {slot} is plugged, but Windows has not finished.")
        }
        Refusal::File => "The driver's settings file could not be read or written.".into(),
        Refusal::Io(code) => format!("The driver answered error {code}."),
    };
    Error::Failed(text)
}

/// The code in the monitors' hardware IDs: the EDID's maker, three letters
/// of five bits each in bytes 8 and 9, and its product code, bytes 10 and 11
/// little-endian, as Windows writes them: `LWL0001` for lowlat's own.
fn monitor_id(edid: &[u8]) -> String {
    let maker = u16::from_be_bytes([edid[8], edid[9]]);
    let letter = |shift: u16| char::from(b'A' - 1 + ((maker >> shift) & 0x1F) as u8);
    let product = u16::from_le_bytes([edid[10], edid[11]]);
    format!("{}{}{}{product:04X}", letter(10), letter(5), letter(0))
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_lowlats_own_monitors() {
        assert_eq!(super::monitor_id(lowlat_brand::display::EDID), "LWL0001");
    }
}

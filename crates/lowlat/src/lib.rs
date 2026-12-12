//! lowlat-idd as a [`Driver`], through lowlat's own controller
//! (`lowlat-vdd-ctl`), pinned with lowlat's brand in the workspace.
//!
//! Its monitors need no pings: the ones added here are kept, owned by no
//! handle, and live until removed or until the driver stops. The GPU is a
//! line in the driver's settings file, which the driver reads again at once.

#![cfg(windows)]

use lowlat_vdd_ctl::{Controller, Error as Refusal, Gpu as FileGpu, GpuChoice, Lifetime, Monitor};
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

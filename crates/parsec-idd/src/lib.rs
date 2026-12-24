//! parsec-idd, our own display driver (`crates/idd`), as a [`Driver`].
//!
//! Its monitors need no pings: the ones added here are kept, owned by no
//! handle, and live until removed or until the driver stops; with the shared
//! setting `restore = on`, the default, they come back when it starts again,
//! as when Windows does, with the names they were given. The GPU is a line in
//! the driver's settings file, which the driver reads again at once.

#![cfg(windows)]

mod controller;
mod device;
mod display;
mod file;
pub mod frames;

use controller::{Controller, Error as Refusal, Monitor};
use parsec_idd_proto::control::{Lifetime, VERSION};
use parsec_idd_proto::edid::{Edid, Name};
use parsec_idd_proto::modes::Mode as DriverMode;
use parsec_idd_proto::settings::{Gpu as FileGpu, GpuChoice};
use parsec_idd_proto::{MAX_MONITORS, MONITOR_ID};
use vdd_core::gpu::{Order, in_order, vendor};
use vdd_core::{
    DeviceState, Driver, DriverKind, DriverStatus, Error, Gpu, GpuApplied, GpuTarget, Mode,
    ModeChange, VirtualDisplay,
};

/// The adapter's name in the device list.
pub const ADAPTER_NAME: &str = parsec_idd_proto::DEVICE;

pub use parsec_idd_proto::HARDWARE_ID;

/// The oldest Windows build the driver installs on: Windows 10 1809. An older
/// display class starts an adapter only for a driver Microsoft signed. The
/// INF's models name the same build.
pub const OLDEST_BUILD: u32 = 17_763;

/// The mode a display is added at.
pub const ADD_MODE: Mode = Mode {
    width: 1920,
    height: 1080,
    hz: 60,
};

/// How many custom modes the driver's settings file takes.
pub const MAX_CUSTOM_MODES: usize = parsec_idd_proto::modes::MAX_CUSTOM;

/// The longest name a display shows: its EDID's field.
pub const MAX_NAME: usize = parsec_idd_proto::edid::MAX_NAME;

/// The settings a person changes on the driver's settings page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// Custom modes every display added after lists.
    pub modes: Vec<Mode>,
    pub gpu: GpuSetting,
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
    let file = file::read().map_err(refused)?;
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
        edid: file.edid.map(|edid| edid.as_slice().to_vec()),
    })
}

/// Whether a display of this driver may be `mode`.
pub fn valid_mode(mode: Mode) -> bool {
    DriverMode::new(mode.width, mode.height, mode.hz).is_valid()
}

/// Whether `text` is a name a display may show: one to [`MAX_NAME`]
/// printable ASCII characters, neither the first nor the last a space.
pub fn valid_name(text: &str) -> bool {
    Name::new(text).is_some()
}

/// The name `text` is, or why it is none.
fn parse_name(text: &str) -> Result<Name, Error> {
    Name::new(text).ok_or_else(|| {
        Error::Failed(format!(
            "'{text}' is no name a display may show: 1 to {MAX_NAME} characters of plain \
             text (ASCII letters, digits, spaces and symbols), not starting or ending \
             with a space."
        ))
    })
}

/// Whether `bytes` are an EDID the driver takes: one block or two, each
/// checksum right.
pub fn valid_edid(bytes: &[u8]) -> bool {
    Edid::parse(bytes).is_some()
}

/// Write the settings and have the driver read them: the GPU moves the
/// displays at once; the modes and the EDID are for displays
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
    let modes: Vec<DriverMode> = wanted
        .modes
        .iter()
        .map(|mode| DriverMode::new(mode.width, mode.height, mode.hz))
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
            file.edid = edid;
        })
        .map(drop)
        .map_err(refused)
}

/// Have every kept display come back when the driver starts, at the mode it
/// has now, or none at all, as the shared setting `restore` changed to. A
/// bound one, the app's fallback display, never does. How many changed.
pub fn set_restore(restore: bool) -> Result<usize, Error> {
    if !restore {
        return controller::restore_none().map_err(refused);
    }
    let mut controller = open()?;
    let mut changed = 0;
    for monitor in controller.list().map_err(refused)? {
        if monitor.kept && !monitor.restore {
            controller
                .set_restore(monitor.slot, true)
                .map_err(refused)?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Once any program may no longer read the displays' frames
/// ([`frames::set_for_all`]): have those that did lose sight of them, each
/// display put at another rate for a moment. The indexes of the displays they
/// may see still, where that couldn't be, as from another session than the
/// desktop's.
pub fn renew_exposed() -> Vec<u32> {
    let Ok(mut controller) = open() else {
        // No driver, no displays.
        return Vec::new();
    };
    let displays = controller.list().unwrap_or_default();
    displays
        .iter()
        .filter(|display| display.exposed)
        .filter(|display| controller.renew(display.slot).is_err())
        .map(|display| u32::from(display.slot))
        .collect()
}

/// Whether the driver installed is older than this program, which then
/// can't speak to it: it needs updating. False where it isn't installed or
/// started, or speaks this program's protocol.
pub fn outdated() -> bool {
    matches!(open(), Err(Error::Outdated))
}

/// The GPUs the settings may name, in the system's high-performance order.
pub fn gpus() -> Vec<GpuName> {
    named_gpus()
        .map(|(name, gpu)| GpuName {
            name,
            vendor: gpu.vendor,
            device: gpu.device,
        })
        .collect()
}

fn named_gpus() -> impl Iterator<Item = (String, FileGpu)> {
    in_order(Order::Performance).into_iter().filter_map(|gpu| {
        let numbers = FileGpu {
            vendor: u16::try_from(gpu.vendor_id).ok()?,
            device: u16::try_from(gpu.device_id).ok()?,
        };
        Some((gpu.name, numbers))
    })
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
        let mode = DriverMode::new(ADD_MODE.width, ADD_MODE.height, ADD_MODE.hz);
        let monitor = controller
            .plug(mode, Lifetime::Bound, false, None, None)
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

/// parsec-idd.
#[derive(Debug, Clone, Copy)]
pub struct Idd;

impl Driver for Idd {
    fn kind(&self) -> DriverKind {
        DriverKind::Idd
    }

    fn adapter_name(&self) -> &str {
        ADAPTER_NAME
    }

    fn hardware_id(&self) -> &str {
        HARDWARE_ID
    }

    fn monitor_id(&self) -> &str {
        MONITOR_ID
    }

    fn status(&self) -> DriverStatus {
        vdd_core::pnp::device_status(HARDWARE_ID)
    }

    fn max_displays(&self) -> usize {
        MAX_MONITORS
    }

    fn displays(&self) -> Result<Vec<VirtualDisplay>, Error> {
        let monitors = open()?.list().map_err(refused)?;
        let known = vdd_core::display::all(&[MONITOR_ID]);
        Ok(monitors
            .iter()
            .map(|monitor| {
                let shown = known.iter().find(|d| {
                    !monitor.name.is_empty() && d.device_name.eq_ignore_ascii_case(&monitor.name)
                });
                // One this desktop doesn't show, as over Remote Desktop, has its
                // number by its connector.
                let numbered = shown.or_else(|| {
                    known.iter().find(|d| {
                        d.monitor_id.eq_ignore_ascii_case(MONITOR_ID)
                            && d.address == monitor.os_target_id
                    })
                });
                VirtualDisplay {
                    driver: DriverKind::Idd,
                    index: u32::from(monitor.slot),
                    device_name: monitor.name.clone(),
                    number: numbered.map_or(0, |d| d.number),
                    monitor_id: MONITOR_ID.into(),
                    active: monitor.active,
                    primary: shown.is_some_and(|d| d.primary),
                    mode: shown.and_then(|d| d.mode).or(Some(mode_of(monitor))),
                    orientation: shown.map(|d| d.orientation).unwrap_or_default(),
                    hdr: shown.and_then(|d| d.hdr),
                    restore: Some(monitor.restore),
                    monitor_name: monitor.monitor_name.map(|name| name.to_string()),
                }
            })
            .collect())
    }

    /// Kept, and back when Windows starts while the shared settings say
    /// `restore = on`, as by default, with its name. Over Remote Desktop or on
    /// a locked PC too, where Windows then chooses its mode and place.
    fn add(&self, name: Option<&str>) -> Result<u32, Error> {
        let name = name.map(parse_name).transpose()?;
        let mode = DriverMode::new(ADD_MODE.width, ADD_MODE.height, ADD_MODE.hz);
        let restore = vdd_core::settings::Settings::load().restore;
        let monitor = open()?
            .plug(mode, Lifetime::Kept, restore, None, name)
            .map_err(refused)?;
        Ok(u32::from(monitor.slot))
    }

    /// Plugged again with an EDID showing the name, so Windows takes it for
    /// another monitor: its place, turn and primary are put back, its scale
    /// starts afresh.
    fn rename(&self, display: &VirtualDisplay, name: Option<&str>) -> Result<(), Error> {
        let slot = u8::try_from(display.index).map_err(|_| Error::NotFound(display.index))?;
        let name = name.map(parse_name).transpose()?;
        open()?.rename(slot, name).map(drop).map_err(refused)
    }

    fn remove(&self, index: u32) -> Result<(), Error> {
        let slot = u8::try_from(index).map_err(|_| Error::NotFound(index))?;
        open()?.unplug(slot).map_err(refused)
    }

    fn turn_on(&self, display: &VirtualDisplay) -> Result<(), Error> {
        let slot = u8::try_from(display.index).map_err(|_| Error::NotFound(display.index))?;
        open()?.turn_on(slot).map(drop).map_err(refused)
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
            .set_mode(slot, DriverMode::new(width, height, wanted.hz))
            .map(drop)
            .map_err(|refusal| match refusal {
                Refusal::Mode | Refusal::Display(_) => Error::ModeRefused,
                other => refused(other),
            })
    }

    fn saved_gpu(&self) -> String {
        let choice = match file::read() {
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
        Some(GpuChoice::Exact(gpu)) => named_gpus()
            .find(|(_, numbers)| *numbers == gpu)
            .map_or_else(
                || format!("{:04X}:{:04X}", gpu.vendor, gpu.device),
                |(name, _)| name,
            ),
    }
}

/// What the controller refused, as a person reads it.
fn refused(refusal: Refusal) -> Error {
    let text = match refusal {
        Refusal::Full => return Error::Full(MAX_MONITORS),
        Refusal::NoDesktop => return Error::NoDesktop,
        Refusal::NoMonitor => "No display at that slot.".into(),
        Refusal::Absent => "The driver is not installed or not started.".into(),
        // Zero: an answer no protocol of ours gives, an older driver's.
        Refusal::Version(version) if version < VERSION => return Error::Outdated,
        Refusal::Version(version) => {
            format!("The driver speaks protocol {version}, newer than this program's.")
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
        Refusal::Linked => {
            "The driver's settings folder is a link to another place, so nothing was written: \
             delete it, then run 'vdd driver install' as administrator to make it again."
                .into()
        }
        Refusal::NoNameField => {
            "The EDID the driver shows has no field for a name: set another EDID, or none.".into()
        }
        Refusal::NoFrames => "The driver is older than direct frames.".into(),
        Refusal::Io(code) => format!("The driver answered error {code}."),
    };
    Error::Failed(text)
}

#[cfg(test)]
mod tests {
    use vdd_core::sunshine;

    use super::*;

    /// **People have put these into Sunshine.** A driver whose EDID is another
    /// one changes them, and Sunshine then streams the main screen instead.
    #[test]
    fn our_displays_keep_the_ids_that_sunshine_knows_them_by() {
        let ids = |edid: Edid| {
            [0u8, 1].map(|slot| {
                let connector = 0x100 + u32::from(slot);
                sunshine::id_of(
                    edid.for_slot(slot).as_slice(),
                    &format!(r"DISPLAY\{MONITOR_ID}\1&28A6823A&0&UID{connector}"),
                )
                .expect("an ID")
            })
        };
        assert_eq!(
            ids(Edid::own_hdr()),
            [
                "{73705d64-8b0f-5801-a7e9-5a5288d2ba74}",
                "{fdb4b9d4-bdd9-511a-b498-33fc968192e1}",
            ]
        );
        // Before Windows 11 23H2.
        assert_eq!(
            ids(Edid::own()),
            [
                "{d486207f-c619-5659-b76a-392843abbfcf}",
                "{3d3f05ca-5b85-515f-b7e3-29a50d73ac25}",
            ]
        );
    }
}

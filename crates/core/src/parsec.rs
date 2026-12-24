//! Parsec VDD as a [`Driver`], behaving as v1 did.

/// The settings the driver reads from the registry: its custom modes, for each
/// display plugged, and its parent GPU, when its adapter starts. Saving them
/// needs administrator rights.
pub use parsec_vdd::registry::{
    CustomMode, MAX_CUSTOM_MODES, custom_modes, parent_gpu_vendor, set_custom_modes,
    set_parent_gpu_vendor,
};
use parsec_vdd::{ADAPTER_NAME, HARDWARE_ID, INDEX_BASE, MAX_DISPLAYS, MONITOR_ID, Vdd};

use crate::display;
use crate::driver::{
    DeviceState, Driver, DriverKind, DriverStatus, Error, GpuApplied, GpuTarget, VirtualDisplay,
};
use crate::gpu::{Gpu, vendor};
use crate::keeper;
use crate::mode::ModeChange;
use crate::pnp;
use crate::topology::{self, Before, Settled};

/// Parsec VDD.
#[derive(Debug, Default, Clone, Copy)]
pub struct Parsec;

/// Wait for the display just added at `index` and have it on, with a picture
/// of its own ([`Before::settle`]). Our own driver's controller does as much.
pub fn settle(before: &Before, index: u32) -> std::io::Result<Settled> {
    before.settle(MONITOR_ID, INDEX_BASE + index)
}

impl Driver for Parsec {
    fn kind(&self) -> DriverKind {
        DriverKind::Parsec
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

    /// The version as v1 showed it: 0.45 for driver 0.45.0.0.
    fn status(&self) -> DriverStatus {
        let mut status = pnp::device_status(HARDWARE_ID);
        status.version = status
            .version
            .map(|version| version.split('.').take(2).collect::<Vec<_>>().join("."));
        status
    }

    fn max_displays(&self) -> usize {
        MAX_DISPLAYS
    }

    fn displays(&self) -> Result<Vec<VirtualDisplay>, Error> {
        Ok(display::all(&[MONITOR_ID])
            .into_iter()
            .filter(|d| d.monitor_id.eq_ignore_ascii_case(MONITOR_ID))
            .map(|d| VirtualDisplay {
                driver: DriverKind::Parsec,
                index: d.address.wrapping_sub(INDEX_BASE),
                device_name: d.device_name,
                number: d.number,
                monitor_id: d.monitor_id,
                active: d.active,
                primary: d.primary,
                mode: d.mode,
                orientation: d.orientation,
                hdr: d.hdr,
                restore: None,
                monitor_name: None,
            })
            .collect())
    }

    /// Refused unless something pings: a display added with nothing pinging
    /// is gone about a second later. A name is refused: the EDID is mm.dll's.
    fn add(&self, name: Option<&str>) -> Result<u32, Error> {
        if name.is_some() {
            return Err(Error::Unnamed);
        }
        if self.displays()?.len() >= MAX_DISPLAYS {
            return Err(Error::Full(MAX_DISPLAYS));
        }
        let vdd = open()?;
        if !keeper::running() {
            return Err(Error::NoKeeper);
        }
        vdd.add()
            .map_err(|error| Error::Failed(format!("Failed to add a virtual display ({error}).")))
    }

    fn remove(&self, index: u32) -> Result<(), Error> {
        open()?.remove(index).map_err(|error| {
            Error::Failed(format!(
                "Failed to remove the display at index {index} ({error})."
            ))
        })
    }

    /// Its EDID is mm.dll's, whose name no one sets.
    fn rename(&self, _: &VirtualDisplay, _: Option<&str>) -> Result<(), Error> {
        Err(Error::Unnamed)
    }

    fn turn_on(&self, display: &VirtualDisplay) -> Result<(), Error> {
        if !topology::may_arrange() {
            return Err(Error::NoDesktop);
        }
        topology::turn_on(MONITOR_ID, INDEX_BASE + display.index).map_err(|error| {
            Error::Failed(format!(
                "Failed to turn on the display at index {} ({error}).",
                display.index
            ))
        })
    }

    fn set_mode(&self, display: &VirtualDisplay, change: ModeChange) -> Result<(), Error> {
        if !topology::may_arrange() {
            return Err(Error::NoDesktop);
        }
        let name = if display.active {
            Some(display.device_name.clone())
        } else {
            self.turn_on(display)?;
            // It has a name on the desktop only now.
            self.displays()?
                .into_iter()
                .find(|now| now.index == display.index && now.active)
                .map(|now| now.device_name)
        };
        match name {
            Some(name) if display::change(&name, change.size, change.hz, None) => Ok(()),
            _ => Err(Error::ModeRefused),
        }
    }

    fn saved_gpu(&self) -> String {
        let vendor = match parsec_vdd::registry::parent_gpu_vendor() {
            None => "Auto".to_string(),
            Some(id) => vendor::name(id).map_or_else(|| format!("{id:04X}"), str::to_string),
        };
        format!("Parent GPU, used when the driver starts: {vendor}")
    }

    /// Live, through the driver's GPU request; it lasts until the adapter restarts.
    fn set_gpu(&self, target: &GpuTarget, gpus: &[Gpu]) -> Result<GpuApplied, Error> {
        let gpu = match target {
            GpuTarget::Gpu(gpu) => gpu,
            // The first of that vendor in DXGI's order, as the driver picks
            // for a saved parent GPU.
            GpuTarget::Maker(maker) => {
                gpus.iter()
                    .find(|gpu| gpu.vendor_id == u32::from(*maker))
                    .ok_or_else(|| Error::Failed("No GPU of that vendor is found.".into()))?
            }
            // The driver can be told a GPU, never told to forget one.
            GpuTarget::Auto => {
                return Err(Error::Failed(
                    "'auto' can't be set live. Choose Auto as the parent GPU in the app; \
                     it applies when the driver restarts."
                        .into(),
                ));
            }
            GpuTarget::PowerSaving => {
                return Err(Error::Failed(
                    "'igpu' is parsec-idd's; for Parsec VDD, name the GPU by its number.".into(),
                ));
            }
        };
        open()?
            .set_render_adapter(gpu.luid)
            .map_err(|_| Error::Failed(format!("Failed to switch to {}.", gpu.name)))?;
        Ok(GpuApplied { saved: false })
    }
}

/// The driver, open, as v1's `PrepareVdd` checked it.
fn open() -> Result<Vdd, Error> {
    match pnp::device_status(HARDWARE_ID).state {
        DeviceState::Ok => Vdd::open().map_err(|_| Error::Open),
        DeviceState::NotInstalled => Err(Error::NotInstalled),
        state => Err(Error::NotOk(state)),
    }
}

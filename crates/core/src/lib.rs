//! Driver-neutral virtual display plumbing for ParsecDisplay and `vdd`: the
//! interface each driver implements, the desktop's displays and their modes,
//! and the GPUs.

pub mod driver;
pub mod gpu;
pub mod mode;
pub mod settings;

#[cfg(windows)]
pub mod awake;
#[cfg(windows)]
pub mod display;
#[cfg(windows)]
mod hdr;
#[cfg(windows)]
pub mod keeper;
#[cfg(windows)]
pub mod logfile;
#[cfg(windows)]
pub mod parsec;
#[cfg(windows)]
pub mod pnp;
#[cfg(windows)]
pub mod removal;
#[cfg(windows)]
pub mod standby;
#[cfg(windows)]
pub mod sunshine;
#[cfg(windows)]
pub mod topology;
#[cfg(windows)]
pub mod upkeep;
#[cfg(windows)]
mod wide;

pub use driver::{
    DeviceState, Driver, DriverKind, DriverStatus, Error, GpuApplied, GpuTarget, VirtualDisplay,
};
pub use gpu::Gpu;
pub use mode::{Mode, ModeChange, Orientation};

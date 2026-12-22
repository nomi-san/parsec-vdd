//! The adapter and its monitors: the slots, plugging, unplugging and
//! replugging, the file's settings, and the modes the system asks for
//!.
//!
//! **No framework call is made with the lock held.** Creating a monitor makes
//! the system ask for its modes, its departure can unassign its swapchain, and
//! a swapchain's teardown can call back again on another thread; each of those
//! takes the lock, so every call that can lead to one is made between two
//! holds of it.
//!
//! **An assignment and an unassignment of one monitor can run at once**: the
//! system assigns a swapchain on its own thread -- after a mode change, a game
//! leaving exclusive fullscreen -- while a departure on another unassigns it.
//! The unassignment waits for the assignment to end, so the worker it stops is
//! the one the assignment started; the system deletes the swapchain after the
//! unassignment returns, so no worker may still be on it by then.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;

use log::{info, warn};
use parsec_idd_proto::control::{AskFrames, Channel, Entry, Lifetime, List, Plug, Plugged};
use parsec_idd_proto::edid::{Edid, Name};
use parsec_idd_proto::frames::Monitor;
use parsec_idd_proto::modes::{Mode, ModeList};
use parsec_idd_proto::settings::{GpuChoice, Settings};
use parsec_idd_proto::{DEVICE, FRAMES_FOR_ALL, MAX_MONITORS, PROVIDER, SWITCHES, container_id};
use vdd_core::gpu::{Gpu, Order, in_order};
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW};

use crate::ffi::{
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL, GUID, IDARG_IN_ADAPTER_INIT,
    IDARG_IN_ADAPTERSETRENDERADAPTER, IDARG_IN_MONITORCREATE, IDARG_OUT_ADAPTER_INIT,
    IDARG_OUT_MONITORARRIVAL, IDARG_OUT_MONITORCREATE, IDDCX_ADAPTER__, IDDCX_ADAPTER_CAPS,
    IDDCX_ADAPTER_FLAGS_CAN_PROCESS_FP16, IDDCX_ADAPTER_FLAGS_USE_SMALLEST_MODE,
    IDDCX_ENDPOINT_DIAGNOSTIC_INFO, IDDCX_ENDPOINT_VERSION, IDDCX_FEATURE_IMPLEMENTATION_NONE,
    IDDCX_FEATURE_IMPLEMENTATION_SOFTWARE, IDDCX_MONITOR__, IDDCX_MONITOR_DESCRIPTION,
    IDDCX_MONITOR_DESCRIPTION_TYPE_EDID, IDDCX_MONITOR_INFO, IDDCX_TRANSMISSION_TYPE_WIRED_OTHER,
    INDEX_IDDCX_ADAPTER_CAPS, INDEX_IDDCX_ENDPOINT_DIAGNOSTIC_INFO, INDEX_IDDCX_ENDPOINT_VERSION,
    INDEX_IDDCX_MONITOR_DESCRIPTION, INDEX_IDDCX_MONITOR_INFO,
    IddCxAdapterSetRenderAdapterTableIndex, LUID, NTSTATUS, STATUS_ACCESS_DENIED,
    STATUS_DEVICE_BUSY, STATUS_INSUFFICIENT_RESOURCES, STATUS_INVALID_DEVICE_STATE,
    STATUS_INVALID_PARAMETER, STATUS_NOT_SUPPORTED, STATUS_SUCCESS, WDFDEVICE__, WDFFILEOBJECT__,
    idd_adapter_init_async, idd_adapter_set_render_adapter, idd_has, idd_monitor_arrival,
    idd_monitor_create, idd_monitor_departure, idd_size, nt_success, object_attributes,
    wdf_object_delete,
};
use crate::file;
use crate::frames::{self, Readers, Source};
use crate::swapchain::Worker;

/// A framework handle: the name of an object the framework owns.
#[derive(Debug)]
pub(crate) struct Handle<T>(pub(crate) *mut T);

impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self.0, other.0)
    }
}

impl<T> Eq for Handle<T> {}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Handle<T> {}

// SAFETY: a handle is a name for an object the framework owns and
// serialises; passing the name between threads is how its calls are made.
unsafe impl<T> Send for Handle<T> {}

impl<T> Handle<T> {
    pub(crate) const NONE: Self = Self(core::ptr::null_mut());

    pub(crate) fn is_none(self) -> bool {
        self.0.is_null()
    }
}

/// What a monitor's swapchain worker and the list share.
#[derive(Debug, Default)]
pub(crate) struct Stats {
    /// Pictures the system handed over, across every swapchain.
    pub(crate) frames: AtomicU64,
    /// The GPU the last swapchain renders on.
    pub(crate) render_luid: AtomicU64,
    /// A swapchain is assigned and its device set.
    pub(crate) assigned: AtomicBool,
    /// Any program could open the buffers Windows draws in
    /// ([`Entry::EXPOSED`]).
    pub(crate) exposed: AtomicBool,
    /// The mode the system committed is an HDR one.
    pub(crate) hdr: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Free,
    Arriving,
    Live,
    /// Departed for a replug and arriving again: the slot stays taken.
    Replugging,
    Departing,
}

/// The last number given to a monitor.
static NUMBER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
struct Slot {
    phase: Phase,
    /// Another for each monitor plugged, which one plugged again keeps: what
    /// a program that reads its frames tells it by.
    number: u64,
    monitor: Handle<IDDCX_MONITOR__>,
    /// The handle that plugged it, whose end unplugs it; none for a kept one.
    owner: Handle<WDFFILEOBJECT__>,
    kept: bool,
    restore: bool,
    /// Its handle ended while it arrived: the plug departs it once it has.
    orphaned: bool,
    modes: Option<ModeList>,
    committed: Option<Mode>,
    /// Its EDID as plugged, before any name: what a name is put into, and
    /// what shows the EDID's own name.
    base: Edid,
    /// The name it was given, which its EDID shows; the EDID's own when none.
    name: Option<Name>,
    os_target_id: u32,
    os_adapter_luid: u64,
    stats: Arc<Stats>,
    worker: Option<Worker>,
    /// Its monitor is departing: a swapchain assigned to it meanwhile goes
    /// with the monitor and gets no worker.
    leaving: bool,
    /// The thread assigning its monitor a swapchain, while one is.
    assigning: Option<ThreadId>,
}

impl Slot {
    fn free() -> Self {
        Self {
            phase: Phase::Free,
            number: 0,
            monitor: Handle::NONE,
            owner: Handle::NONE,
            kept: false,
            restore: false,
            orphaned: false,
            modes: None,
            committed: None,
            base: Edid::own(),
            name: None,
            os_target_id: 0,
            os_adapter_luid: 0,
            stats: Arc::default(),
            worker: None,
            leaving: false,
            assigning: None,
        }
    }

    /// Whether `asker` may unplug or replug it: its own handle, or anyone
    /// for a kept one.
    fn answers_to(&self, asker: Handle<WDFFILEOBJECT__>) -> bool {
        self.kept || self.owner == asker
    }

    /// The monitor, as who reads its frames is told of it.
    fn told(&self) -> Monitor {
        Monitor {
            number: self.number,
            os_target_id: self.os_target_id,
            os_adapter_luid: self.os_adapter_luid,
        }
    }
}

#[derive(Debug)]
struct State {
    adapter: Handle<IDDCX_ADAPTER__>,
    ready: bool,
    /// The file as last read.
    settings: Settings,
    /// The GPU last named, so naming it again -- which re-creates every
    /// swapchain -- is skipped.
    named: Option<u64>,
    slots: [Slot; MAX_MONITORS],
}

impl State {
    fn new() -> Self {
        Self {
            adapter: Handle::NONE,
            ready: false,
            settings: Settings::default(),
            named: None,
            slots: core::array::from_fn(|_| Slot::free()),
        }
    }
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

/// Notified, with the state's lock, whenever an assignment ends.
static ASSIGNED: Condvar = Condvar::new();

/// The state. A thread that panicked holding it ended the process, so a
/// poisoned lock is still a consistent one.
fn lock() -> MutexGuard<'static, State> {
    STATE
        .get_or_init(|| Mutex::new(State::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Each slot's EDID, where the system reads it: the system may read a
/// description after the call that handed it over, so it lives as long as
/// the driver. **A slot's is written only under the lock and only while the
/// slot has no monitor**, and read only under the lock, so no description the
/// system holds ever changes under it.
struct Edids([UnsafeCell<Edid>; MAX_MONITORS]);

// SAFETY: every access is under the state's lock, by the rule above.
unsafe impl Sync for Edids {}
// SAFETY: as above.
unsafe impl Send for Edids {}

fn edids() -> &'static Edids {
    static EDIDS: OnceLock<Edids> = OnceLock::new();
    EDIDS.get_or_init(|| Edids(core::array::from_fn(|_| UnsafeCell::new(Edid::own()))))
}

/// Set a slot's EDID. The caller holds the lock, and the slot has no monitor.
fn set_edid(_held: &State, slot: usize, edid: Edid) {
    if let Some(cell) = edids().0.get(slot) {
        // SAFETY: the lock is held and nothing reads this slot's EDID while
        // it has no monitor.
        unsafe { *cell.get() = edid };
    }
}

/// A slot's EDID. The caller holds the lock.
fn edid_of(_held: &State, slot: usize) -> Option<Edid> {
    // SAFETY: the lock is held, and writes take it too.
    edids().0.get(slot).map(|cell| unsafe { *cell.get() })
}

/// Where a slot's EDID bytes sit in their cell, and how many, for the system
/// to read after the call that hands them over. The caller holds the lock.
fn edid_bytes(_held: &State, slot: usize) -> Option<(*const u8, usize)> {
    let cell = edids().0.get(slot)?;
    // SAFETY: the lock is held, and writes take it too; the cell is static,
    // so the bytes stay where they are.
    let bytes = unsafe { (*cell.get()).as_slice() };
    Some((bytes.as_ptr(), bytes.len()))
}

pub(crate) fn guid(id: parsec_idd_proto::Guid) -> GUID {
    GUID {
        Data1: id.data1,
        Data2: id.data2,
        Data3: id.data3,
        Data4: id.data4,
    }
}

pub(crate) fn luid_value(luid: LUID) -> u64 {
    u64::from(luid.LowPart) | (u64::from(u32::from_ne_bytes(luid.HighPart.to_ne_bytes())) << 32)
}

fn luid_of(value: u64) -> LUID {
    LUID {
        LowPart: u32::try_from(value & 0xffff_ffff).unwrap_or(0),
        HighPart: i32::from_ne_bytes(u32::try_from(value >> 32).unwrap_or(0).to_ne_bytes()),
    }
}

/// A new device in this host process: nothing of a previous one carries over,
/// and who reads a monitor's frames is told that it's gone.
pub(crate) fn reset() {
    let mut state = lock();
    *state = State::new();
    for (index, slot) in state.slots.iter().enumerate() {
        frames::say(index, &slot.told());
    }
}

const fn wide<const N: usize>(text: &str) -> [u16; N] {
    let bytes = text.as_bytes();
    let mut out = [0u16; N];
    let mut i = 0;
    while i < bytes.len() && i + 1 < N {
        out[i] = bytes[i] as u16;
        i += 1;
    }
    out
}

/// The adapter's maker and its name.
static NAME: [u16; PROVIDER.len() + 1] = wide(PROVIDER);
static MODEL: [u16; DEVICE.len() + 1] = wide(DEVICE);

/// Initialise the adapter, once per device: the device's first power-up.
pub(crate) fn start_adapter(device: Handle<WDFDEVICE__>) -> NTSTATUS {
    if !lock().adapter.is_none() {
        return STATUS_SUCCESS;
    }
    let mut version = IDDCX_ENDPOINT_VERSION {
        Size: idd_size::<IDDCX_ENDPOINT_VERSION>(INDEX_IDDCX_ENDPOINT_VERSION),
        MajorVer: 0,
        MinorVer: 1,
        ..Default::default()
    };
    let mut caps = IDDCX_ADAPTER_CAPS {
        Size: idd_size::<IDDCX_ADAPTER_CAPS>(INDEX_IDDCX_ADAPTER_CAPS),
        // Without it the system sometimes refuses a monitor, and a desktop
        // smaller than the mode is scaled rather than given a mode of its own.
        Flags: IDDCX_ADAPTER_FLAGS_USE_SMALLEST_MODE
            | if crate::driver::hdr() {
                // HDR where the class can, which also obliges the callbacks
                // the device registered and a gamma ramp.
                IDDCX_ADAPTER_FLAGS_CAN_PROCESS_FP16
            } else {
                0
            },
        MaxMonitorsSupported: u32::try_from(MAX_MONITORS).unwrap_or(1),
        EndPointDiagnostics: IDDCX_ENDPOINT_DIAGNOSTIC_INFO {
            Size: idd_size::<IDDCX_ENDPOINT_DIAGNOSTIC_INFO>(INDEX_IDDCX_ENDPOINT_DIAGNOSTIC_INFO),
            TransmissionType: IDDCX_TRANSMISSION_TYPE_WIRED_OTHER,
            pEndPointFriendlyName: NAME.as_ptr(),
            pEndPointModelName: MODEL.as_ptr(),
            pEndPointManufacturerName: NAME.as_ptr(),
            pHardwareVersion: &raw mut version,
            pFirmwareVersion: &raw mut version,
            GammaSupport: if crate::driver::hdr() {
                IDDCX_FEATURE_IMPLEMENTATION_SOFTWARE
            } else {
                IDDCX_FEATURE_IMPLEMENTATION_NONE
            },
        },
        // One picture again after the desktop stills; the host's own clock
        // makes any more it wants.
        StaticDesktopReencodeFrameCount: 1,
        ..Default::default()
    };
    let mut attributes = object_attributes();
    let args = IDARG_IN_ADAPTER_INIT {
        WdfDevice: device.0,
        pCaps: &raw mut caps,
        ObjectAttributes: &raw mut attributes,
    };
    let mut out = IDARG_OUT_ADAPTER_INIT::default();
    // SAFETY: live arguments for the call; the class copies the capabilities.
    let status = unsafe { idd_adapter_init_async(&raw const args, &raw mut out) };
    if !nt_success(status) {
        warn!("adapter init refused, status={:#x}", status_word(status));
        return status;
    }
    lock().adapter = Handle(out.AdapterObject);
    info!("adapter init started");
    STATUS_SUCCESS
}

/// The class's word on the adapter's initialisation. Once ready, the file
/// is read, the GPU named and the kept monitors it lists plugged, in that
/// order: the GPU before any monitor, as the class asks.
pub(crate) fn adapter_ready(status: NTSTATUS) {
    if !nt_success(status) {
        warn!("adapter init failed, status={:#x}", status_word(status));
        return;
    }
    // Without the file nothing says which monitors were kept: the defaults.
    let settings = read_settings().unwrap_or_default();
    let adapter = {
        let mut state = lock();
        state.ready = true;
        state.settings = settings;
        state.adapter
    };
    info!("adapter ready");
    name_gpu(adapter, settings.gpu);
    restore(&settings);
}

/// The file, read and logged: the defaults where there is none, and nothing
/// where it's there but can't be read.
fn read_settings() -> Option<Settings> {
    let (settings, skipped) = match file::read() {
        Ok(Some(read)) => read,
        Ok(None) => {
            info!("no settings file, the defaults");
            return Some(Settings::default());
        }
        Err(error) => {
            warn!("the settings file can't be read: {error}");
            return None;
        }
    };
    info!(
        "settings read, gpu={} modes={} restore={} names={} edid={} skipped={skipped}",
        settings
            .gpu
            .map_or_else(|| "auto".to_string(), |choice| choice.to_string()),
        settings.modes().len(),
        settings.restore.iter().filter(|m| m.is_some()).count(),
        settings.names.iter().filter(|n| n.is_some()).count(),
        if settings.edid.is_some() {
            "dumped"
        } else {
            "own"
        },
    );
    Some(settings)
}

/// Name the GPU the system renders on: the first hardware GPU the file's
/// choice takes, in the order it says, else the first in the system's
/// high-performance order.
fn name_gpu(adapter: Handle<IDDCX_ADAPTER__>, gpu: Option<GpuChoice>) {
    if !idd_has(IddCxAdapterSetRenderAdapterTableIndex) {
        info!("this class names no render GPU (before IddCx 1.4): Windows picks it");
        return;
    }
    let order = if gpu.is_some_and(GpuChoice::power_saving) {
        Order::Power
    } else {
        Order::Performance
    };
    let takes = |gpu: GpuChoice, found: &Gpu| match (
        u16::try_from(found.vendor_id),
        u16::try_from(found.device_id),
    ) {
        (Ok(vendor), Ok(device)) => gpu.takes(vendor, device),
        _ => false,
    };
    let named = gpu.and_then(|gpu| in_order(order).into_iter().find(|found| takes(gpu, found)));
    if let (Some(gpu), None) = (gpu, &named) {
        warn!("the file's GPU {gpu} is not here, the high-performance one instead");
    }
    let Some(chosen) = named.or_else(|| in_order(Order::Performance).into_iter().next()) else {
        warn!("no hardware GPU, the system chooses");
        return;
    };
    let luid = chosen.luid.cast_unsigned();
    if lock().named.replace(luid) == Some(luid) {
        return;
    }
    let args = IDARG_IN_ADAPTERSETRENDERADAPTER {
        PreferredRenderAdapter: luid_of(luid),
    };
    // SAFETY: the adapter the class made for this driver; live arguments.
    unsafe { idd_adapter_set_render_adapter(adapter.0, &raw const args) };
    info!(
        "render GPU asked, {:04x}:{:04x} '{}' {luid:#x}",
        chosen.vendor_id, chosen.device_id, chosen.name
    );
}

/// Plug the kept monitors the file lists, each at its slot.
fn restore(settings: &Settings) {
    for (slot, mode) in settings.restore.iter().enumerate() {
        let (Some(mode), Ok(slot)) = (mode, u8::try_from(slot)) else {
            continue;
        };
        let plug = Plug {
            mode: *mode,
            lifetime: Lifetime::Kept,
            restore: true,
            slot: Some(slot),
            name: settings.names.get(usize::from(slot)).copied().flatten(),
        };
        let plugged = plug_monitor(Handle::NONE, plug).or_else(|status| {
            // A name the EDID can't carry -- one dumped since -- brings the
            // monitor back without it rather than not at all.
            if status != STATUS_NOT_SUPPORTED || plug.name.is_none() {
                return Err(status);
            }
            warn!("a kept monitor's name doesn't fit the EDID, restored without it, slot={slot}");
            plug_monitor(Handle::NONE, Plug { name: None, ..plug })
        });
        if let Err(status) = plugged {
            warn!(
                "a kept monitor not restored, slot={slot} status={:#x}",
                status_word(status)
            );
        }
    }
}

/// Read the file again, at a controller's word: the GPU at once if it
/// changed, the rest for what is plugged after. A file that can't be read
/// changes nothing, and is answered as busy.
pub(crate) fn reload() -> NTSTATUS {
    let Some(settings) = read_settings() else {
        return STATUS_DEVICE_BUSY;
    };
    let (adapter, ready, gpu_changed) = {
        let mut state = lock();
        let changed = state.settings.gpu != settings.gpu;
        state.settings = settings;
        (state.adapter, state.ready, changed)
    };
    if ready && gpu_changed {
        name_gpu(adapter, settings.gpu);
    }
    STATUS_SUCCESS
}

pub(crate) fn status_word(status: i32) -> u32 {
    u32::from_ne_bytes(status.to_ne_bytes())
}

/// The driver's own EDID: the one telling of HDR where the system can show
/// HDR on our monitors, the block alone on an older system, so that its
/// monitors stay the ones it knew.
fn own_edid() -> Edid {
    if crate::driver::hdr() {
        Edid::own_hdr()
    } else {
        Edid::own()
    }
}

/// A slot's EDID showing `name`, or its own name where none is given; `None`
/// where the EDID has no descriptor to carry one.
fn showing(base: Edid, name: Option<&Name>) -> Option<Edid> {
    match name {
        Some(name) => base.named(name),
        None => Some(base),
    }
}

/// A given name, as a log line ends a plug's words with it.
fn named_in_log(name: Option<&Name>) -> String {
    name.map(|name| format!(" name='{name}'"))
        .unwrap_or_default()
}

fn release_slot(index: usize) {
    let mut state = lock();
    if let Some(slot) = state.slots.get_mut(index) {
        *slot = Slot::free();
        frames::say(index, &slot.told());
    }
}

/// Plug a monitor for `owner` (none for a kept one).
pub(crate) fn plug(owner: Handle<WDFFILEOBJECT__>, plug: Plug) -> Result<Plugged, NTSTATUS> {
    let owner = if plug.lifetime == Lifetime::Kept {
        Handle::NONE
    } else {
        owner
    };
    plug_monitor(owner, plug)
}

fn plug_monitor(owner: Handle<WDFFILEOBJECT__>, plug: Plug) -> Result<Plugged, NTSTATUS> {
    let (adapter, index) = {
        let mut state = lock();
        if !state.ready || state.adapter.is_none() {
            return Err(STATUS_INVALID_DEVICE_STATE);
        }
        let index = match plug.slot {
            Some(slot) => {
                let index = usize::from(slot);
                match state.slots.get(index).map(|s| s.phase) {
                    Some(Phase::Free) => index,
                    Some(_) => return Err(STATUS_DEVICE_BUSY),
                    None => return Err(STATUS_INVALID_PARAMETER),
                }
            }
            None => state
                .slots
                .iter()
                .position(|slot| slot.phase == Phase::Free)
                .ok_or(STATUS_INSUFFICIENT_RESOURCES)?,
        };
        let modes = ModeList::for_plug(plug.mode, state.settings.modes());
        let slot = u8::try_from(index).map_err(|_| STATUS_INSUFFICIENT_RESOURCES)?;
        let base = state.settings.edid.unwrap_or_else(own_edid).for_slot(slot);
        // A name the EDID has no descriptor for is refused, the slot as free
        // as it was.
        let edid = showing(base, plug.name.as_ref()).ok_or(STATUS_NOT_SUPPORTED)?;
        set_edid(&state, index, edid);
        let entry = state
            .slots
            .get_mut(index)
            .ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
        *entry = Slot {
            phase: Phase::Arriving,
            number: NUMBER.fetch_add(1, Ordering::Relaxed) + 1,
            owner,
            kept: plug.lifetime == Lifetime::Kept,
            restore: plug.restore,
            modes: Some(modes),
            base,
            name: plug.name,
            ..Slot::free()
        };
        (state.adapter, index)
    };
    let (monitor, target, luid) = match arrive(adapter, index) {
        Ok(arrived) => arrived,
        Err(status) => {
            release_slot(index);
            return Err(status);
        }
    };
    if settle(index, target, luid) {
        // The handle that asked ended while the monitor arrived.
        depart(index, monitor);
        return Err(STATUS_INVALID_DEVICE_STATE);
    }
    info!(
        "plugged, slot={index} mode={}{} {} target={target} adapter={luid:#018x}",
        plug.mode,
        named_in_log(plug.name.as_ref()),
        if plug.lifetime == Lifetime::Kept {
            if plug.restore {
                "kept, restored"
            } else {
                "kept"
            }
        } else {
            "bound"
        },
    );
    Ok(Plugged {
        slot: u32::try_from(index).unwrap_or(u32::MAX),
        os_target_id: target,
        os_adapter_luid: luid,
    })
}

/// A slot's monitor arrived: live, unless its handle ended meanwhile, which
/// this answers with true and the slot departing.
fn settle(index: usize, target: u32, luid: u64) -> bool {
    let mut state = lock();
    let Some(entry) = state.slots.get_mut(index) else {
        return false;
    };
    entry.os_target_id = target;
    entry.os_adapter_luid = luid;
    frames::say(index, &entry.told());
    if entry.orphaned {
        entry.phase = Phase::Departing;
        return true;
    }
    entry.phase = Phase::Live;
    false
}

/// Create a slot's monitor and make it arrive, with the slot's EDID and its
/// modes already in place. On a failure the slot is the caller's to free.
fn arrive(
    adapter: Handle<IDDCX_ADAPTER__>,
    index: usize,
) -> Result<(Handle<IDDCX_MONITOR__>, u32, u64), NTSTATUS> {
    let slot = u8::try_from(index).map_err(|_| STATUS_INSUFFICIENT_RESOURCES)?;
    let (data, size) = edid_bytes(&lock(), index).ok_or(STATUS_INVALID_PARAMETER)?;
    let mut info = IDDCX_MONITOR_INFO {
        Size: idd_size::<IDDCX_MONITOR_INFO>(INDEX_IDDCX_MONITOR_INFO),
        // As the EDID says.
        MonitorType: DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL,
        ConnectorIndex: u32::from(slot),
        MonitorDescription: IDDCX_MONITOR_DESCRIPTION {
            Size: idd_size::<IDDCX_MONITOR_DESCRIPTION>(INDEX_IDDCX_MONITOR_DESCRIPTION),
            Type: IDDCX_MONITOR_DESCRIPTION_TYPE_EDID,
            DataSize: u32::try_from(size).unwrap_or(0),
            // The EDID's own bytes, in its static cell; they stay put while
            // the slot has a monitor (`Edids`). The system only reads them.
            pData: data.cast_mut().cast(),
        },
        MonitorContainerId: guid(container_id(slot)),
    };
    let mut attributes = object_attributes();
    let args = IDARG_IN_MONITORCREATE {
        ObjectAttributes: &raw mut attributes,
        pMonitorInfo: &raw mut info,
    };
    let mut created = IDARG_OUT_MONITORCREATE::default();
    // SAFETY: live arguments; the description outlives the monitor.
    let status = unsafe { idd_monitor_create(adapter.0, &raw const args, &raw mut created) };
    if !nt_success(status) {
        warn!(
            "monitor create refused, slot={index} status={:#x}",
            status_word(status)
        );
        return Err(status);
    }
    let monitor = Handle(created.MonitorObject);
    // Recorded before the arrival, which can assign a swapchain that has to
    // find its slot.
    if let Some(entry) = lock().slots.get_mut(index) {
        entry.monitor = monitor;
    }
    let mut arrived = IDARG_OUT_MONITORARRIVAL::default();
    // SAFETY: a monitor the class just created.
    let status = unsafe { idd_monitor_arrival(monitor.0, &raw mut arrived) };
    if !nt_success(status) {
        // A monitor that never arrived is the driver's object to delete.
        // SAFETY: the monitor the class created for this driver.
        unsafe { wdf_object_delete(monitor.0.cast()) };
        if let Some(entry) = lock().slots.get_mut(index) {
            entry.monitor = Handle::NONE;
        }
        warn!(
            "monitor arrival refused, slot={index} status={:#x}",
            status_word(status)
        );
        return Err(status);
    }
    Ok((
        monitor,
        arrived.OsTargetId,
        luid_value(arrived.OsAdapterLuid),
    ))
}

/// Unplug a monitor: one `asker` plugged, or a kept one.
pub(crate) fn unplug(asker: Handle<WDFFILEOBJECT__>, index: usize) -> Result<(), NTSTATUS> {
    let monitor = {
        let mut state = lock();
        let slot = state.slots.get_mut(index).ok_or(STATUS_INVALID_PARAMETER)?;
        match slot.phase {
            Phase::Live => {}
            Phase::Arriving | Phase::Replugging => return Err(STATUS_DEVICE_BUSY),
            Phase::Free | Phase::Departing => return Err(STATUS_INVALID_PARAMETER),
        }
        if !slot.answers_to(asker) {
            return Err(STATUS_ACCESS_DENIED);
        }
        slot.phase = Phase::Departing;
        slot.monitor
    };
    depart(index, monitor);
    Ok(())
}

/// Plug a monitor again at its slot, held throughout: with a mode its list
/// lacks, first and preferred, the same identity; or showing another name,
/// another monitor to the system.
pub(crate) fn replug(
    asker: Handle<WDFFILEOBJECT__>,
    index: usize,
    mode: Mode,
    name: Option<Name>,
) -> Result<Plugged, NTSTATUS> {
    let (adapter, monitor, edid) = {
        let mut state = lock();
        let slot = state.slots.get_mut(index).ok_or(STATUS_INVALID_PARAMETER)?;
        match slot.phase {
            Phase::Live => {}
            Phase::Arriving | Phase::Replugging => return Err(STATUS_DEVICE_BUSY),
            Phase::Free | Phase::Departing => return Err(STATUS_INVALID_PARAMETER),
        }
        if !slot.answers_to(asker) {
            return Err(STATUS_ACCESS_DENIED);
        }
        // Refused before it departs, where the EDID can't carry the name.
        let edid = showing(slot.base, name.as_ref()).ok_or(STATUS_NOT_SUPPORTED)?;
        slot.phase = Phase::Replugging;
        let monitor = slot.monitor;
        (state.adapter, monitor, edid)
    };
    leave(index, monitor);
    {
        let mut state = lock();
        let list = ModeList::for_plug(mode, state.settings.modes());
        if let Some(slot) = state.slots.get_mut(index) {
            slot.monitor = Handle::NONE;
            slot.modes = Some(list);
            slot.committed = None;
            slot.leaving = false;
            slot.name = name;
        }
        // No monitor now, so its EDID may change: the same bytes for the
        // same name.
        set_edid(&state, index, edid);
    }
    let (monitor, target, luid) = match arrive(adapter, index) {
        Ok(arrived) => arrived,
        Err(status) => {
            release_slot(index);
            warn!("replug failed, the monitor is gone, slot={index}");
            return Err(status);
        }
    };
    if settle(index, target, luid) {
        depart(index, monitor);
        return Err(STATUS_INVALID_DEVICE_STATE);
    }
    info!(
        "replugged, slot={index} mode={mode}{} target={target}",
        named_in_log(name.as_ref())
    );
    Ok(Plugged {
        slot: u32::try_from(index).unwrap_or(u32::MAX),
        os_target_id: target,
        os_adapter_luid: luid,
    })
}

/// Every monitor `owner` plugged: its handle has ended. One still arriving
/// or replugging is left to its plug, which departs it once it has arrived.
pub(crate) fn release_owner(owner: Handle<WDFFILEOBJECT__>) {
    if owner.is_none() {
        return;
    }
    let leaving: Vec<(usize, Handle<IDDCX_MONITOR__>)> = {
        let mut state = lock();
        let mut leaving = Vec::new();
        for (index, slot) in state.slots.iter_mut().enumerate() {
            if slot.kept || slot.owner != owner {
                continue;
            }
            match slot.phase {
                Phase::Live => {
                    slot.phase = Phase::Departing;
                    leaving.push((index, slot.monitor));
                }
                Phase::Arriving | Phase::Replugging => slot.orphaned = true,
                Phase::Free | Phase::Departing => {}
            }
        }
        leaving
    };
    for (index, monitor) in leaving {
        depart(index, monitor);
    }
}

/// A monitor leaves the system and its slot is freed.
fn depart(index: usize, monitor: Handle<IDDCX_MONITOR__>) {
    leave(index, monitor);
    release_slot(index);
    info!("unplugged, slot={index}");
}

/// A monitor leaves the system; its slot stays as it is.
fn leave(index: usize, monitor: Handle<IDDCX_MONITOR__>) {
    // From here an assignment of this monitor starts no worker: the departure
    // takes the swapchain with the monitor.
    if let Some(slot) = lock().slots.get_mut(index) {
        slot.leaving = true;
    }
    // SAFETY: a monitor that arrived and has not departed.
    let status = unsafe { idd_monitor_departure(monitor.0) };
    if !nt_success(status) {
        warn!(
            "departure refused, slot={index} status={:#x}",
            status_word(status)
        );
    }
    // The departure unassigned the swapchain, stopping its worker, or there was
    // none to unassign: a worker still here ended by itself, or never had its
    // swapchain unassigned. Either way the swapchain is gone with the monitor,
    // so the worker is stopped without deleting it again.
    if let Some((_, worker)) = detach_worker(monitor) {
        if worker.running() {
            warn!("a worker outlived its monitor's departure, slot={index}");
        }
        worker.stop_and_leave();
    }
}

/// Every slot, as `asker` sees it.
pub(crate) fn list(asker: Handle<WDFFILEOBJECT__>) -> List {
    let state = lock();
    let mut list = List::default();
    for ((index, slot), entry) in state.slots.iter().enumerate().zip(list.entries.iter_mut()) {
        entry.slot = u32::try_from(index).unwrap_or(u32::MAX);
        if slot.phase == Phase::Free {
            continue;
        }
        let mode = slot
            .committed
            .or(slot.modes.map(|modes| modes.preferred()))
            .unwrap_or_default();
        let flag = |set: bool, bit: u32| if set { bit } else { 0 };
        entry.flags = Entry::IN_USE
            | flag(!slot.kept && slot.owner == asker, Entry::OWNED)
            | flag(
                slot.stats.assigned.load(Ordering::Relaxed),
                Entry::SWAPCHAIN,
            )
            | flag(slot.kept, Entry::KEPT)
            | flag(slot.restore, Entry::RESTORE)
            | flag(slot.stats.exposed.load(Ordering::Relaxed), Entry::EXPOSED);
        entry.width = mode.width;
        entry.height = mode.height;
        entry.refresh_hz = mode.refresh_hz;
        entry.os_target_id = slot.os_target_id;
        entry.os_adapter_luid = slot.os_adapter_luid;
        entry.render_luid = slot.stats.render_luid.load(Ordering::Relaxed);
        entry.frames = slot.stats.frames.load(Ordering::Relaxed);
        entry.name = slot.name;
    }
    list
}

/// Where the switch is that opens the monitors' frames to any program.
static SWITCH: [u16; SWITCHES.len() + 1] = wide(SWITCHES);
static FOR_ALL: [u16; FRAMES_FOR_ALL.len() + 1] = wide(FRAMES_FOR_ALL);

/// Who may read the monitors' frames now: administrators' programs alone, till
/// an administrator turns the switch.
pub(crate) fn readers() -> Readers {
    let (mut on, mut size) = (0u32, size_of::<u32>() as u32);
    // SAFETY: names ended by a zero, and room for a number of the size said.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            SWITCH.as_ptr(),
            FOR_ALL.as_ptr(),
            RRF_RT_REG_DWORD,
            core::ptr::null_mut(),
            (&raw mut on).cast(),
            &raw mut size,
        )
    };
    if read == 0 && on != 0 {
        Readers::Users
    } else {
        Readers::Administrators
    }
}

/// Answer a request for the frames of the monitor at a target.
pub(crate) fn frames(ask: AskFrames) -> Result<Channel, NTSTATUS> {
    let state = lock();
    let (index, slot) = state
        .slots
        .iter()
        .enumerate()
        .find(|(_, slot)| {
            matches!(slot.phase, Phase::Live | Phase::Replugging)
                && slot.os_target_id == ask.os_target_id
                && slot.os_adapter_luid == ask.os_adapter_luid
        })
        .ok_or(STATUS_INVALID_PARAMETER)?;
    // Under the lock, so what it's told of the monitor is not overtaken by
    // the monitor's end.
    frames::ask(index, &slot.told(), readers()).ok_or(STATUS_INSUFFICIENT_RESOURCES)
}

/// The modes of the monitor whose description this is: the slot whose EDID
/// it is, byte for byte.
pub(crate) fn modes_for_description(description: &[u8]) -> Option<ModeList> {
    let state = lock();
    state
        .slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.phase != Phase::Free)
        .find(|(index, _)| {
            edid_of(&state, *index).is_some_and(|edid| edid.as_slice() == description)
        })
        .and_then(|(_, slot)| slot.modes)
}

fn find(state: &State, monitor: Handle<IDDCX_MONITOR__>) -> Option<usize> {
    if monitor.is_none() {
        return None;
    }
    state.slots.iter().position(|slot| slot.monitor == monitor)
}

/// The modes of this monitor.
pub(crate) fn modes_for_monitor(monitor: Handle<IDDCX_MONITOR__>) -> Option<ModeList> {
    let state = lock();
    let index = find(&state, monitor)?;
    state.slots.get(index)?.modes
}

/// The mode the system committed this monitor to. **For another than it had
/// Windows makes other buffers**, its rate alone being another (measured), and
/// not for the same again, as when another display's mode is set.
pub(crate) fn committed(monitor: Handle<IDDCX_MONITOR__>, mode: Mode, hdr: bool) {
    let mut state = lock();
    if let Some(index) = find(&state, monitor) {
        if let Some(slot) = state.slots.get_mut(index) {
            slot.stats.hdr.store(hdr, Ordering::Relaxed);
            if slot.committed.replace(mode) != Some(mode) {
                slot.stats.exposed.store(false, Ordering::Relaxed);
            }
        }
        let hdr = if hdr { ", HDR" } else { "" };
        info!("mode committed, slot={index} mode={mode}{hdr}");
    }
}

/// What an assignment of a monitor may do.
pub(crate) enum Assignment {
    /// Start a worker for the monitor `source` says, reporting into its
    /// counters; `stale` is a worker still there, whose swapchain the system
    /// has taken back without an unassignment here.
    Proceed {
        source: Source,
        stats: Arc<Stats>,
        stale: Option<Worker>,
    },
    /// Not one of these monitors, or one departing.
    Refused,
}

/// Begin assigning this monitor a swapchain on this thread, rendered on the
/// GPU of the LUID `render`. **Every assignment begun is ended**
/// ([`end_assign`]): an unassignment waits for it.
pub(crate) fn begin_assign(monitor: Handle<IDDCX_MONITOR__>, render: u64) -> Assignment {
    let mut state = lock();
    let Some(index) = find(&state, monitor) else {
        return Assignment::Refused;
    };
    let Some(slot) = state.slots.get_mut(index) else {
        return Assignment::Refused;
    };
    if slot.leaving {
        return Assignment::Refused;
    }
    slot.assigning = Some(std::thread::current().id());
    let mode = slot
        .committed
        .or(slot.modes.map(|modes| modes.preferred()))
        .unwrap_or_default();
    Assignment::Proceed {
        source: Source {
            slot: index,
            monitor: slot.number,
            render_luid: render,
            refresh: (mode.refresh_hz, 1),
        },
        stats: Arc::clone(&slot.stats),
        stale: slot.worker.take(),
    }
}

/// End this monitor's assignment, keeping the worker it started. A worker
/// handed back -- this one when the slot has gone, another one there -- is
/// the caller's to stop, outside the lock.
pub(crate) fn end_assign(
    monitor: Handle<IDDCX_MONITOR__>,
    worker: Option<Worker>,
) -> Option<Worker> {
    let mut state = lock();
    let slot = match find(&state, monitor) {
        Some(index) => state.slots.get_mut(index),
        None => None,
    };
    let back = match slot {
        Some(slot) => {
            slot.assigning = None;
            worker.and_then(|worker| slot.worker.replace(worker))
        }
        None => worker,
    };
    drop(state);
    ASSIGNED.notify_all();
    back
}

/// Take this monitor's worker and its slot, the worker to be stopped outside
/// the lock -- **once an assignment of it on another thread has ended**, so
/// the worker taken is the one that assignment started.
pub(crate) fn detach_worker(monitor: Handle<IDDCX_MONITOR__>) -> Option<(usize, Worker)> {
    let mut state = lock();
    let mut waited = false;
    loop {
        let index = find(&state, monitor)?;
        let assigning = state.slots.get(index)?.assigning;
        if assigning.is_some_and(|thread| thread != std::thread::current().id()) {
            waited = true;
            state = ASSIGNED.wait(state).unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        if waited {
            info!("an unassignment waited for the assignment, slot={index}");
        }
        let worker = state.slots.get_mut(index)?.worker.take()?;
        return Some((index, worker));
    }
}

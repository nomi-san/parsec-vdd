//! A monitor's swapchain: the worker that gives it a device and takes its
//! pictures, each shared with who asked for them (`frames`) and finished at
//! once, as the driver shows them nowhere.
//!
//! **The worker makes the device, not the callback.** Windows ends a driver
//! whose assignment or unassignment takes over five seconds, and making a
//! device loads a GPU's whole driver. Until the device is made the worker
//! hasn't touched the swapchain, and an unassignment then takes it back
//! without waiting ([`Shared::take_back_untouched`]).
//!
//! From then on the worker deletes the swapchain on its way out, which has
//! Windows assign another -- **unless Windows has taken it back already**:
//! then it is stopped and leaves the swapchain alone. Its stop is immediate:
//! Windows can't depart a monitor while a picture is held, so the wait for
//! the next picture also waits on the stop. A swapchain's deletion may call
//! the unassignment back on another thread and wait for it, so a worker is
//! taken from its slot under the lock and stopped outside it, where that call
//! finds nothing left to stop. An unassignment waits for an assignment of the
//! same monitor running on another thread (`monitor::detach_worker`). A
//! worker still there when an assignment begins lost its swapchain without an
//! unassignment: it is stopped leaving it, never deleting it inside the
//! assignment, which Windows makes holding a lock a deletion takes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use log::{debug, info, warn};
use parsec_idd_proto::frames::{POINTER_SIDE, Pointer, SHAPE_BYTES, ShapeKind};
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11CreateDevice,
    ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIDevice, IDXGIFactory4,
};
use windows::core::{IUnknown, Interface};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, SetEvent, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    WaitForMultipleObjects, WaitForSingleObject,
};

use crate::ffi::{
    DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_TYPE, DXGI_ERROR_ACCESS_LOST,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    E_PENDING, IDARG_IN_QUERY_HWCURSOR, IDARG_IN_RELEASEANDACQUIREBUFFER2, IDARG_IN_SETSWAPCHAIN,
    IDARG_IN_SETUP_HWCURSOR, IDARG_IN_SWAPCHAINSETDEVICE, IDARG_OUT_QUERY_HWCURSOR,
    IDARG_OUT_QUERY_HWCURSOR3, IDARG_OUT_RELEASEANDACQUIREBUFFER,
    IDARG_OUT_RELEASEANDACQUIREBUFFER2, IDDCX_CURSOR_CAPS, IDDCX_CURSOR_SHAPE_INFO,
    IDDCX_CURSOR_SHAPE_TYPE_ALPHA, IDDCX_CURSOR_SHAPE_TYPE_MASKED_COLOR,
    IDDCX_HDR10_FRAME_METADATA_TYPE_NEW, IDDCX_HDR10_FRAME_METADATA_TYPE_UNCHANGED,
    IDDCX_HDR10_METADATA, IDDCX_METADATA2, IDDCX_METADATA2_VALID_FLAGS_HDR10METADATA,
    IDDCX_MONITOR, IDDCX_MONITOR__, IDDCX_SWAPCHAIN__, IDDCX_XOR_CURSOR_SUPPORT_FULL,
    INDEX_IDARG_IN_RELEASEANDACQUIREBUFFER2, INDEX_IDDCX_CURSOR_CAPS, INDEX_IDDCX_METADATA2,
    NTSTATUS, STATUS_GRAPHICS_INDIRECT_DISPLAY_ABANDON_SWAPCHAIN, STATUS_SUCCESS,
    idd_monitor_query_hardware_cursor, idd_monitor_query_hardware_cursor3,
    idd_monitor_setup_hardware_cursor, idd_size, idd_swapchain_finished_processing_frame,
    idd_swapchain_release_and_acquire_buffer, idd_swapchain_release_and_acquire_buffer2,
    idd_swapchain_set_device, nt_success, wdf_object_delete,
};
use crate::frames::{self, Meta, Sharing, Source};
use crate::monitor::{self, Handle, Stats, status_word};

/// How long the worker waits for a picture before asking again, as the
/// class's own sample does.
const WAIT_MS: u32 = 17;

/// The white of SDR content where HDR is off, in nits.
const SDR_WHITE: u32 = 80;

/// An event the worker waits on, closed when dropped.
#[derive(Debug)]
struct Event(HANDLE);

// SAFETY: an event is a kernel object any thread may signal or wait on.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

impl Event {
    fn new(manual: bool) -> Option<Self> {
        // SAFETY: no name and no security attributes.
        let handle =
            unsafe { CreateEventW(core::ptr::null(), i32::from(manual), 0, core::ptr::null()) };
        (!handle.is_null()).then_some(Self(handle))
    }

    fn set(&self) {
        // SAFETY: a live event.
        unsafe { SetEvent(self.0) };
    }

    fn is_set(&self) -> bool {
        // SAFETY: a live event, not waited on.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: an event this owns.
        unsafe { CloseHandle(self.0) };
    }
}

/// Whose the swapchain is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// The worker's to take, once its device is made.
    Untouched,
    /// The worker uses it, and is done with it only as its thread ends.
    Worker,
    /// Windows took it back before the worker touched it: it never may.
    Windows,
}

/// What a worker and the callbacks that stop it share.
#[derive(Debug)]
struct Shared {
    stop: Event,
    hold: Mutex<Hold>,
    /// Set before the stop when Windows has taken the swapchain back: the
    /// worker then leaves it undeleted.
    left: AtomicBool,
    /// Set by the worker once it is done with its swapchain.
    ended: AtomicBool,
}

impl Shared {
    /// Take the swapchain if it's still `Untouched`, for `by`: whether it was.
    fn take(&self, by: Hold) -> bool {
        let mut hold = self.hold.lock().unwrap_or_else(PoisonError::into_inner);
        let free = *hold == Hold::Untouched;
        if free {
            *hold = by;
        }
        free
    }

    /// Windows has the swapchain back from a worker that never touched it,
    /// which then needn't be waited for.
    fn take_back_untouched(&self) -> bool {
        self.take(Hold::Windows)
    }
}

/// A running swapchain worker.
#[derive(Debug)]
pub(crate) struct Worker {
    thread: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl Worker {
    fn start(
        source: Source,
        monitor: Handle<IDDCX_MONITOR__>,
        args: &IDARG_IN_SETSWAPCHAIN,
        stats: Arc<Stats>,
    ) -> Result<Self, NTSTATUS> {
        let slot = source.slot;
        let render = args.RenderAdapterLuid;
        stats
            .render_luid
            .store(monitor::luid_value(render), Ordering::Relaxed);
        let shared = Arc::new(Shared {
            stop: Event::new(true).ok_or(STATUS_GRAPHICS_INDIRECT_DISPLAY_ABANDON_SWAPCHAIN)?,
            hold: Mutex::new(Hold::Untouched),
            left: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        });
        let run = Run {
            source,
            monitor,
            swapchain: Handle(args.hSwapChain),
            next: Handle(args.hNextSurfaceAvailable.cast()),
            render: LUID {
                LowPart: render.LowPart,
                HighPart: render.HighPart,
            },
            shared: Arc::clone(&shared),
            hdr: stats.hdr.load(Ordering::Relaxed),
            stats,
        };
        let thread = std::thread::Builder::new()
            .name(format!("swapchain-{slot}"))
            .spawn(move || run.run())
            .map_err(|_| STATUS_GRAPHICS_INDIRECT_DISPLAY_ABANDON_SWAPCHAIN)?;
        info!(
            "swapchain assigned, slot={slot} render={:#x}",
            monitor::luid_value(render)
        );
        Ok(Self {
            thread: Some(thread),
            shared,
        })
    }

    /// Stop the worker. One that has its swapchain is waited for until it has
    /// deleted it -- unless this is the worker's own thread, called back from
    /// that deletion. One that hasn't is let go: its thread ends by itself.
    pub(crate) fn stop(mut self) {
        self.shared.stop.set();
        let Some(thread) = self.thread.take() else {
            return;
        };
        if self.shared.take_back_untouched() || thread.thread().id() == std::thread::current().id()
        {
            return;
        }
        let _ = thread.join();
    }

    /// Whether the worker is still on its swapchain: one that ended by itself
    /// -- its swapchain refused its device or was lost -- deleted the
    /// swapchain then, though its thread may not have returned yet.
    pub(crate) fn running(&self) -> bool {
        // Acquire: pairs with the worker's release once it is done.
        !self.shared.ended.load(Ordering::Acquire)
    }

    /// Stop the worker, which leaves its swapchain undeleted: Windows has
    /// taken it back already, with its monitor or after an unassignment that
    /// found no worker. A worker that ended by itself deleted it before.
    pub(crate) fn stop_and_leave(self) {
        // Release: read by the worker after its stop, which is set after this.
        self.shared.left.store(true, Ordering::Release);
        self.stop();
    }
}

/// A device on the GPU Windows renders the monitor on, whatever kind it is.
fn device_on(render: LUID) -> windows::core::Result<ID3D11Device> {
    let mut device = None;
    // SAFETY: a plain factory; an explicit adapter takes the unknown driver
    // type; the out parameter takes the device.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
        let adapter: IDXGIAdapter = factory.EnumAdapterByLuid(render)?;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    device.ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
}

struct Run {
    source: Source,
    monitor: Handle<IDDCX_MONITOR__>,
    swapchain: Handle<IDDCX_SWAPCHAIN__>,
    next: Handle<core::ffi::c_void>,
    render: LUID,
    shared: Arc<Shared>,
    /// HDR is on: the mode was committed before the swapchain was assigned.
    hdr: bool,
    stats: Arc<Stats>,
}

/// The white of SDR content, from what Windows says of it. **With HDR off it
/// says the level the person set for HDR all the same**, which isn't in force.
fn white(hdr: bool, said: u32) -> u32 {
    if hdr { said } else { SDR_WHITE }
}

impl Run {
    fn run(self) {
        let slot = self.source.slot;
        // Above normal work, below the compositor's, so a picture is handed
        // back in time beside busy threads.
        // SAFETY: the calling thread's own pseudo-handle.
        if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) } == 0 {
            warn!("the swapchain thread's priority was not raised, slot={slot}");
        }
        let device = device_on(self.render);
        if self.shared.take(Hold::Worker) {
            match &device {
                Ok(device) => self.work(device),
                Err(error) => warn!("no device on the render adapter, slot={slot}: {error}"),
            }
            // Acquire: pairs with the release in `stop_and_leave`, before the
            // stop this worker has seen.
            if self.shared.left.load(Ordering::Acquire) {
                info!("swapchain left to Windows, slot={slot}");
            } else {
                // SAFETY: the swapchain this worker took, deleted once, on its
                // way out, and not taken back by Windows.
                unsafe { wdf_object_delete(self.swapchain.0.cast()) };
            }
        } else {
            info!("swapchain taken back before its device was made, slot={slot}");
        }
        // Release: the swapchain's deletion happens before this is seen.
        self.shared.ended.store(true, Ordering::Release);
        info!(
            "swapchain ended, slot={slot} frames={}",
            self.stats.frames.load(Ordering::Relaxed)
        );
    }

    fn work(&self, device: &ID3D11Device) {
        let slot = self.source.slot;
        let set = match device.cast::<IDXGIDevice>() {
            Ok(dxgi) => {
                let args = IDARG_IN_SWAPCHAINSETDEVICE {
                    pDevice: dxgi.as_raw().cast(),
                };
                // SAFETY: the swapchain this worker took; the device is live
                // for the call, and the class takes its own reference.
                unsafe { idd_swapchain_set_device(self.swapchain.0, &raw const args) }
            }
            Err(error) => error.code().0,
        };
        if set == DXGI_ERROR_ACCESS_LOST {
            // The usual answer on a monitor's first assignment; Windows
            // assigns a fresh swapchain once this one is deleted.
            info!("swapchain lost before its device was set, slot={slot}");
            return;
        }
        if set < 0 {
            warn!(
                "swapchain refused its device, slot={slot} hr={:#x}",
                status_word(set)
            );
            return;
        }
        self.stats.assigned.store(true, Ordering::Relaxed);
        // Refused one, the driver does without: Windows then draws the pointer
        // into the pictures.
        let mut cursor = Cursor::setup(self.monitor, slot, self.hdr);
        self.take_pictures(device, cursor.as_mut());
        self.stats.assigned.store(false, Ordering::Relaxed);
    }

    fn take_pictures(&self, device: &ID3D11Device, mut cursor: Option<&mut Cursor>) {
        let slot = self.source.slot;
        let hdr = crate::driver::hdr();
        let mut sharing = Sharing::new(self.source, device, monitor::readers);
        // The last picture, the driver's until it asks for the next: for a
        // program that asks for frames while the desktop is still.
        let mut held: Option<(IUnknown, Meta)> = None;
        // The HDR10 metadata now in force, which a picture may leave as it is.
        let mut hdr10 = None;
        // Once for the swapchain: a mode that's set as it ends clears it.
        let mut exposed = false;
        let mut expose = |sharing: &Sharing| {
            if !exposed && sharing.open_to_all() {
                exposed = true;
                self.stats.exposed.store(true, Ordering::Relaxed);
            }
        };
        // How the pictures are drawn, as the log last told: for the swapchain's
        // first and again on a change.
        let mut told = None;
        while !self.shared.stop.is_set() {
            let (hr, surface, meta) = if hdr {
                self.acquire_hdr(&mut hdr10)
            } else {
                self.acquire()
            };
            if hr == E_PENDING {
                // The pointer's event when there is one: a wait may not name
                // one handle twice.
                let pointer = cursor.as_ref().map(|cursor| cursor.event.0);
                let handles: [HANDLE; 3] = [
                    self.next.0,
                    self.shared.stop.0,
                    pointer.unwrap_or(core::ptr::null_mut()),
                ];
                let count = if pointer.is_some() { 3 } else { 2 };
                // SAFETY: `count` live handles for the wait.
                let woke = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, WAIT_MS) };
                if woke == WAIT_OBJECT_0 + 2
                    && let Some(cursor) = cursor.as_deref_mut()
                {
                    cursor.query();
                } else if woke != WAIT_OBJECT_0 && woke != WAIT_TIMEOUT {
                    if woke != WAIT_OBJECT_0 + 1 {
                        warn!("wait failed, slot={slot} result={woke:#x}");
                    }
                    return;
                }
                match cursor.as_deref() {
                    Some(cursor) => sharing.pointer(&cursor.said, cursor.pixels()),
                    // None set up: Windows draws it into the pictures.
                    None => sharing.pointer(&Pointer::default(), &[]),
                }
                sharing.rest(held.as_ref());
                expose(&sharing);
                continue;
            }
            if hr == DXGI_ERROR_ACCESS_LOST {
                // Windows abandoned the swapchain, as it does a few times
                // while a mode settles; it assigns a fresh one.
                info!("swapchain lost, slot={slot}");
                return;
            }
            if hr < 0 {
                warn!("acquire failed, slot={slot} hr={:#x}", status_word(hr));
                return;
            }
            self.stats.frames.fetch_add(1, Ordering::Relaxed);
            if let Some(picture) = &surface {
                let now = (
                    format_name(picture),
                    meta.colour_space,
                    meta.sdr_white,
                    meta.hdr10,
                );
                if told.as_ref() != Some(&now) {
                    info!(
                        "pictures, slot={slot} format={} colour={} white={}{}",
                        now.0,
                        colour_name(meta.colour_space.cast_signed()),
                        meta.sdr_white,
                        if meta.hdr10.is_some() {
                            ", HDR10 metadata"
                        } else {
                            ""
                        }
                    );
                    told = Some(now);
                }
                sharing.picture(picture, &meta);
                expose(&sharing);
            }
            held = surface.map(|picture| (picture, meta));
            // SAFETY: the swapchain this worker took.
            let hr = unsafe { idd_swapchain_finished_processing_frame(self.swapchain.0) };
            if hr < 0 {
                warn!("finish failed, slot={slot} hr={:#x}", status_word(hr));
                return;
            }
        }
    }

    /// Ask for the next picture: how that went, and the picture with what
    /// Windows says of it.
    fn acquire(&self) -> (i32, Option<IUnknown>, Meta) {
        let mut acquired = IDARG_OUT_RELEASEANDACQUIREBUFFER::default();
        // SAFETY: the swapchain this worker took.
        let hr = unsafe {
            idd_swapchain_release_and_acquire_buffer(self.swapchain.0, &raw mut acquired)
        };
        let picture = &acquired.MetaData;
        let meta = Meta {
            taken: frames::counter(),
            frame: picture.PresentationFrameNumber,
            protected: picture.HwProtectedSurface != 0,
            due: picture.PresentDisplayQPCTime,
            // This call's pictures are all sRGB.
            colour_space: DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709.cast_unsigned(),
            sdr_white: SDR_WHITE,
            hdr10: None,
        };
        (hr, handed_over(picture.pSurface.cast()), meta)
    }

    /// The same of an adapter that takes HDR. `hdr10` is the metadata in
    /// force, kept from one picture to the next.
    fn acquire_hdr(&self, hdr10: &mut Option<[u16; 12]>) -> (i32, Option<IUnknown>, Meta) {
        let mut args = IDARG_IN_RELEASEANDACQUIREBUFFER2 {
            Size: idd_size::<IDARG_IN_RELEASEANDACQUIREBUFFER2>(
                INDEX_IDARG_IN_RELEASEANDACQUIREBUFFER2,
            ),
            AcquireSystemMemoryBuffer: 0,
        };
        let mut acquired = IDARG_OUT_RELEASEANDACQUIREBUFFER2 {
            MetaData: IDDCX_METADATA2 {
                Size: idd_size::<IDDCX_METADATA2>(INDEX_IDDCX_METADATA2),
                ..Default::default()
            },
        };
        // SAFETY: the swapchain this worker took; live arguments.
        let hr = unsafe {
            idd_swapchain_release_and_acquire_buffer2(
                self.swapchain.0,
                &raw mut args,
                &raw mut acquired,
            )
        };
        let picture = &acquired.MetaData;
        if hr >= 0 {
            let said = &picture.Hdr10FrameMetaData;
            let valid = picture.ValidFlags & IDDCX_METADATA2_VALID_FLAGS_HDR10METADATA != 0;
            if valid && said.Type == IDDCX_HDR10_FRAME_METADATA_TYPE_NEW {
                *hdr10 = Some(hdr10_words(&said.NewMetaData));
            } else if !valid || said.Type != IDDCX_HDR10_FRAME_METADATA_TYPE_UNCHANGED {
                // The monitor's own, or none.
                *hdr10 = None;
            }
        }
        let meta = Meta {
            taken: frames::counter(),
            frame: picture.PresentationFrameNumber,
            protected: picture.HwProtectedSurface != 0,
            due: picture.PresentDisplayQPCTime,
            colour_space: picture.SurfaceColorSpace.cast_unsigned(),
            sdr_white: white(self.hdr, picture.SdrWhiteLevel),
            hdr10: *hdr10,
        };
        (hr, handed_over(picture.pSurface.cast()), meta)
    }
}

/// The reference an acquire handed over, the driver's to release; none where
/// it handed over nothing.
fn handed_over(surface: *mut core::ffi::c_void) -> Option<IUnknown> {
    // SAFETY: a reference of the driver's own, taken over once.
    (!surface.is_null()).then(|| unsafe { IUnknown::from_raw(surface) })
}

/// A program's HDR10 metadata, in the class's order.
fn hdr10_words(data: &IDDCX_HDR10_METADATA) -> [u16; 12] {
    let ([rx, ry], [gx, gy]) = (data.RedPrimary, data.GreenPrimary);
    let ([bx, by], [wx, wy]) = (data.BluePrimary, data.WhitePoint);
    [
        rx,
        ry,
        gx,
        gy,
        bx,
        by,
        wx,
        wy,
        data.MaxMasteringLuminance,
        data.MinMasteringLuminance,
        data.MaxContentLightLevel,
        data.MaxFrameAverageLightLevel,
    ]
}

/// A picture's format as the log tells it: the three the system composes in
/// by name, any other by number.
fn format_name(picture: &IUnknown) -> String {
    let Ok(texture) = picture.cast::<ID3D11Texture2D>() else {
        return "unknown".to_string();
    };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a live texture, filling a description of our own.
    unsafe { texture.GetDesc(&raw mut desc) };
    match desc.Format.0 {
        DXGI_FORMAT_B8G8R8A8_UNORM => "BGRA8".to_string(),
        DXGI_FORMAT_R10G10B10A2_UNORM => "RGB10A2".to_string(),
        DXGI_FORMAT_R16G16B16A16_FLOAT => "RGBA16F".to_string(),
        other => other.to_string(),
    }
}

/// A colour space as the log tells it: SDR's, HDR10's, and the linear one
/// the system composes HDR in, by name; any other by number.
fn colour_name(space: DXGI_COLOR_SPACE_TYPE) -> String {
    match space {
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709 => "sRGB".to_string(),
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 => "HDR10".to_string(),
        DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709 => "scRGB".to_string(),
        other => other.to_string(),
    }
}

/// The hardware cursor: Windows draws no pointer into the pictures and
/// reports its shape and position instead, for who reads the monitor's frames
/// -- what duplicates the display hears them from Windows itself.
struct Cursor {
    monitor: Handle<IDDCX_MONITOR__>,
    slot: usize,
    /// HDR is on.
    hdr: bool,
    event: Event,
    shape: Vec<u8>,
    /// As Windows last said it.
    said: Pointer,
}

impl Cursor {
    /// After the swapchain's device is set, once per swapchain; asked at once
    /// for what Windows shows, rather than left to the first change.
    fn setup(monitor: Handle<IDDCX_MONITOR__>, slot: usize, hdr: bool) -> Option<Self> {
        let event = Event::new(false)?;
        let args = IDARG_IN_SETUP_HWCURSOR {
            CursorInfo: IDDCX_CURSOR_CAPS {
                Size: idd_size::<IDDCX_CURSOR_CAPS>(INDEX_IDDCX_CURSOR_CAPS),
                ColorXorCursorSupport: IDDCX_XOR_CURSOR_SUPPORT_FULL,
                AlphaCursorSupport: 1,
                MaxX: POINTER_SIDE,
                MaxY: POINTER_SIDE,
            },
            hNewCursorDataAvailable: event.0.cast(),
        };
        // SAFETY: a live monitor and event.
        let status = unsafe { idd_monitor_setup_hardware_cursor(monitor.0, &raw const args) };
        if !nt_success(status) {
            warn!(
                "hardware cursor refused, slot={slot} status={:#x}",
                status_word(status)
            );
            return None;
        }
        let mut cursor = Self {
            monitor,
            slot,
            hdr,
            event,
            shape: vec![0; SHAPE_BYTES],
            said: Pointer {
                hardware: true,
                ..Default::default()
            },
        };
        cursor.query();
        Some(cursor)
    }

    /// The pixels of the shape last said.
    fn pixels(&self) -> &[u8] {
        self.shape
            .get(..self.said.shape_bytes())
            .unwrap_or_default()
    }

    /// Ask what Windows shows now, as it expects of a driver it signals new
    /// cursor data to.
    fn query(&mut self) {
        let args = IDARG_IN_QUERY_HWCURSOR {
            LastShapeId: self.said.shape,
            ShapeBufferSizeInBytes: self.shape.len() as u32,
            pShapeBuffer: self.shape.as_mut_ptr(),
        };
        // An HDR adapter must ask the newest query; the old one answers it
        // "not supported".
        let (status, updated, shape) = if crate::driver::hdr() {
            let mut out = IDARG_OUT_QUERY_HWCURSOR3::default();
            // SAFETY: a live monitor; the shape buffer is the size it says.
            let hr = unsafe {
                idd_monitor_query_hardware_cursor3(self.monitor.0, &raw const args, &raw mut out)
            };
            if nt_success(hr) {
                self.said.visible = out.IsCursorVisible != 0;
                self.said.place = (out.PositionValid != 0).then_some((out.X, out.Y));
                self.said.sdr_white = white(self.hdr, out.SdrWhiteLevel);
            }
            (hr, out.IsCursorShapeUpdated, out.CursorShapeInfo)
        } else {
            let mut out = IDARG_OUT_QUERY_HWCURSOR::default();
            // SAFETY: as above.
            let status = unsafe {
                idd_monitor_query_hardware_cursor(self.monitor.0, &raw const args, &raw mut out)
            };
            if nt_success(status) {
                self.said.visible = out.IsCursorVisible != 0;
                self.said.place = self.said.visible.then_some((out.X, out.Y));
                self.said.sdr_white = SDR_WHITE;
            }
            (status, out.IsCursorShapeUpdated, out.CursorShapeInfo)
        };
        if !nt_success(status) {
            debug!(
                "pointer query failed, slot={} status={:#x}",
                self.slot,
                status_word(status)
            );
        } else if updated != 0 {
            self.take_shape(&shape);
        }
    }

    /// A shape came with the answer, its pixels in the buffer. **Only then is
    /// its number the last one**: with the pointer hidden Windows says nothing
    /// of the shape, and one set meanwhile comes when it shows again.
    fn take_shape(&mut self, shape: &IDDCX_CURSOR_SHAPE_INFO) {
        let kind = match shape.CursorType {
            IDDCX_CURSOR_SHAPE_TYPE_ALPHA => ShapeKind::Colour,
            IDDCX_CURSOR_SHAPE_TYPE_MASKED_COLOR => ShapeKind::MaskedColour,
            _ => return,
        };
        let bytes = u64::from(shape.Pitch) * u64::from(shape.Height);
        if shape.ShapeId == 0 || bytes > self.shape.len() as u64 {
            return;
        }
        self.said = Pointer {
            shape: shape.ShapeId,
            kind: Some(kind),
            width: shape.Width,
            height: shape.Height,
            pitch: shape.Pitch,
            hot: (shape.XHot, shape.YHot),
            ..self.said
        };
    }
}

/// The class assigns a swapchain to a monitor.
pub(crate) unsafe extern "C" fn assign(
    monitor: IDDCX_MONITOR,
    args: *const IDARG_IN_SETSWAPCHAIN,
) -> NTSTATUS {
    let monitor = Handle(monitor);
    // SAFETY: the class's arguments, live for the call.
    let Some(args) = (unsafe { args.as_ref() }) else {
        return STATUS_GRAPHICS_INDIRECT_DISPLAY_ABANDON_SWAPCHAIN;
    };
    // Begun before anything else, and ended on every way out below: an
    // unassignment that comes meanwhile waits for the end and finds the
    // worker started here.
    let render = monitor::luid_value(args.RenderAdapterLuid);
    let (source, stats, stale) = match monitor::begin_assign(monitor, render) {
        monitor::Assignment::Proceed {
            source,
            stats,
            stale,
        } => (source, stats, stale),
        monitor::Assignment::Refused => {
            info!("a swapchain for a monitor not known or departing, abandoned");
            return STATUS_GRAPHICS_INDIRECT_DISPLAY_ABANDON_SWAPCHAIN;
        }
    };
    if let Some(stale) = stale {
        if stale.running() {
            warn!("a worker outlived its swapchain, slot={}", source.slot);
        }
        stale.stop_and_leave();
    }
    let (status, worker) = match Worker::start(source, monitor, args, stats) {
        Ok(worker) => (STATUS_SUCCESS, Some(worker)),
        Err(status) => (status, None),
    };
    if let Some(back) = monitor::end_assign(monitor, worker) {
        back.stop_and_leave();
    }
    status
}

/// The class takes a monitor's swapchain away.
pub(crate) unsafe extern "C" fn unassign(monitor: IDDCX_MONITOR) -> NTSTATUS {
    match monitor::detach_worker(Handle(monitor)) {
        Some((slot, worker)) => {
            info!("swapchain unassigned, slot={slot}");
            worker.stop();
        }
        None => info!("unassignment with no swapchain running"),
    }
    STATUS_SUCCESS
}

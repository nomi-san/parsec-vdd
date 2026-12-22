//! The header's own declarations, as `core/parsec-idd.h` has them, and its
//! reader as the scenes play it.

use core::ffi::{CStr, c_char, c_int, c_void};
use std::cell::RefCell;
use std::os::windows::io::{FromRawHandle, IntoRawHandle, OwnedHandle};
use std::time::Duration;

use parsec_idd_proto::control::{
    AskFrames, Channel, Entry, IOCTL_FRAMES, IOCTL_LIST, List, Refused,
};
use parsec_idd_proto::frames::{Picture, Pointer, ShapeKind};
use parsec_idd_proto::modes::Mode;
use windows::Win32::Foundation::{E_INVALIDARG, LUID, POINT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Fence, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::{DXGI_HDR_METADATA_HDR10, DXGI_OUTDUPL_POINTER_SHAPE_INFO};
use windows::core::{BOOL, Error, HRESULT, Interface};
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, GetLastError,
    HANDLE, SetLastError,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::CreateEventW;

use super::scenes::Reader;
use super::{NoFrames, Waited};

/// `pidd_result`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
#[allow(dead_code, reason = "every value the header has")]
pub enum Said {
    Ok,
    Nothing,
    Dark,
    Late,
    NotInstalled,
    OtherVersion,
    Denied,
    Gone,
    NoDisplay,
    NotYours,
    Full,
    BadArgument,
    Busy,
    NotShown,
    OtherGpu,
    NotShared,
    Protected,
    Failed,
}

/// `PIDD_KEEP` and `PIDD_AT_INDEX`.
pub const KEEP: u32 = 1;
pub const AT_INDEX: u32 = 2;

/// `PIDD_PICTURE` and `PIDD_POINTER`.
pub const PICTURE: u32 = 1;
pub const POINTER: u32 = 2;

/// `pidd_plan`.
#[derive(Debug)]
#[repr(C)]
pub struct Plan {
    width: u32,
    height: u32,
    hz: u32,
    name: *const c_char,
    flags: u32,
    index: c_int,
}

/// `pidd_display`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct Display {
    pub index: c_int,
    pub yours: c_int,
    pub shown: c_int,
    device: [u16; 32],
    pub x: c_int,
    pub y: c_int,
    width: u32,
    height: u32,
    hz: u32,
    pub turned: c_int,
    pub hdr: c_int,
    adapter: LUID,
    pub target: u32,
    gpu: LUID,
}

impl Default for Display {
    fn default() -> Self {
        // SAFETY: plain data, for which zero is a value.
        unsafe { core::mem::zeroed() }
    }
}

impl Display {
    pub fn device(&self) -> String {
        let end = self.device.iter().position(|&unit| unit == 0).unwrap();
        String::from_utf16(&self.device[..end]).unwrap()
    }

    pub fn mode(&self) -> Mode {
        Mode::new(self.width, self.height, self.hz)
    }

    /// The adapter and the GPU, by their LUIDs.
    pub fn luids(&self) -> [u64; 2] {
        [self.adapter, self.gpu]
            .map(|luid| u64::from(luid.LowPart) | (u64::from(luid.HighPart.cast_unsigned()) << 32))
    }
}

/// `pidd_picture`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct Taken {
    pub texture: *mut c_void,
    pub format: u32,
    pub color_space: u32,
    pub width: u32,
    pub height: u32,
    pub sdr_white: u32,
    pub has_hdr10: c_int,
    pub hdr10: DXGI_HDR_METADATA_HDR10,
    pub taken: i64,
    pub due: i64,
    pub refresh: [u32; 2],
    pub gpu: LUID,
    pub frame: u32,
    pub buffer: u64,
    pub swapchain: u64,
    pub sequence: u64,
    pub whole_until: u64,
}

impl Default for Taken {
    fn default() -> Self {
        // SAFETY: plain data, for which zero is a value.
        unsafe { core::mem::zeroed() }
    }
}

/// `pidd_pointer`.
#[derive(Debug, Clone, Copy, Default)]
#[repr(C)]
struct Told {
    in_picture: c_int,
    visible: c_int,
    x: c_int,
    y: c_int,
    shape: u32,
    info: DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    sdr_white: u32,
}

/// `pidd_object`.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub enum Object {
    Buffer,
    Fence,
}

unsafe extern "C" {
    fn pidd_text(result: Said) -> *const c_char;
    fn pidd_close(driver: *mut c_void);
    fn pidd_list(driver: *mut c_void, displays: *mut [Display; 16], count: *mut c_int) -> Said;
    fn pidd_find(driver: *mut c_void, device: *const u16, display: *mut Display) -> Said;
    fn pidd_add(driver: *mut c_void, plan: *const Plan, display: *mut Display) -> Said;
    fn pidd_set_mode(
        driver: *mut c_void,
        index: c_int,
        width: u32,
        height: u32,
        hz: u32,
        display: *mut Display,
    ) -> Said;
    fn pidd_set_hdr(driver: *mut c_void, index: c_int, on: c_int) -> Said;
    fn pidd_remove(driver: *mut c_void, index: c_int) -> Said;
    fn pidd_frames_open(
        driver: *mut c_void,
        index: c_int,
        device: *mut c_void,
        frames: *mut *mut c_void,
    ) -> Said;
    fn pidd_frames_close(frames: *mut c_void);
    fn pidd_frames_wait(frames: *mut c_void, what: u32, milliseconds: u32) -> Said;
    fn pidd_frames_take(frames: *mut c_void, picture: *mut Taken) -> Said;
    fn pidd_frames_whole(frames: *mut c_void, picture: *const Taken) -> c_int;
    fn pidd_frames_copy(frames: *mut c_void, picture: *const Taken, into: *mut c_void) -> Said;
    fn pidd_frames_pointer(frames: *mut c_void, pointer: *mut Told) -> Said;
    fn pidd_frames_shape(
        frames: *mut c_void,
        pointer: *const Told,
        pixels: *mut c_void,
        size: usize,
    ) -> Said;
    fn pidd_frames_handle(
        frames: *mut c_void,
        object: Object,
        number: u64,
        handle: *mut HANDLE,
    ) -> Said;
    fn pidd_frames_shares(frames: *mut c_void, buffer: u64) -> c_int;

    // header.c's, for the tests.
    fn test_driver(device: HANDLE) -> *mut c_void;
    fn test_buffers(frames: *const c_void) -> c_int;
    fn test_swap_driver(frames: *mut c_void, mutex: HANDLE) -> HANDLE;
    fn test_swap_page(frames: *mut c_void, page: *const c_void) -> *const c_void;
    fn test_fence(frames: *const c_void) -> *mut c_void;
    fn test_done_event(frames: *const c_void) -> HANDLE;
    fn test_sizes(sizes: *mut [usize; 4]);
}

/// The driver as the header asks it: a request's code and what it takes, and
/// room for the answer, whose length or error is handed back.
type Answers = Box<dyn FnMut(u32, &[u8], &mut [u8]) -> Result<usize, u32>>;

thread_local! {
    static DRIVER: RefCell<Answers> = RefCell::new(Box::new(|_, _, _| Err(ERROR_INVALID_FUNCTION)));
}

/// What the header's `DeviceIoControl` is in these tests.
#[unsafe(no_mangle)]
unsafe extern "system" fn test_ask(
    _device: HANDLE,
    code: u32,
    input: *const u8,
    in_size: u32,
    output: *mut u8,
    out_size: u32,
    got: *mut u32,
    _overlapped: *mut c_void,
) -> BOOL {
    // SAFETY: the header's own buffers, of the lengths it says.
    let answered = unsafe {
        let input = match input.is_null() {
            true => &[][..],
            false => core::slice::from_raw_parts(input, in_size as usize),
        };
        let output = match output.is_null() {
            true => &mut [][..],
            false => core::slice::from_raw_parts_mut(output, out_size as usize),
        };
        DRIVER.with_borrow_mut(|driver| driver(code, input, output))
    };
    // SAFETY: the header's own room for the length.
    unsafe {
        match answered {
            Ok(len) => *got = len as u32,
            Err(error) => SetLastError(error),
        }
    }
    answered.is_ok().into()
}

/// Where the tests' names are in the kernel's own form.
#[unsafe(no_mangle)]
extern "C" fn test_folder() -> *const u16 {
    static FOLDER: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let mut session = 0;
            // SAFETY: this process's own number, and room for the answer.
            unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
            let folder = match session {
                0 => "\\BaseNamedObjects\\\0".to_string(),
                _ => format!("\\Sessions\\{session}\\BaseNamedObjects\\\0"),
            };
            folder.encode_utf16().collect()
        })
        .as_ptr()
}

/// An open driver that answers so.
pub struct Driver(*mut c_void);

impl Driver {
    pub fn new(answers: Answers) -> Self {
        DRIVER.set(answers);
        // SAFETY: any handle will do, which closing the driver closes.
        Self(unsafe { test_driver(CreateEventW(std::ptr::null(), 1, 0, std::ptr::null())) })
    }

    /// One whose display at `index` has the frames `channel` says.
    pub fn with_frames(channel: &Channel, index: u32) -> Self {
        Self::with_frames_of(channel, index, 256)
    }

    /// The same, of the monitor at `target`.
    pub fn with_frames_of(channel: &Channel, index: u32, target: u32) -> Self {
        let channel = *channel;
        Self::new(Box::new(move |code, input, output| {
            let refused = |refused: Refused| match refused {
                Refused::Short | Refused::Room => ERROR_INSUFFICIENT_BUFFER,
                Refused::Length | Refused::Range => ERROR_INVALID_PARAMETER,
            };
            match code {
                IOCTL_LIST => {
                    let mut list = List::default();
                    for (entry, at) in list.entries.iter_mut().zip(0..) {
                        entry.slot = at;
                    }
                    list.entries[index as usize] = Entry {
                        slot: index,
                        flags: Entry::IN_USE | Entry::SWAPCHAIN,
                        os_target_id: target,
                        os_adapter_luid: 9,
                        ..Default::default()
                    };
                    list.encode(output).map_err(refused)
                }
                IOCTL_FRAMES => {
                    let ask = AskFrames::decode(input).map_err(refused)?;
                    assert_eq!((ask.os_target_id, ask.os_adapter_luid), (target, 9));
                    channel.encode(output).map_err(refused)
                }
                _ => Err(ERROR_INVALID_FUNCTION),
            }
        }))
    }

    pub fn list(&self) -> Result<Vec<Display>, Said> {
        let (mut displays, mut count) = ([Display::default(); 16], 0);
        // SAFETY: an open driver, and room for the answers here and below.
        match unsafe { pidd_list(self.0, &mut displays, &mut count) } {
            Said::Ok => Ok(displays[..count as usize].to_vec()),
            said => Err(said),
        }
    }

    pub fn find(&self, device: &str) -> Result<Display, Said> {
        let device: Vec<u16> = device.encode_utf16().chain([0]).collect();
        // SAFETY: a name ended by a zero.
        answered(|display| unsafe { pidd_find(self.0, device.as_ptr(), display) })
    }

    pub fn add(
        &self,
        mode: Mode,
        name: Option<&CStr>,
        flags: u32,
        index: i32,
    ) -> Result<Display, Said> {
        let plan = Plan {
            width: mode.width,
            height: mode.height,
            hz: mode.refresh_hz,
            name: name.map_or(std::ptr::null(), CStr::as_ptr),
            flags,
            index,
        };
        // SAFETY: a plan whose name, if any, is ended by a zero.
        answered(|display| unsafe { pidd_add(self.0, &plan, display) })
    }

    pub fn set_mode(&self, index: i32, mode: Mode) -> Result<Display, Said> {
        // SAFETY: plain values.
        answered(|display| unsafe {
            pidd_set_mode(
                self.0,
                index,
                mode.width,
                mode.height,
                mode.refresh_hz,
                display,
            )
        })
    }

    pub fn set_hdr(&self, index: i32, on: bool) -> Said {
        // SAFETY: an open driver.
        unsafe { pidd_set_hdr(self.0, index, on.into()) }
    }

    pub fn remove(&self, index: i32) -> Said {
        // SAFETY: an open driver.
        unsafe { pidd_remove(self.0, index) }
    }

    pub fn frames(&self, index: u32, device: Option<&ID3D11Device>) -> Result<Frames, Said> {
        let device = device.map_or(std::ptr::null_mut(), Interface::as_raw);
        let mut frames = std::ptr::null_mut();
        // SAFETY: an open driver, a live device or none, and room for the
        // answer.
        match unsafe { pidd_frames_open(self.0, index as c_int, device, &mut frames) } {
            Said::Ok => Ok(Frames(frames)),
            said => Err(said),
        }
    }
}

/// The display a call answers with.
fn answered(call: impl FnOnce(*mut Display) -> Said) -> Result<Display, Said> {
    let mut display = Display::default();
    match call(&mut display) {
        Said::Ok => Ok(display),
        said => Err(said),
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: this one's own, closed once.
        unsafe { pidd_close(self.0) };
    }
}

/// The header's reader.
pub struct Frames(*mut c_void);

// SAFETY: a reader may be used from any thread, one at a time.
unsafe impl Send for Frames {}

impl Drop for Frames {
    fn drop(&mut self) {
        // SAFETY: this one's own, closed once.
        unsafe { pidd_frames_close(self.0) };
    }
}

/// Why there are no frames, as our own reader says it.
fn no_frames(said: Said) -> NoFrames {
    match said {
        Said::Denied => NoFrames::Denied,
        Said::OtherVersion => NoFrames::Older,
        Said::Gone => NoFrames::Gone,
        Said::OtherGpu => NoFrames::OtherGpu,
        Said::NotShared => NoFrames::NotShared,
        Said::Protected => NoFrames::Protected,
        Said::BadArgument => NoFrames::Failed(E_INVALIDARG.into()),
        // SAFETY: a plain query.
        Said::Failed => NoFrames::Failed(Error::from_hresult(HRESULT::from_win32(unsafe {
            GetLastError()
        }))),
        said => panic!("not a reader's: {said:?}"),
    }
}

impl Frames {
    pub fn wait_for(&mut self, what: u32, timeout: Duration) -> Said {
        // SAFETY: a live reader.
        unsafe { pidd_frames_wait(self.0, what, timeout.as_millis() as u32) }
    }

    pub fn next(&mut self) -> Result<Option<Taken>, Said> {
        let mut picture = Taken::default();
        // SAFETY: a live reader, and room for the answer.
        match unsafe { pidd_frames_take(self.0, &mut picture) } {
            Said::Ok => Ok(Some(picture)),
            Said::Nothing => Ok(None),
            said => Err(said),
        }
    }

    pub fn handle(&self, object: Object, number: u64) -> Result<OwnedHandle, Said> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: a live reader, and room for the handle, which is the
        // caller's.
        unsafe {
            match pidd_frames_handle(self.0, object, number, &mut handle) {
                Said::Ok => Ok(OwnedHandle::from_raw_handle(handle)),
                said => Err(said),
            }
        }
    }

    pub fn shares(&self, buffer: u64) -> bool {
        // SAFETY: a live reader.
        unsafe { pidd_frames_shares(self.0, buffer) != 0 }
    }
}

impl Reader for Frames {
    type Taken = Taken;

    fn open(channel: &Channel, device: &ID3D11Device) -> Result<Self, NoFrames> {
        // The driver is closed after, as it may be.
        Driver::with_frames(channel, 3)
            .frames(3, Some(device))
            .map_err(no_frames)
    }

    fn wait(&mut self, timeout: Duration) -> Waited {
        match self.wait_for(PICTURE | POINTER, timeout) {
            Said::Ok => Waited::Published,
            Said::Nothing => Waited::Nothing,
            Said::Dark => Waited::Dark,
            Said::Gone => Waited::Gone,
            said => panic!("not a wait's: {said:?}"),
        }
    }

    fn take(&mut self) -> Result<Option<Taken>, NoFrames> {
        self.next().map_err(no_frames)
    }

    fn picture(taken: &Taken) -> Picture {
        let hdr10 = &taken.hdr10;
        let [rx, ry] = hdr10.RedPrimary;
        let [gx, gy] = hdr10.GreenPrimary;
        let [bx, by] = hdr10.BluePrimary;
        let [wx, wy] = hdr10.WhitePoint;
        let nits = |nits: u32| u16::try_from(nits).unwrap();
        Picture {
            sequence: taken.sequence,
            buffer: taken.buffer,
            whole_until: taken.whole_until,
            frame: taken.frame,
            protected: false,
            taken: taken.taken.cast_unsigned(),
            due: taken.due.cast_unsigned(),
            width: taken.width,
            height: taken.height,
            format: taken.format,
            colour_space: taken.color_space,
            sdr_white: taken.sdr_white,
            hdr10: (taken.has_hdr10 != 0).then_some([
                rx,
                ry,
                gx,
                gy,
                bx,
                by,
                wx,
                wy,
                nits(hdr10.MaxMasteringLuminance),
                nits(hdr10.MinMasteringLuminance),
                hdr10.MaxContentLightLevel,
                hdr10.MaxFrameAverageLightLevel,
            ]),
        }
    }

    fn is_whole(&mut self, taken: &Taken) -> bool {
        // SAFETY: a live reader, and a picture it gave.
        unsafe { pidd_frames_whole(self.0, taken) != 0 }
    }

    fn copy(&mut self, taken: &Taken, into: &ID3D11Texture2D) -> Result<bool, NoFrames> {
        // SAFETY: a live reader, a picture it gave and a texture of its
        // device's.
        match unsafe { pidd_frames_copy(self.0, taken, into.as_raw()) } {
            Said::Ok => Ok(true),
            Said::Late => Ok(false),
            said => Err(no_frames(said)),
        }
    }

    fn pointer(&mut self) -> Option<Pointer> {
        let mut told = Told::default();
        // SAFETY: a live reader, and room for the answer.
        match unsafe { pidd_frames_pointer(self.0, &mut told) } {
            Said::Ok => Some(Pointer {
                published: 0,
                hardware: told.in_picture == 0,
                visible: told.visible != 0,
                place: Some((told.x, told.y)),
                shape: told.shape,
                kind: match told.info.Type {
                    2 => Some(ShapeKind::Colour),
                    4 => Some(ShapeKind::MaskedColour),
                    _ => None,
                },
                width: told.info.Width,
                height: told.info.Height,
                pitch: told.info.Pitch,
                hot: (
                    told.info.HotSpot.x.cast_unsigned(),
                    told.info.HotSpot.y.cast_unsigned(),
                ),
                sdr_white: told.sdr_white,
            }),
            Said::Nothing => None,
            said => panic!("not a pointer's: {said:?}"),
        }
    }

    fn shape(&self, pointer: &Pointer) -> Option<Vec<u8>> {
        let told = Told {
            shape: pointer.shape,
            info: DXGI_OUTDUPL_POINTER_SHAPE_INFO {
                Type: pointer.kind.map_or(0, |kind| kind as u32),
                Width: pointer.width,
                Height: pointer.height,
                Pitch: pointer.pitch,
                HotSpot: POINT::default(),
            },
            ..Default::default()
        };
        let mut pixels = vec![0; pointer.shape_bytes()];
        // SAFETY: a live reader, and a buffer of the size said.
        let said =
            unsafe { pidd_frames_shape(self.0, &told, pixels.as_mut_ptr().cast(), pixels.len()) };
        match said {
            Said::Ok => Some(pixels),
            Said::Late => None,
            said => panic!("not a shape's: {said:?}"),
        }
    }

    fn buffers(&self) -> usize {
        // SAFETY: a live reader.
        unsafe { test_buffers(self.0) as usize }
    }

    fn swap_driver(&mut self, mutex: OwnedHandle) -> OwnedHandle {
        // SAFETY: one owned handle for another.
        unsafe { OwnedHandle::from_raw_handle(test_swap_driver(self.0, mutex.into_raw_handle())) }
    }

    fn swap_page(&mut self, page: *mut c_void) -> *mut c_void {
        // SAFETY: a page of the section's size.
        unsafe { test_swap_page(self.0, page).cast_mut() }
    }

    fn fence(&self) -> ID3D11Fence {
        // SAFETY: the reader's own reference, borrowed for the clone.
        unsafe {
            let fence = test_fence(self.0);
            ID3D11Fence::from_raw_borrowed(&fence).unwrap().clone()
        }
    }

    fn done_event(&self) -> HANDLE {
        // SAFETY: a live reader.
        unsafe { test_done_event(self.0) }
    }
}

/// The sizes of the header's own structures.
pub fn sizes() -> [usize; 4] {
    let mut sizes = [0; 4];
    // SAFETY: room for them all.
    unsafe { test_sizes(&mut sizes) };
    sizes
}

#[test]
fn a_picture_and_a_pointer_are_the_headers_structures() {
    assert_eq!(sizes()[2..], [size_of::<Taken>(), size_of::<Told>()]);
}

#[test]
fn every_result_has_its_words() {
    let words = |said| {
        // SAFETY: the header's own text, there for good.
        unsafe { CStr::from_ptr(pidd_text(said)) }.to_str()
    };
    assert_eq!(words(Said::Ok), Ok("done"));
    assert_eq!(words(Said::OtherGpu), Ok("the display is on another GPU"));
    assert_eq!(words(Said::Protected), Ok("the picture is protected"));
    assert_eq!(words(Said::Failed), Ok("Windows refused"));
}

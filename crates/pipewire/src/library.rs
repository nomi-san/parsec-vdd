//! PipeWire's library, as much of it as one picture takes: a loop on a thread
//! of its own, and a stream there.

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use libloading::Library;
use vdd_session::Picture;

use crate::pod::{self, Format};

/// The name it has on every system; the number changes with what is in it.
const NAME: &str = "libpipewire-0.3.so.0";

/// Declares what is taken from the library, and how it's called.
macro_rules! functions {
    ($($(#[$doc:meta])* $name:ident: $type:ty = $symbol:literal,)*) => {
        struct PipeWire {
            $($(#[$doc])* $name: $type,)*
            /// What all of them are in.
            _library: Library,
        }

        impl PipeWire {
            fn open() -> Result<Self, libloading::Error> {
                // SAFETY: the library is the system's own. What it runs as it's
                // loaded is made to be loaded by any program.
                let library = unsafe { Library::new(NAME)? };
                Ok(Self {
                    // SAFETY: the types are those of PipeWire's headers, which
                    // stay the same under this name, and the functions stay as
                    // long as the library, which is kept beside them.
                    $($name: unsafe { *library.get::<$type>($symbol)? },)*
                    _library: library,
                })
            }
        }
    };
}

functions! {
    init: unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) = b"pw_init",
    loop_new: unsafe extern "C" fn(*const c_char, *const c_void) -> *mut c_void
        = b"pw_thread_loop_new",
    loop_get: unsafe extern "C" fn(*mut c_void) -> *mut c_void = b"pw_thread_loop_get_loop",
    loop_start: unsafe extern "C" fn(*mut c_void) -> c_int = b"pw_thread_loop_start",
    loop_stop: unsafe extern "C" fn(*mut c_void) = b"pw_thread_loop_stop",
    loop_destroy: unsafe extern "C" fn(*mut c_void) = b"pw_thread_loop_destroy",
    lock: unsafe extern "C" fn(*mut c_void) = b"pw_thread_loop_lock",
    unlock: unsafe extern "C" fn(*mut c_void) = b"pw_thread_loop_unlock",
    properties: unsafe extern "C" fn(*const c_char) -> *mut c_void
        = b"pw_properties_new_string",
    /// The properties are the stream's from then on.
    stream_new: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *mut c_void,
        *const Events,
        *mut c_void,
    ) -> *mut c_void = b"pw_stream_new_simple",
    stream_connect: unsafe extern "C" fn(
        *mut c_void,
        c_int,
        u32,
        c_int,
        *mut *const c_void,
        u32,
    ) -> c_int = b"pw_stream_connect",
    stream_update: unsafe extern "C" fn(*mut c_void, *mut *const c_void, u32) -> c_int
        = b"pw_stream_update_params",
    stream_destroy: unsafe extern "C" fn(*mut c_void) = b"pw_stream_destroy",
    dequeue: unsafe extern "C" fn(*mut c_void) -> *mut Buffer = b"pw_stream_dequeue_buffer",
    queue: unsafe extern "C" fn(*mut c_void, *mut Buffer) -> c_int
        = b"pw_stream_queue_buffer",
}

/// `struct pw_stream_events`: what a stream tells, none of which has to be
/// heard.
#[repr(C)]
struct Events {
    version: u32,
    destroy: Option<unsafe extern "C" fn()>,
    state_changed: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    control_info: Option<unsafe extern "C" fn()>,
    io_changed: Option<unsafe extern "C" fn()>,
    param_changed: Option<unsafe extern "C" fn(*mut c_void, u32, *const u32)>,
    add_buffer: Option<unsafe extern "C" fn()>,
    remove_buffer: Option<unsafe extern "C" fn()>,
    process: Option<unsafe extern "C" fn(*mut c_void)>,
    drained: Option<unsafe extern "C" fn()>,
    command: Option<unsafe extern "C" fn()>,
    trigger_done: Option<unsafe extern "C" fn()>,
}

static EVENTS: Events = Events {
    version: 2,
    destroy: None,
    state_changed: Some(state_changed),
    control_info: None,
    io_changed: None,
    param_changed: Some(param_changed),
    add_buffer: None,
    remove_buffer: None,
    process: Some(process),
    drained: None,
    command: None,
    trigger_done: None,
};

/// The start of `struct pw_buffer`, whose rest is for others.
#[repr(C)]
struct Buffer {
    buffer: *const SpaBuffer,
}

/// `struct spa_buffer`.
#[repr(C)]
struct SpaBuffer {
    metas: u32,
    datas: u32,
    meta: *const c_void,
    data: *const Data,
}

/// `struct spa_data`: a piece of memory.
#[repr(C)]
struct Data {
    kind: u32,
    flags: u32,
    file: i64,
    offset: u32,
    size: u32,
    memory: *const u8,
    chunk: *const Chunk,
}

/// `struct spa_chunk`: what of it is filled.
#[repr(C)]
struct Chunk {
    offset: u32,
    size: u32,
    stride: i32,
    flags: i32,
}

/// The direction of a stream that takes what another shows.
const INPUT: c_int = 0;
/// Connect to the node that was asked for, and map the buffers.
const FLAGS: c_int = 1 << 0 | 1 << 2;
/// The state of a stream that failed.
const FAILED: c_int = -1;
/// A chunk that holds nothing to be seen.
const CORRUPTED: i32 = 1;

/// What the stream's callbacks have: only the loop's thread, and whoever holds
/// its lock, uses it.
struct Taking {
    pipewire: &'static PipeWire,
    stream: Cell<*mut c_void>,
    format: Cell<Option<Format>>,
    tell: Sender<Result<Picture, String>>,
}

/// A loop on its thread, which ends with this.
struct Loop {
    pipewire: &'static PipeWire,
    raw: *mut c_void,
}

impl Drop for Loop {
    fn drop(&mut self) {
        // SAFETY: the loop is ours and there, and its lock isn't held here.
        unsafe {
            (self.pipewire.loop_stop)(self.raw);
            (self.pipewire.loop_destroy)(self.raw);
        }
    }
}

/// A picture of what the node with this number shows, the first there is
/// `within` that time.
pub fn picture(node: u32, within: Duration) -> Result<Picture, String> {
    static PIPEWIRE: OnceLock<Option<PipeWire>> = OnceLock::new();
    let pipewire = PIPEWIRE.get_or_init(|| {
        let pipewire = PipeWire::open().ok()?;
        // SAFETY: no arguments are given, and this happens once.
        unsafe { (pipewire.init)(ptr::null_mut(), ptr::null_mut()) };
        Some(pipewire)
    });
    let missing = || format!("{NAME} is missing, which PipeWire brings.");
    let pipewire = pipewire.as_ref().ok_or_else(missing)?;
    let refused = || "PipeWire is not to be reached.".to_string();

    let (tell, told) = mpsc::channel();
    let taking = Taking {
        pipewire,
        stream: Cell::new(ptr::null_mut()),
        format: Cell::new(None),
        tell,
    };
    // SAFETY: the name is a string, and there need be no properties.
    let raw = unsafe { (pipewire.loop_new)(c"vdd-picture".as_ptr(), ptr::null()) };
    if raw.is_null() {
        return Err(refused());
    }
    // Declared after what its thread uses, so that it ends before that.
    let own = Loop { pipewire, raw };
    let about = c"media.type=Video media.category=Capture media.role=Screen";
    let formats = pod::formats();
    let mut wanted = [formats.as_ptr().cast::<c_void>()];
    // SAFETY: the lock is held while the stream is made and connected, so no
    // callback runs before it's done. `taking` and the events outlive the
    // stream, which is destroyed below; the format is copied by the call.
    let connected = unsafe {
        (pipewire.lock)(own.raw);
        let stream = (pipewire.stream_new)(
            (pipewire.loop_get)(own.raw),
            c"vdd-picture".as_ptr(),
            (pipewire.properties)(about.as_ptr()),
            &raw const EVENTS,
            (&raw const taking).cast_mut().cast(),
        );
        taking.stream.set(stream);
        let connected = !stream.is_null()
            && (pipewire.stream_connect)(stream, INPUT, node, FLAGS, wanted.as_mut_ptr(), 1) >= 0
            && (pipewire.loop_start)(own.raw) >= 0;
        (pipewire.unlock)(own.raw);
        connected
    };
    let picture = if connected {
        let late = |_| Err("PipeWire showed nothing in time.".into());
        told.recv_timeout(within).unwrap_or_else(late)
    } else {
        Err(refused())
    };
    let stream = taking.stream.get();
    if !stream.is_null() {
        // SAFETY: the stream is there, and is destroyed once, under the lock.
        unsafe {
            (pipewire.lock)(own.raw);
            (pipewire.stream_destroy)(stream);
            (pipewire.unlock)(own.raw);
        }
    }
    picture
}

unsafe extern "C" fn state_changed(
    taking: *mut c_void,
    _: c_int,
    state: c_int,
    error: *const c_char,
) {
    if state != FAILED {
        return;
    }
    // SAFETY: it's what the stream was given, and the stream is there.
    let taking = unsafe { &*taking.cast::<Taking>() };
    let why = if error.is_null() {
        "PipeWire gave up.".into()
    } else {
        // SAFETY: a string that lasts as long as this call.
        let error = unsafe { CStr::from_ptr(error) };
        format!("PipeWire gave up: {}.", error.to_string_lossy())
    };
    let _ = taking.tell.send(Err(why));
}

unsafe extern "C" fn param_changed(taking: *mut c_void, which: u32, pod: *const u32) {
    if which != pod::AGREED || pod.is_null() {
        return;
    }
    // SAFETY: as above.
    let taking = unsafe { &*taking.cast::<Taking>() };
    // SAFETY: a value is as long as it says at its start, beside that, and
    // aligned to 8 bytes.
    let agreed = unsafe { std::slice::from_raw_parts(pod, 2 + pod.read() as usize / 4) };
    taking.format.set(Format::read(agreed));
    let buffers = pod::buffers();
    let mut wanted = [buffers.as_ptr().cast::<c_void>()];
    // SAFETY: the stream is there, and copies what it's given.
    unsafe { (taking.pipewire.stream_update)(taking.stream.get(), wanted.as_mut_ptr(), 1) };
}

unsafe extern "C" fn process(taking: *mut c_void) {
    // SAFETY: as above.
    let taking = unsafe { &*taking.cast::<Taking>() };
    loop {
        // SAFETY: the stream is there. A buffer is ours until it's given back.
        let buffer = unsafe { (taking.pipewire.dequeue)(taking.stream.get()) };
        if buffer.is_null() {
            return;
        }
        // SAFETY: the buffer is there, and nobody writes to it meanwhile.
        let picture = unsafe { taking.develop(buffer) };
        // SAFETY: it came from this stream, and isn't used any more.
        unsafe { (taking.pipewire.queue)(taking.stream.get(), buffer) };
        if let Some(picture) = picture {
            let _ = taking.tell.send(Ok(picture));
        }
    }
}

impl Taking {
    /// The picture in a buffer: none where it holds no whole one, as those do
    /// that only say where the pointer is.
    ///
    /// # Safety
    ///
    /// The buffer is one that the stream gave out and hasn't got back.
    unsafe fn develop(&self, buffer: *mut Buffer) -> Option<Picture> {
        // SAFETY: a buffer that was given out has all of these, or says with
        // nothing that it hasn't.
        let (data, chunk) = unsafe {
            let buffer = (*buffer).buffer.as_ref()?;
            let data = buffer.data.as_ref().filter(|_| buffer.datas > 0)?;
            (data, data.chunk.as_ref()?)
        };
        let empty = data.memory.is_null() || data.size == 0 || chunk.size == 0;
        if empty || chunk.flags & CORRUPTED != 0 {
            return None;
        }
        let offset = chunk.offset % data.size;
        let size = chunk.size.min(data.size - offset);
        // SAFETY: the memory is mapped as long as the buffer is out, and is as
        // large as it says.
        let bytes =
            unsafe { std::slice::from_raw_parts(data.memory.add(offset as usize), size as usize) };
        let stride = usize::try_from(chunk.stride).ok()?;
        self.format.get()?.picture(bytes, stride)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the headers have them on 64 bits.
    #[test]
    fn has_what_the_library_has() {
        assert_eq!(size_of::<Events>(), 96);
        assert_eq!(size_of::<SpaBuffer>(), 24);
        assert_eq!(size_of::<Data>(), 40);
        assert_eq!(std::mem::offset_of!(Data, memory), 24);
        assert_eq!(size_of::<Chunk>(), 16);
    }
}

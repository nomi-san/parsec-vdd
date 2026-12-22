//! Direct frames, the driver's half: each monitor's pictures published for
//! other programs as Windows hands them over (`parsec_idd_proto::frames`).
//!
//! **No picture is copied.** Each of a swapchain's buffers is shared once, and
//! a fence of the swapchain's device is signalled behind Windows' drawing of
//! each picture; what's published names the buffer and the fence's value.
//!
//! **Nothing here waits on a reader**, nor knows how many there are: one too
//! slow finds its picture written over, which it checks for itself. With none
//! left the sharing ends, as anyone who may open the driver may ask for a
//! monitor's frames.
//!
//! **Who may read is each object's access list** ([`Readers`]), which Windows
//! holds every program to: the driver hands out names alone. The account the
//! driver runs as is not on it, as many of Windows' services run as that one.
//!
//! **A buffer once opened can't be taken back**: a program that has it sees
//! all Windows draws there. So where those that were let in may read no more,
//! the swapchain itself is given up, and Windows draws in another's buffers.
//!
//! A slot's section is made when its frames are first asked for and kept from
//! then on, so a program reads on through a change of mode. Where others may
//! read than when it was made, it's told gone, and another is made for the next
//! that asks: **no object's list ever changes**.
//!
//! Only Direct3D and plain Win32 are used here, nothing of the driver's
//! frameworks: the controller's tests run this file against their reader.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use log::{info, warn};
use parsec_idd_proto::MAX_MONITORS;
use parsec_idd_proto::control::Channel;
use parsec_idd_proto::frames::{
    self as page, Buffers, Monitor, Name, Object, Picture, Pointer, STEM, Snapshot, event_at,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_FENCE_FLAG_SHARED, D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Device5,
    ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{DXGI_SHARED_RESOURCE_READ, IDXGIResource1};
use windows::Win32::Security::SECURITY_ATTRIBUTES as Attributes;
use windows::core::{GUID, IUnknown, Interface, PCWSTR, Result};
use windows_sys::Wdk::Foundation::{NtQueryObject, ObjectBasicInformation};
use windows_sys::Win32::Foundation::{GENERIC_ALL, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows_sys::Win32::System::Performance::QueryPerformanceCounter;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{CreateEventW, CreateMutexW, ResetEvent, SetEvent};
use windows_sys::Win32::System::WindowsProgramming::PUBLIC_OBJECT_BASIC_INFORMATION;

/// How long a program that asked has to open what it was told of, in
/// milliseconds, before having nothing open says that nobody reads.
const OPENING: u64 = if cfg!(test) { 500 } else { 5_000 };
/// How often it's looked whether anybody reads, and who may.
const LOOK: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1_000 });
/// Where the names are: the machine's, for programs of any session. The tests
/// may only make them in their own.
const BEFORE: &str = if cfg!(test) { "" } else { "Global\\" };

/// What a buffer's number is kept under, on the buffer itself. **Not told by
/// its address**: a new one may come at the address of one just let go.
const NUMBER: GUID = GUID::from_u128(0x5f0c_6a1e_3b7d_4c52_9a44_b1c2_7d86_e309);

/// The last generation given, one for each swapchain shared.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Who may read the monitors' pictures. **They show all that's on a display**,
/// what desktop duplication keeps from an ordinary program among it: the lock
/// screen, elevation prompts, another person's desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Readers {
    /// The system account and administrators' programs, run as such.
    Administrators,
    /// Any program of a person signed in here, but those in a sandbox, as a
    /// browser's pages are.
    Users,
}

/// What a reader may do with an object, in the access list's words.
#[derive(Debug, Clone, Copy)]
enum Right {
    /// Read it: the section, a buffer.
    Read,
    /// Wait for it: an event, a fence, the driver's mutex.
    Wait,
}

/// An access list, as the calls that make an object take it.
struct Access(PSECURITY_DESCRIPTOR);

impl Access {
    fn new(readers: Readers, right: Right) -> Option<Self> {
        let right = match right {
            Right::Read => "GR",
            Right::Wait => "GRGX",
        };
        let users = match readers {
            Readers::Administrators => String::new(),
            // The label keeps out what runs below the ordinary: no reading up.
            Readers::Users => format!("(A;;{right};;;IU)S:(ML;;NRNWNX;;;ME)"),
        };
        // Owning an object, as every program of the driver's account does,
        // would else be enough to change its list.
        let list = format!("D:P(A;;RC;;;OW)(A;;GA;;;SY)(A;;{right};;;BA){users}\0");
        let list: Vec<u16> = list.encode_utf16().collect();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: a list ended by a zero, and room for the answer.
        let made = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                list.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        (made != 0).then_some(Self(descriptor))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }

    /// The same, as Direct3D's calls take it.
    fn for_sharing(&self) -> Attributes {
        Attributes {
            nLength: size_of::<Attributes>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: false.into(),
        }
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: memory the conversion gave, freed once.
        unsafe { LocalFree(self.0) };
    }
}

/// A slot's section and its events.
struct Section {
    /// Another for each made, which the names of all that goes with it have.
    number: u32,
    /// Whom it's open to, and all that goes with it.
    readers: Readers,
    /// What its name is of, there as long as this is open.
    _section: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    pictures: Part,
    pointer: Part,
    /// Somebody asked, and may be reading.
    wanted: AtomicBool,
    /// When last, by [`GetTickCount64`].
    asked: AtomicU64,
}

// SAFETY: a view any thread may use, through atomics alone.
unsafe impl Send for Section {}
// SAFETY: as above.
unsafe impl Sync for Section {}

impl Drop for Section {
    fn drop(&mut self) {
        // SAFETY: the view this mapped, which nothing uses after.
        unsafe { UnmapViewOfFile(self.view) };
    }
}

/// The two events of a part of the section, and how many times it was
/// published. The worker's alone, the one writer of the part.
struct Part {
    events: [OwnedHandle; 2],
    published: AtomicU64,
}

static SECTIONS: [Mutex<Option<Arc<Section>>>; MAX_MONITORS] =
    [const { Mutex::new(None) }; MAX_MONITORS];

/// The last number given to a section.
static NUMBERED: AtomicU32 = AtomicU32::new(0);

/// The slot's section, if its frames were ever asked for.
fn section(slot: usize) -> Option<MutexGuard<'static, Option<Arc<Section>>>> {
    let section = SECTIONS.get(slot)?;
    Some(section.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The stem of every name, another each time the driver starts: **so no
/// program can have made an object by the name before it**, for a reader to
/// take for the driver's. None where it can't be made.
fn stem() -> Option<&'static [u16; STEM]> {
    static NAME: OnceLock<Option<[u16; STEM]>> = OnceLock::new();
    NAME.get_or_init(|| {
        let mut random = [0u8; 16];
        // SAFETY: Windows' own source, and a buffer of the length given.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                random.as_mut_ptr(),
                random.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return None;
        }
        let text = format!("ParsecIdd-{:032x}", u128::from_le_bytes(random));
        let mut stem = [0; STEM];
        for (place, unit) in stem.iter_mut().zip(text.encode_utf16()) {
            *place = unit;
        }
        stay(&stem)?;
        Some(stem)
    })
    .as_ref()
}

/// Have a thread own the driver's mutex from now on, which Windows gives to
/// who waits for it once the driver ends, however it does. Open to anyone who
/// may read at all: it tells only that the driver runs.
fn stay(stem: &[u16; STEM]) -> Option<()> {
    let name = Name::driver(BEFORE, stem);
    let (told, heard) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("frames".into())
        .spawn(move || {
            let made = Access::new(Readers::Users, Right::Wait).and_then(|access| {
                // SAFETY: live attributes, and a name ended by a zero.
                owned(unsafe { CreateMutexW(&access.attributes(), 1, name.as_ptr()) })
            });
            let _ = told.send(made.is_some());
            while made.is_some() {
                std::thread::park();
            }
        })
        .ok()?;
    heard.recv().ok()?.then_some(())
}

impl Part {
    fn make(section: u32, readers: Readers, object: fn(usize) -> Object) -> Option<Self> {
        let access = Access::new(readers, Right::Wait)?;
        let event = |at: usize| {
            let name = Name::of(BEFORE, stem()?, section, object(at));
            // An event every waiter wakes on, not set.
            // SAFETY: live attributes, and a name ended by a zero.
            owned(unsafe { CreateEventW(&access.attributes(), 1, 0, name.as_ptr()) })
        };
        Some(Self {
            events: [event(0)?, event(1)?],
            published: AtomicU64::new(0),
        })
    }

    /// The count of the publish about to be made.
    fn next(&self) -> u64 {
        self.published.load(Ordering::Relaxed) + 1
    }

    /// Published `count` times now: whoever waits for it wakes.
    fn wake(&self, count: u64) {
        self.published.store(count, Ordering::Relaxed);
        let (set, reset) = (event_at(count), event_at(count + 1));
        // SAFETY: events this owns.
        unsafe {
            ResetEvent(self.events[reset].as_raw_handle());
            SetEvent(self.events[set].as_raw_handle());
        }
    }
}

impl Section {
    fn make(readers: Readers) -> Option<Self> {
        let number = NUMBERED.fetch_add(1, Ordering::Relaxed) + 1;
        let pictures = Part::make(number, readers, Object::Picture)?;
        let pointer = Part::make(number, readers, Object::Pointer)?;
        let name = Name::of(BEFORE, stem()?, number, Object::Section);
        let access = Access::new(readers, Right::Read)?;
        // SAFETY: backed by the page file; live attributes, and a name ended
        // by a zero.
        let section = owned(unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                &access.attributes(),
                PAGE_READWRITE,
                0,
                page::SIZE as u32,
                name.as_ptr(),
            )
        })?;
        // SAFETY: the section just made, whole.
        let view = unsafe {
            MapViewOfFile(
                section.as_raw_handle(),
                FILE_MAP_READ | FILE_MAP_WRITE,
                0,
                0,
                page::SIZE,
            )
        };
        if view.Value.is_null() {
            return None;
        }
        let made = Self {
            number,
            readers,
            _section: section,
            view,
            pictures,
            pointer,
            wanted: AtomicBool::new(false),
            asked: AtomicU64::new(0),
        };
        page::prepare(made.words()).then_some(made)
    }

    fn words(&self) -> &[AtomicU64] {
        // SAFETY: the whole view, aligned to a page, zeroed by Windows and
        // mapped as long as this lives; atomics alone touch it.
        unsafe { std::slice::from_raw_parts(self.view.Value.cast(), page::WORDS) }
    }

    fn events(&self) -> impl Iterator<Item = &OwnedHandle> {
        self.pictures.events.iter().chain(&self.pointer.events)
    }

    /// Whether somebody asked so lately that they may have nothing open yet.
    fn just_asked(&self) -> bool {
        let asked = self.asked.load(Ordering::SeqCst);
        // SAFETY: a plain query.
        unsafe { GetTickCount64() }.saturating_sub(asked) <= OPENING
    }

    /// Whether no program has the events open, of those that asked.
    fn read_by_nobody(&self) -> bool {
        !self.just_asked() && self.events().all(|event| handles_to(event) <= 1)
    }

    /// Nobody wants the slot's frames, unless somebody asked between the look
    /// and this.
    fn unwanted(&self) {
        self.wanted.store(false, Ordering::SeqCst);
        if self.just_asked() {
            self.wanted.store(true, Ordering::SeqCst);
        }
    }

    /// Publish `snapshot`, and wake who waits for it. The worker's alone.
    fn publish(&self, snapshot: &mut Snapshot) {
        snapshot.published = self.pictures.next();
        page::publish(self.words(), snapshot);
        self.pictures.wake(snapshot.published);
    }
}

/// The handle a call made, or none where it failed.
fn owned(handle: HANDLE) -> Option<OwnedHandle> {
    // SAFETY: a handle just made, which nothing else owns.
    (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// How many handles are open on an object, in every process; as many as can
/// be where Windows won't say.
fn handles_to(object: &OwnedHandle) -> u32 {
    let mut info = PUBLIC_OBJECT_BASIC_INFORMATION::default();
    // SAFETY: a live handle, and room for the answer.
    let status = unsafe {
        NtQueryObject(
            object.as_raw_handle(),
            ObjectBasicInformation,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
            std::ptr::null_mut(),
        )
    };
    if status < 0 {
        u32::MAX
    } else {
        info.HandleCount
    }
}

/// The performance counter, the clock pictures are timed by.
pub(crate) fn counter() -> u64 {
    let mut now = 0;
    // SAFETY: a live output.
    unsafe { QueryPerformanceCounter(&mut now) };
    now.cast_unsigned()
}

/// Answer a request for the frames of `monitor`, which `slot` has, open to
/// `readers`: none where they can't be shared at all. One request at a time,
/// as [`say`].
pub(crate) fn ask(slot: usize, monitor: &Monitor, readers: Readers) -> Option<Channel> {
    let mut kept = section(slot)?;
    end(&mut kept, |section| section.readers != readers);
    let section = match &mut *kept {
        Some(section) => section,
        none => {
            let section = none.insert(Arc::new(Section::make(readers)?));
            page::publish_monitor(section.words(), monitor);
            section
        }
    };
    // SAFETY: a plain query.
    let now = unsafe { GetTickCount64() };
    section.asked.store(now, Ordering::SeqCst);
    if !section.wanted.swap(true, Ordering::SeqCst) {
        info!("frames asked for, slot={slot} readers={readers:?}");
    }
    Some(Channel {
        version: page::VERSION,
        size: page::SIZE as u32,
        section: section.number,
        monitor: monitor.number,
        stem: *stem()?,
    })
}

/// Have a slot's section be no more where `ends` says so: whoever reads it is
/// told that it's gone, to ask anew and be allowed or not. Its lock is held by
/// who calls this, as by whoever else says which monitor it has.
fn end(kept: &mut Option<Arc<Section>>, ends: impl Fn(&Arc<Section>) -> bool) {
    if let Some(section) = kept.take_if(|section| ends(section)) {
        page::publish_monitor(section.words(), &Monitor::default());
    }
}

/// Say which monitor `slot` has now, where its frames were ever asked for.
pub(crate) fn say(slot: usize, monitor: &Monitor) {
    if let Some(section) = section(slot).as_deref().and_then(Option::as_ref) {
        page::publish_monitor(section.words(), monitor);
    }
}

/// What Windows says of a picture, beside its buffer.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Meta {
    /// When the driver took it, by [`counter`].
    pub(crate) taken: u64,
    pub(crate) frame: u32,
    pub(crate) protected: bool,
    pub(crate) due: u64,
    pub(crate) colour_space: u32,
    pub(crate) sdr_white: u32,
    pub(crate) hdr10: Option<[u16; 12]>,
}

/// The monitor and the swapchain whose pictures are shared.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Source {
    pub(crate) slot: usize,
    /// The monitor's number.
    pub(crate) monitor: u64,
    pub(crate) render_luid: u64,
    pub(crate) refresh: (u32, u32),
}

/// A swapchain's sharing, on its worker's thread.
pub(crate) struct Sharing {
    source: Source,
    /// Where they can make a fence and signal it, from Windows 10 1703 on.
    device: Result<(ID3D11Device5, ID3D11DeviceContext4)>,
    /// Who may read, as of the asking.
    may: Box<dyn Fn() -> Readers>,
    /// A buffer of this swapchain's was open to any program, which may have it
    /// still, whatever it told the driver since.
    exposed: bool,
    /// The slot's section that what's below is in, while somebody wants it.
    section: Option<Arc<Section>>,
    live: Option<Live>,
    /// The pointer as last published.
    said: Option<Pointer>,
    looked: Instant,
    /// It can't be done for this swapchain, as readers are told.
    refused: bool,
}

/// While somebody reads.
struct Live {
    section: Arc<Section>,
    fence: ID3D11Fence,
    buffers: Buffers,
    snapshot: Snapshot,
    /// What the names are of, there as long as these are open: the fence, and
    /// each buffer by its number.
    _fence: OwnedHandle,
    shared: Vec<(u64, OwnedHandle)>,
}

impl Sharing {
    pub(crate) fn new(
        source: Source,
        device: &ID3D11Device,
        may: impl Fn() -> Readers + 'static,
    ) -> Self {
        // SAFETY: a live device, whose context this thread alone uses.
        let context = unsafe { device.GetImmediateContext() };
        Self {
            source,
            device: context.and_then(|context| Ok((device.cast()?, context.cast()?))),
            may: Box::new(may),
            exposed: false,
            section: None,
            live: None,
            said: None,
            looked: Instant::now(),
            refused: false,
        }
    }

    /// The slot's section, while somebody wants its frames.
    fn wanted(&mut self) -> Option<Arc<Section>> {
        let now = section(self.source.slot)?.clone();
        let now = now.filter(|section| section.wanted.load(Ordering::SeqCst));
        if now.as_ref().map(Arc::as_ptr) != self.section.as_ref().map(Arc::as_ptr) {
            self.leave();
            if let Some(section) = now.as_ref().filter(|_| self.refused) {
                self.say_none(section, true);
            }
            self.section.clone_from(&now);
        }
        now
    }

    /// The slot's section is no more, where it's still `mine`.
    fn end(&mut self, mine: &Arc<Section>) {
        if let Some(mut kept) = section(self.source.slot) {
            end(&mut kept, |section| Arc::ptr_eq(section, mine));
        }
        self.leave();
    }

    /// Have nothing of this swapchain's in the section any more.
    fn leave(&mut self) {
        self.live = None;
        self.said = None;
        if let Some(section) = self.section.take().filter(|_| self.refused) {
            self.say_none(&section, false);
        }
    }

    /// Say that no picture is shared now, or, `refused`, that none will be.
    fn say_none(&self, section: &Section, refused: bool) {
        section.publish(&mut Snapshot {
            monitor: self.source.monitor,
            refused,
            ..Default::default()
        });
    }

    /// Windows handed a picture over, in `surface`, which stays the driver's
    /// until it asks for the next.
    pub(crate) fn picture(&mut self, surface: &IUnknown, meta: &Meta) {
        let Some(section) = self.wanted().filter(|_| !self.refused) else {
            return;
        };
        if let Err(error) = self.share(&section, surface, meta) {
            self.live = None;
            self.refused = true;
            self.say_none(&section, true);
            let slot = self.source.slot;
            warn!("a swapchain's frames can't be shared, slot={slot}: {error}");
        }
    }

    fn share(&mut self, section: &Arc<Section>, surface: &IUnknown, meta: &Meta) -> Result<()> {
        if self.live.is_none() {
            if section.readers != (self.may)() {
                // Asked for before the switch was turned.
                self.end(section);
                return Ok(());
            }
            self.exposed |= section.readers == Readers::Users;
        }
        let (device, context) = self.device.as_ref().map_err(Clone::clone)?;
        let live = match &mut self.live {
            Some(live) => live,
            none => none.insert(Live::begin(section, &self.source, device)?),
        };
        // Counted whether or not its buffer can be shared: how long the ones
        // before it stay whole goes by it.
        let sequence = live.snapshot.picture.sequence + 1;
        let texture: ID3D11Texture2D = surface.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a live texture, and room for the answer.
        unsafe { texture.GetDesc(&mut desc) };
        let buffer = if meta.protected {
            0
        } else {
            live.number(&texture, sequence)?
        };
        // SAFETY: the worker's own context, on its thread. The signal lies
        // behind Windows' drawing of this buffer, and is handed to the GPU at
        // once: left in the runtime's own buffer it would hold every reader.
        unsafe {
            context.Signal(&live.fence, sequence)?;
            context.Flush();
        }
        live.snapshot.picture = Picture {
            sequence,
            buffer,
            whole_until: live.buffers.whole_until(sequence),
            frame: meta.frame,
            protected: meta.protected,
            taken: meta.taken,
            due: meta.due,
            width: desc.Width,
            height: desc.Height,
            format: desc.Format.0.cast_unsigned(),
            colour_space: meta.colour_space,
            sdr_white: meta.sdr_white,
            hdr10: meta.hdr10,
        };
        live.buffers.forget(sequence);
        live.snapshot.buffers = live.buffers.numbers();
        section.publish(&mut live.snapshot);
        // Those let go, once the page no longer names them.
        let snapshot = &live.snapshot;
        live.shared.retain(|(number, _)| snapshot.shares(*number));
        Ok(())
    }

    /// The pointer as Windows last said it, `pixels` those of the shape it
    /// names, which go first.
    pub(crate) fn pointer(&mut self, pointer: &Pointer, pixels: &[u8]) {
        let Some(section) = self.wanted() else {
            return;
        };
        if self.said.as_ref() == Some(pointer) {
            return;
        }
        if pointer.shape != 0 && self.said.is_none_or(|said| said.shape != pointer.shape) {
            page::publish_shape(section.words(), pointer.shape, pixels);
        }
        let published = section.pointer.next();
        page::publish_pointer(
            section.words(),
            &Pointer {
                published,
                ..*pointer
            },
        );
        section.pointer.wake(published);
        self.said = Some(*pointer);
    }

    /// Between two pictures. A program that asks while the desktop is still
    /// is given the one Windows handed over last, `held`, as no other comes;
    /// and the sharing ends where nobody reads any more.
    ///
    /// True where **the swapchain is to be given up**: programs that may read
    /// no more can have its buffers.
    #[must_use]
    pub(crate) fn rest(&mut self, held: Option<&(IUnknown, Meta)>) -> bool {
        let looks = self.looked.elapsed() >= LOOK;
        if looks {
            self.looked = Instant::now();
            if self.exposed && (self.may)() == Readers::Administrators {
                if let Some(mine) = self.section.clone() {
                    self.end(&mine);
                }
                return true;
            }
        }
        let Some(section) = self.wanted() else {
            return false;
        };
        if self.live.is_none()
            && let Some((surface, meta)) = held
        {
            self.picture(surface, meta);
        }
        if looks && section.read_by_nobody() {
            // Left at the next picture or rest.
            section.unwanted();
        }
        false
    }
}

impl Drop for Sharing {
    fn drop(&mut self) {
        // The next swapchain's may be shared.
        self.leave();
    }
}

impl Live {
    fn begin(section: &Arc<Section>, source: &Source, device: &ID3D11Device5) -> Result<Self> {
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: a live device, and room for the answer.
        unsafe { device.CreateFence(0, D3D11_FENCE_FLAG_SHARED, &mut fence) }?;
        let fence = some(fence)?;
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        let name = Name::of(
            BEFORE,
            some(stem())?,
            section.number,
            Object::Fence(generation),
        );
        let access = some(Access::new(section.readers, Right::Wait))?;
        // SAFETY: a live fence, made to be shared; live attributes, and a name
        // ended by a zero.
        let shared = unsafe {
            fence.CreateSharedHandle(
                Some(&access.for_sharing()),
                GENERIC_ALL,
                PCWSTR(name.as_ptr()),
            )
        }?;
        info!(
            "frames shared, slot={} generation={generation}",
            source.slot
        );
        Ok(Self {
            section: Arc::clone(section),
            fence,
            buffers: Buffers::new(generation),
            snapshot: Snapshot {
                monitor: source.monitor,
                generation,
                render_luid: source.render_luid,
                refresh: source.refresh,
                ..Default::default()
            },
            _fence: some(owned(shared.0))?,
            shared: Vec::new(),
        })
    }

    /// The number of the buffer `texture` is, shared the first time it's seen.
    fn number(&mut self, texture: &ID3D11Texture2D, sequence: u64) -> Result<u64> {
        let (mut number, mut size) = (0u64, size_of::<u64>() as u32);
        // SAFETY: a live texture; `number` takes as many bytes as said.
        let told =
            unsafe { texture.GetPrivateData(&NUMBER, &mut size, Some((&raw mut number).cast())) };
        if told.is_ok() && self.buffers.use_again(number, sequence) {
            return Ok(number);
        }
        let resource: IDXGIResource1 = texture.cast()?;
        let (number, _) = self.buffers.keep(sequence);
        let section = &self.section;
        let name = Name::of(
            BEFORE,
            some(stem())?,
            section.number,
            Object::Buffer(number),
        );
        let access = some(Access::new(section.readers, Right::Read))?;
        // SAFETY: a live resource and live attributes, a name ended by a zero;
        // and a live texture, which copies its number.
        let handle = unsafe {
            texture.SetPrivateData(
                &NUMBER,
                size_of::<u64>() as u32,
                Some((&raw const number).cast()),
            )?;
            resource.CreateSharedHandle(
                Some(&access.for_sharing()),
                DXGI_SHARED_RESOURCE_READ.0,
                PCWSTR(name.as_ptr()),
            )
        }?;
        self.shared.push((number, some(owned(handle.0))?));
        Ok(number)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // Said to be gone before what it shares is closed, after this.
        self.section.publish(&mut Snapshot {
            monitor: self.snapshot.monitor,
            ..Default::default()
        });
        let generation = self.snapshot.generation;
        info!("frames no longer shared, generation={generation}");
    }
}

/// What a call that succeeded handed over.
fn some<T>(made: Option<T>) -> Result<T> {
    made.ok_or_else(|| windows::Win32::Foundation::E_POINTER.into())
}

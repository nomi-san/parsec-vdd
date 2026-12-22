//! Direct frames: a display's pictures read straight from the driver, the
//! buffers Windows drew them in, opened on a device of the reader's.
//!
//! **Who may is the driver's to say**, by the access lists of what it shares:
//! administrators' programs, and any other once an administrator turned the
//! switch for it ([`set_for_all`]). The pictures show what desktop duplication
//! keeps from an ordinary program: the lock screen, elevation prompts, another
//! person's desktop. Refused, a program duplicates the display instead.
//!
//! **The driver waits for no reader**: Windows draws in a picture's buffer
//! again two pictures later. So a picture is used, and then asked about
//! ([`Frames::is_whole`]), once the GPU has done with it; [`Frames::copy`]
//! does both. `core/parsec-idd.h` is the same for programs in C and C++.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use parsec_idd_proto::control::Channel;
use parsec_idd_proto::frames::{self as page, Name, Object, SIZE, STEM, WORDS, event_at};
pub use parsec_idd_proto::frames::{Picture, Pointer, ShapeKind, Snapshot};
use parsec_idd_proto::{FRAMES_FOR_ALL, SWITCHES};
use windows::Win32::Foundation::{E_ACCESSDENIED, E_FAIL, E_INVALIDARG, HANDLE as Handle};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_FENCE_FLAG_NONE, D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Device5, ID3D11DeviceContext4,
    ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_SHARED_RESOURCE_READ, IDXGIDevice,
};
use windows::core::{Interface, PCWSTR};
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Graphics::Direct3D::{
    D3DKMT_OPENSYNCOBJECTNTHANDLEFROMNAME, D3DKMTOpenSyncObjectNtHandleFromName,
};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GENERIC_READ, GetLastError, HANDLE,
    STATUS_ACCESS_DENIED, UNICODE_STRING, WAIT_ABANDONED_0, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, REG_DWORD, RRF_RT_REG_DWORD, RegCloseKey,
    RegDeleteKeyValueW, RegDeleteKeyW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
    RegSetKeyValueW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, OpenEventW, OpenMutexW, ReleaseMutex, WaitForMultipleObjects, WaitForSingleObject,
};

use crate::controller::Error as Refusal;

/// How long a wait goes on without a look at the page: a publish it missed as
/// it began, and a display that went, are seen by then.
const SLICE: Duration = Duration::from_millis(100);
/// How often what's read is read again where the driver moved on meanwhile.
const ATTEMPTS: usize = 4;
/// How long the GPU has to do with a picture before it's taken to hang.
const GPU: Duration = Duration::from_secs(1);
/// Where the driver's names are: the machine's. The tests make them in their
/// own session.
const BEFORE: &str = if cfg!(test) { "" } else { "Global\\" };

/// Whether any program of a person signed in may read the displays' frames,
/// and not administrators' alone.
pub fn for_all() -> bool {
    is_on(HKEY_LOCAL_MACHINE, SWITCHES)
}

fn is_on(root: HKEY, key: &str) -> bool {
    let (key, name) = (wide(key), wide(FRAMES_FOR_ALL));
    let (mut on, mut size) = (0u32, size_of::<u32>() as u32);
    // SAFETY: names ended by a zero, and room for a number of the size said.
    let read = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut on).cast(),
            &mut size,
        )
    };
    read == ERROR_SUCCESS && on != 0
}

/// Let any program of a person signed in read the displays' frames, or
/// administrators' alone again, which the driver sees within a second: it
/// takes an administrator, and answers with Windows' error where it's none.
pub fn set_for_all(on: bool) -> Result<(), u32> {
    turn(HKEY_LOCAL_MACHINE, SWITCHES, on)
}

/// Off, the switch is gone, and so is its key where nothing else is in it.
fn turn(root: HKEY, key: &str, on: bool) -> Result<(), u32> {
    let (key, name) = (wide(key), wide(FRAMES_FOR_ALL));
    let value = 1u32;
    // SAFETY: names ended by a zero, and a number of the size said.
    let error = unsafe {
        if on {
            RegSetKeyValueW(
                root,
                key.as_ptr(),
                name.as_ptr(),
                REG_DWORD,
                (&raw const value).cast(),
                size_of::<u32>() as u32,
            )
        } else {
            RegDeleteKeyValueW(root, key.as_ptr(), name.as_ptr())
        }
    };
    if !on && is_empty(root, &key) {
        // SAFETY: a name ended by a zero. Left behind, it says nothing.
        unsafe { RegDeleteKeyW(root, key.as_ptr()) };
    }
    match error {
        ERROR_SUCCESS => Ok(()),
        // Off already.
        ERROR_FILE_NOT_FOUND if !on => Ok(()),
        error => Err(error),
    }
}

/// Whether a key is there with nothing in it.
fn is_empty(root: HKEY, key: &[u16]) -> bool {
    let (mut open, mut keys, mut values) = (std::ptr::null_mut(), 0u32, 0u32);
    let none = std::ptr::null_mut::<u32>;
    // SAFETY: a name ended by a zero; `open` takes the key, closed once.
    unsafe {
        if RegOpenKeyExW(root, key.as_ptr(), 0, KEY_QUERY_VALUE, &mut open) != ERROR_SUCCESS {
            return false;
        }
        let told = RegQueryInfoKeyW(
            open,
            std::ptr::null_mut(),
            none(),
            std::ptr::null(),
            &mut keys,
            none(),
            none(),
            &mut values,
            none(),
            none(),
            none(),
            std::ptr::null_mut(),
        );
        RegCloseKey(open);
        told == ERROR_SUCCESS && keys == 0 && values == 0
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Why a display's frames can't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoFrames {
    /// This program may not.
    Denied,
    /// The driver installed is older than direct frames.
    Older,
    /// The display is gone, or the driver.
    Gone,
    /// The display is rendered on another GPU than the device given.
    OtherGpu,
    /// The driver can't share the display's pictures, as its GPU's driver has
    /// it.
    NotShared,
    /// Windows protects the picture from being copied. Another may come that
    /// it doesn't.
    Protected,
    /// Anything else Windows refused.
    Failed(windows::core::Error),
}

impl From<windows::core::Error> for NoFrames {
    fn from(error: windows::core::Error) -> Self {
        if error.code() == E_ACCESSDENIED {
            Self::Denied
        } else {
            Self::Failed(error)
        }
    }
}

/// Windows' last error, as why there are no frames.
fn last() -> NoFrames {
    // SAFETY: a plain query.
    match unsafe { GetLastError() } {
        ERROR_ACCESS_DENIED => NoFrames::Denied,
        // Closed since the driver answered: it ended.
        ERROR_FILE_NOT_FOUND => NoFrames::Gone,
        code => NoFrames::Failed(windows::core::HRESULT::from_win32(code).into()),
    }
}

/// The handle a call opened, or why it didn't.
fn owned(handle: HANDLE) -> Result<OwnedHandle, NoFrames> {
    if handle.is_null() {
        return Err(last());
    }
    // SAFETY: a handle just opened, which nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// What a wait ended on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    /// A picture, the pointer or both were published since they were last
    /// taken.
    Published,
    /// Nothing was, in the time given.
    Nothing,
    /// Nor was anything, as Windows isn't drawing the display: its mode is
    /// changing, or it's off the desktop or asleep.
    Dark,
    /// The display is gone, or the driver.
    Gone,
}

/// A picture taken: **Windows' own buffer, to be read only, and soon**.
#[derive(Debug, Clone)]
pub struct Taken {
    /// On the reader's device, whose work after the taking waits by itself
    /// until Windows has drawn the picture.
    pub texture: ID3D11Texture2D,
    /// What the driver says of it.
    pub picture: Picture,
    /// The page it was taken from.
    from: Snapshot,
}

/// A display's frames, on a device of the reader's.
pub struct Frames {
    channel: Opened,
    device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    /// The device's GPU, by its LUID.
    gpu: u64,
    /// The swapchain's fence, with the generation it's of.
    fence: Option<(u64, ID3D11Fence)>,
    /// The buffers open here, by their numbers.
    buffers: Vec<(u64, ID3D11Texture2D)>,
    /// The generation and frame number of the picture taken last.
    last: Option<(u64, u32)>,
    /// How many times each part was published when [`Frames::wait`] last told
    /// of it, or it was read since; and the pointer's when it was read.
    pictures_told: u64,
    pointers_told: u64,
    pointers: u64,
    /// Tells when the GPU has done what was asked of it so far.
    done: (ID3D11Fence, u64, OwnedHandle),
}

impl Frames {
    /// Of the display at `index`, to be read on `device`, which must be on the
    /// GPU that renders it, and is used from this thread alone.
    pub fn open(index: u32, device: &ID3D11Device) -> Result<Self, NoFrames> {
        let slot = u8::try_from(index).map_err(|_| NoFrames::Gone)?;
        let channel = crate::Controller::open()
            .and_then(|controller| controller.frames(slot))
            .map_err(|refusal| match refusal {
                Refusal::NoFrames => NoFrames::Older,
                Refusal::Denied => NoFrames::Denied,
                // Windows wouldn't have the driver make what it shares.
                Refusal::Full => NoFrames::NotShared,
                _ => NoFrames::Gone,
            })?;
        Self::of(&channel, device)
    }

    fn of(channel: &Channel, device: &ID3D11Device) -> Result<Self, NoFrames> {
        let channel = Opened::open(channel)?;
        let device: ID3D11Device5 = device.cast()?;
        // SAFETY: plain calls on a live device; the event is this one's own.
        unsafe {
            let luid = device
                .cast::<IDXGIDevice>()?
                .GetAdapter()?
                .GetDesc()?
                .AdapterLuid;
            let mut fence = None;
            device.CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)?;
            let event = owned(CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()))?;
            Ok(Self {
                channel,
                context: device.GetImmediateContext()?.cast()?,
                gpu: (u64::from(luid.HighPart.cast_unsigned()) << 32) | u64::from(luid.LowPart),
                device,
                fence: None,
                buffers: Vec::new(),
                last: None,
                pictures_told: 0,
                pointers_told: 0,
                pointers: 0,
                done: (fence.ok_or(NoFrames::Failed(E_FAIL.into()))?, 0, event),
            })
        }
    }

    /// Wait until a picture or the pointer is published, for `timeout` at
    /// most. **Each is told once**, taken or not: one that isn't would else
    /// have a program that has no use for it wait no more.
    pub fn wait(&mut self, timeout: Duration) -> Waited {
        let until = Instant::now() + timeout;
        loop {
            if !self.channel.shows_it() {
                return Waited::Gone;
            }
            // What can't be read is no news: the driver may have ended as it
            // wrote, which the wait below is told of.
            let words = self.channel.words();
            let picture = page::read(words).map_or(self.pictures_told, |now| now.published);
            let pointer = page::read_pointer(words).map_or(self.pointers_told, |now| now.published);
            if picture != self.pictures_told || pointer != self.pointers_told {
                self.pictures_told = picture;
                self.pointers_told = pointer;
                return Waited::Published;
            }
            let left = until.saturating_duration_since(Instant::now()).min(SLICE);
            if left.is_zero() && Instant::now() >= until {
                let drawn = page::read(words).is_none_or(|now| now.generation != 0 || now.refused);
                return if drawn { Waited::Nothing } else { Waited::Dark };
            }
            let handles = [
                self.channel.driver.as_raw_handle(),
                self.channel.pictures[event_at(picture + 1)].as_raw_handle(),
                self.channel.pointer[event_at(pointer + 1)].as_raw_handle(),
            ];
            // SAFETY: three live handles, each one to wait on.
            let woke = unsafe {
                WaitForMultipleObjects(3, handles.as_ptr(), 0, left.as_millis().max(1) as u32)
            };
            if woke == WAIT_OBJECT_0 || woke == WAIT_ABANDONED_0 {
                // This thread's now, the driver having ended: passed on, for
                // any other reader to wake as well.
                // SAFETY: a live mutex.
                unsafe { ReleaseMutex(self.channel.driver.as_raw_handle()) };
                return Waited::Gone;
            }
        }
    }

    /// The display's latest picture, where it's another than the last one
    /// taken; none where it isn't.
    pub fn take(&mut self) -> Result<Option<Taken>, NoFrames> {
        for _ in 0..ATTEMPTS {
            if !self.channel.shows_it() {
                return Err(NoFrames::Gone);
            }
            let Some(now) = page::read(self.channel.words()) else {
                return Ok(None);
            };
            self.pictures_told = now.published;
            if now.refused {
                return Err(NoFrames::NotShared);
            }
            let picture = now.picture;
            let this = Some((now.generation, picture.frame));
            if now.generation == 0 || now.monitor != self.channel.monitor || self.last == this {
                return Ok(None);
            }
            if picture.protected {
                self.last = this;
                return Err(NoFrames::Protected);
            }
            if now.render_luid != self.gpu {
                return Err(NoFrames::OtherGpu);
            }
            let Some((fence, texture)) = self.opened(&now)? else {
                continue;
            };
            // SAFETY: this device's own context, and a value the driver has
            // had signalled behind Windows' drawing.
            unsafe { self.context.Wait(&fence, picture.sequence) }?;
            self.last = this;
            return Ok(Some(Taken {
                texture,
                picture,
                from: now,
            }));
        }
        Ok(None)
    }

    /// The fence and the buffer of `now`'s picture, open here; none where the
    /// driver moved on before they were.
    fn opened(
        &mut self,
        now: &Snapshot,
    ) -> Result<Option<(ID3D11Fence, ID3D11Texture2D)>, NoFrames> {
        self.buffers.retain(|(number, _)| now.shares(*number));
        // Refused what the page no longer names is no refusal.
        let moved_on = |channel: &Opened, number: u64| {
            page::read(channel.words()).is_none_or(|again| {
                again.generation != now.generation || (number != 0 && !again.shares(number))
            })
        };
        let fence = match &self.fence {
            Some((generation, fence)) if *generation == now.generation => fence.clone(),
            _ => match self.channel.fence(&self.device, now.generation) {
                Ok(fence) => {
                    self.fence = Some((now.generation, fence.clone()));
                    fence
                }
                Err(_) if moved_on(&self.channel, 0) => return Ok(None),
                Err(refused) => return Err(refused),
            },
        };
        let number = now.picture.buffer;
        if let Some((_, texture)) = self.buffers.iter().find(|(known, _)| *known == number) {
            return Ok(Some((fence, texture.clone())));
        }
        match self.channel.buffer(&self.device, number) {
            Ok(texture) => {
                self.buffers.push((number, texture.clone()));
                Ok(Some((fence, texture)))
            }
            Err(_) if moved_on(&self.channel, number) => Ok(None),
            Err(refused) => Err(refused),
        }
    }

    /// Whether `taken` is still whole. **True only of what the GPU has done
    /// by now**: to be asked once it's through with the picture. Where it
    /// isn't, the next [`Frames::take`] gives the latest, the same picture
    /// again on a desktop gone still.
    pub fn is_whole(&mut self, taken: &Taken) -> bool {
        let whole = page::read(self.channel.words()).is_some_and(|now| now.whole(&taken.from));
        if !whole {
            self.last = None;
        }
        whole
    }

    /// Copy `taken` into `texture`, of its size and format and with one mip,
    /// slice and sample as it has, and wait for the GPU: whether the copy is
    /// whole. Where it isn't, take the latest.
    pub fn copy(&mut self, taken: &Taken, texture: &ID3D11Texture2D) -> Result<bool, NoFrames> {
        // Direct3D copies nothing between two that differ, and doesn't say.
        if kind_of(texture) != kind_of(&taken.texture) {
            return Err(NoFrames::Failed(E_INVALIDARG.into()));
        }
        // SAFETY: both textures are this device's.
        unsafe { self.context.CopyResource(texture, &taken.texture) };
        self.settle()?;
        Ok(self.is_whole(taken))
    }

    /// Wait until the GPU has done all it was asked so far.
    fn settle(&mut self) -> Result<(), NoFrames> {
        let (fence, value, event) = &mut self.done;
        *value += 1;
        let until = Instant::now() + GPU;
        // SAFETY: this device's own context and fence, and a live event.
        unsafe {
            fence.SetEventOnCompletion(*value, Handle(event.as_raw_handle()))?;
            self.context.Signal(&*fence, *value)?;
            self.context.Flush();
            // The fence says, not the event, which may be set for a wait
            // before that ran out.
            loop {
                match fence.GetCompletedValue() {
                    u64::MAX => return Err(NoFrames::Failed(DXGI_ERROR_DEVICE_REMOVED.into())),
                    done if done >= *value => return Ok(()),
                    _ => {}
                }
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(NoFrames::Failed(DXGI_ERROR_DEVICE_HUNG.into()));
                }
                WaitForSingleObject(event.as_raw_handle(), left.as_millis() as u32 + 1);
            }
        }
    }

    /// The pointer, where the driver said more of it since it was last asked.
    pub fn pointer(&mut self) -> Option<Pointer> {
        let now = page::read_pointer(self.channel.words())?;
        let news = now.published != self.pointers;
        self.pointers = now.published;
        self.pointers_told = now.published;
        news.then_some(now)
    }

    /// The pixels of the shape `pointer` names, its rows [`Pointer::pitch`]
    /// apart; none where Windows has set another since.
    pub fn shape(&self, pointer: &Pointer) -> Option<Vec<u8>> {
        let mut pixels = vec![0; pointer.shape_bytes()];
        page::read_shape(self.channel.words(), pointer.shape, &mut pixels)
            .filter(|&length| length == pixels.len())
            .map(|_| pixels)
    }
}

/// What two textures have to share for one to be copied into the other.
fn kind_of(texture: &ID3D11Texture2D) -> (u32, u32, DXGI_FORMAT, [u32; 3]) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a live texture, and room for the answer.
    unsafe { texture.GetDesc(&mut desc) };
    let shape = [desc.MipLevels, desc.ArraySize, desc.SampleDesc.Count];
    (desc.Width, desc.Height, desc.Format, shape)
}

/// The driver's answer, opened.
struct Opened {
    stem: [u16; STEM],
    section: u32,
    /// The mutex the driver owns as long as it runs.
    driver: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    /// Open, these tell the driver that somebody reads.
    pictures: [OwnedHandle; 2],
    pointer: [OwnedHandle; 2],
    /// The monitor asked for.
    monitor: u64,
}

// SAFETY: kernel objects any thread may use, and a view read through atomics
// alone.
unsafe impl Send for Opened {}

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: the view this mapped, which nothing reads after.
        unsafe { UnmapViewOfFile(self.view) };
    }
}

impl Opened {
    fn open(channel: &Channel) -> Result<Self, NoFrames> {
        if channel.version != page::VERSION || channel.size as usize != SIZE {
            return Err(NoFrames::Older);
        }
        let (stem, section) = (channel.stem, channel.section);
        let name = |object| Name::of(BEFORE, &stem, section, object);
        let event = |object| {
            // SAFETY: a name ended by a zero.
            owned(unsafe { OpenEventW(SYNCHRONIZE, 0, name(object).as_ptr()) })
        };
        let pictures = [event(Object::Picture(0))?, event(Object::Picture(1))?];
        let pointer = [event(Object::Pointer(0))?, event(Object::Pointer(1))?];
        // SAFETY: names ended by a zero; the view holds the section open.
        let (driver, view) = unsafe {
            let driver = Name::driver(BEFORE, &stem);
            let driver = owned(OpenMutexW(SYNCHRONIZE, 0, driver.as_ptr()))?;
            let page = name(Object::Section);
            let page = owned(OpenFileMappingW(FILE_MAP_READ, 0, page.as_ptr()))?;
            let view = MapViewOfFile(page.as_raw_handle(), FILE_MAP_READ, 0, 0, SIZE);
            (driver, view)
        };
        if view.Value.is_null() {
            return Err(last());
        }
        let opened = Self {
            stem,
            section,
            driver,
            view,
            pictures,
            pointer,
            monitor: channel.monitor,
        };
        if page::is_ours(opened.words()) {
            Ok(opened)
        } else {
            Err(NoFrames::Older)
        }
    }

    fn words(&self) -> &[AtomicU64] {
        // SAFETY: the whole view, aligned to a page and mapped as long as this
        // lives; read through atomics alone.
        unsafe { std::slice::from_raw_parts(self.view.Value.cast(), WORDS) }
    }

    /// Whether the slot still has the monitor asked for.
    fn shows_it(&self) -> bool {
        page::read_monitor(self.words()).is_some_and(|now| now.number == self.monitor)
    }

    fn buffer(&self, device: &ID3D11Device5, number: u64) -> Result<ID3D11Texture2D, NoFrames> {
        let name = Name::of(BEFORE, &self.stem, self.section, Object::Buffer(number));
        // SAFETY: a name ended by a zero.
        let texture = unsafe {
            device.OpenSharedResourceByName(PCWSTR(name.as_ptr()), DXGI_SHARED_RESOURCE_READ.0)
        }?;
        Ok(texture)
    }

    /// Open a swapchain's fence. **Direct3D 11 opens one by a handle alone**,
    /// so the handle comes from the call under it that takes a name, in the
    /// kernel's own form.
    fn fence(&self, device: &ID3D11Device5, generation: u64) -> Result<ID3D11Fence, NoFrames> {
        let name = Name::of(
            &folder(),
            &self.stem,
            self.section,
            Object::Fence(generation),
        );
        let bytes = size_of_val(name.as_slice()) as u16;
        let name = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: name.as_ptr().cast_mut(),
        };
        let mut attributes = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            ObjectName: &raw const name,
            ..Default::default()
        };
        let mut ask = D3DKMT_OPENSYNCOBJECTNTHANDLEFROMNAME {
            dwDesiredAccess: GENERIC_READ,
            pObjAttrib: &raw mut attributes,
            ..Default::default()
        };
        // SAFETY: a name and attributes alive for the call.
        let status = unsafe { D3DKMTOpenSyncObjectNtHandleFromName(&mut ask) };
        match status {
            STATUS_ACCESS_DENIED => return Err(NoFrames::Denied),
            refused if refused < 0 => {
                let refused = windows::Win32::Foundation::NTSTATUS(refused).to_hresult();
                return Err(NoFrames::Failed(refused.into()));
            }
            _ => {}
        }
        let handle = owned(ask.hNtHandle)?;
        let mut fence: Option<ID3D11Fence> = None;
        // SAFETY: a handle of this process's own.
        unsafe { device.OpenSharedFence(Handle(handle.as_raw_handle()), &mut fence) }?;
        fence.ok_or(NoFrames::Failed(E_FAIL.into()))
    }
}

/// Where the names are in the kernel's own form.
fn folder() -> String {
    #[cfg(test)]
    {
        let mut session = 0;
        // SAFETY: this process's own number, and room for the answer.
        unsafe {
            windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId(
                std::process::id(),
                &mut session,
            )
        };
        if session != 0 {
            return format!("\\Sessions\\{session}\\BaseNamedObjects\\");
        }
    }
    "\\BaseNamedObjects\\".into()
}

/// The driver's own half, run here against this reader.
#[cfg(test)]
#[path = "../../idd/src/frames.rs"]
#[allow(dead_code)]
mod driver;

/// What a reader goes through, `core/parsec-idd.h`'s as well.
#[cfg(test)]
mod scenes;

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

    use super::*;

    /// A key of this test's own, of the person's that runs it.
    struct Key(String);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: a name ended by a zero.
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()) };
        }
    }

    impl Key {
        fn is_there(&self) -> bool {
            let mut open = std::ptr::null_mut();
            let name = wide(&self.0);
            // SAFETY: a name ended by a zero; the key is closed once.
            unsafe {
                let there = RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    name.as_ptr(),
                    0,
                    KEY_QUERY_VALUE,
                    &mut open,
                ) == ERROR_SUCCESS;
                if there {
                    RegCloseKey(open);
                }
                there
            }
        }
    }

    #[test]
    fn a_switch_turned_off_leaves_nothing_behind() {
        let id = std::process::id();
        let key = Key(format!("SOFTWARE\\ParsecDisplay-test-{id}"));
        let is_on = || is_on(HKEY_CURRENT_USER, &key.0);
        let turn = |on| turn(HKEY_CURRENT_USER, &key.0, on);
        assert!(!is_on());
        assert_eq!(turn(false), Ok(()), "off already");
        assert_eq!((turn(true), is_on()), (Ok(()), true));
        assert_eq!((turn(false), is_on()), (Ok(()), false));
        assert!(!key.is_there());
        // What else is kept there stays, and its key with it.
        let other = 5u32;
        // SAFETY: names ended by a zero, and a number of the size said.
        let kept = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(&key.0).as_ptr(),
                wide("Other").as_ptr(),
                REG_DWORD,
                (&raw const other).cast(),
                size_of::<u32>() as u32,
            )
        };
        assert_eq!(kept, ERROR_SUCCESS);
        assert_eq!((turn(true), turn(false)), (Ok(()), Ok(())));
        assert!(!is_on() && key.is_there());
    }

    impl scenes::Reader for Frames {
        type Taken = Taken;

        fn open(channel: &Channel, device: &ID3D11Device) -> Result<Self, NoFrames> {
            Self::of(channel, device)
        }
        fn wait(&mut self, timeout: Duration) -> Waited {
            self.wait(timeout)
        }
        fn take(&mut self) -> Result<Option<Taken>, NoFrames> {
            self.take()
        }
        fn picture(taken: &Taken) -> Picture {
            taken.picture
        }
        fn is_whole(&mut self, taken: &Taken) -> bool {
            self.is_whole(taken)
        }
        fn copy(&mut self, taken: &Taken, texture: &ID3D11Texture2D) -> Result<bool, NoFrames> {
            self.copy(taken, texture)
        }
        fn pointer(&mut self) -> Option<Pointer> {
            self.pointer()
        }
        fn shape(&self, pointer: &Pointer) -> Option<Vec<u8>> {
            self.shape(pointer)
        }
        fn buffers(&self) -> usize {
            self.buffers.len()
        }
        fn swap_driver(&mut self, mutex: OwnedHandle) -> OwnedHandle {
            std::mem::replace(&mut self.channel.driver, mutex)
        }
        fn swap_page(&mut self, page: *mut core::ffi::c_void) -> *mut core::ffi::c_void {
            std::mem::replace(&mut self.channel.view.Value, page)
        }
        fn fence(&self) -> ID3D11Fence {
            self.fence.clone().unwrap().1
        }
        fn done_event(&self) -> HANDLE {
            self.done.2.as_raw_handle()
        }
    }

    macro_rules! play {
        ($($scene:ident)*) => {
            $(#[test]
            fn $scene() {
                scenes::$scene::<Frames>();
            })*
        };
    }

    play! {
        pictures_come_as_windows_drew_them
        hdr_comes_and_goes_from_one_picture_to_the_next
        a_picture_taken_too_late_is_told
        a_texture_unlike_the_picture_is_refused
        a_still_desktops_picture_is_given_to_who_asks_later
        the_end_of_a_swapchain_and_of_its_monitor_are_told
        protected_content_is_told
        pictures_that_cant_be_shared_are_told
        a_device_on_another_gpu_is_told
        the_pointer_comes_beside_the_pictures
        what_is_not_taken_is_told_once
        every_reader_wakes
        who_may_read_is_the_drivers_to_say
        the_sharing_ends_when_it_should
        the_drivers_end_is_told_to_every_reader
        a_driver_that_ends_as_it_writes_is_told
        a_slow_gpu_is_waited_for
    }
}

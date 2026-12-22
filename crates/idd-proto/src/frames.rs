//! Direct frames: what the driver publishes of the pictures Windows hands it
//! for a monitor, in a section other programs map.
//!
//! **One writer, any number of readers, and nobody waits on anybody.** Each
//! part of the section has one writer and a sequence lock: the sequence is odd
//! while it writes, and a reader that overlapped a write reads again. Every
//! word is an atomic, so a reader in another process that meets a write half
//! done reads values, never torn memory. A reader maps the section read-only.
//!
//! **The layout stays.** Programs outside this repository read it through
//! `core/parsec-idd.h`: within a [`VERSION`] no word moves or changes its
//! meaning. A new one goes into a part's spare words, and [`REVISION`] tells
//! of it.
//!
//! The parts, each at a place of its own:
//! - the monitor the section's slot has now, if any;
//! - the latest picture: the swapchain it came from, the buffer that holds
//!   it, its format and colours, and how long it stays whole;
//! - the pointer, which Windows draws into no picture;
//! - the pointer's shape, its pixels.
//!
//! The section, its events, each swapchain's fence and each buffer are
//! objects of Windows' with a name ([`Name`]), and who may open one is the
//! object's own access list to say.

use core::fmt::Write;
use core::sync::atomic::{AtomicU64, Ordering, fence};

/// The layout's version: a reader refuses any other.
pub const VERSION: u32 = 1;
/// How many times words were added since the version's first.
pub const REVISION: u32 = 0;
/// The section's first word, `piddfrms`.
pub const MAGIC: u64 = u64::from_le_bytes(*b"piddfrms");

/// The most buffers the picture's part names at once.
pub const MAX_BUFFERS: usize = 16;
/// The largest pointer reported beside the pictures, in pixels a side. A
/// larger one Windows draws into them.
pub const POINTER_SIDE: u32 = 256;
/// The most bytes a shape's pixels take, four a pixel.
pub const SHAPE_BYTES: usize = (POINTER_SIDE * POINTER_SIDE * 4) as usize;

/// One of Windows' pages.
const PAGE: usize = 4096;

// The section, in words of eight bytes: the head, then each part's lock, its
// words after it. Between the parts is room for words to come.
const W_MAGIC: usize = 0;
const W_VERSION: usize = 1;
/// The monitor's part.
pub const W_MONITOR: usize = 8;
/// The picture's part.
pub const W_PICTURE: usize = 32;
/// The pointer's part.
pub const W_POINTER: usize = 160;
/// The shape's part: from the second page.
pub const W_SHAPE: usize = PAGE / 8;

const M_NUMBER: usize = 0;
const M_TARGET: usize = 1;
const M_ADAPTER: usize = 2;
const M_WORDS: usize = 3;

const P_PUBLISHED: usize = 0;
const P_MONITOR: usize = 1;
const P_GENERATION: usize = 2;
const P_RENDER: usize = 3;
const P_REFRESH: usize = 4;
const P_SEQUENCE: usize = 5;
const P_BUFFER: usize = 6;
const P_WHOLE_UNTIL: usize = 7;
const P_FRAME: usize = 8;
const P_TAKEN: usize = 9;
const P_DUE: usize = 10;
const P_SIZE: usize = 11;
const P_FORMAT: usize = 12;
const P_WHITE: usize = 13;
const P_HDR10: usize = 14;
/// The buffers' numbers.
const P_BUFFERS: usize = 32;
const P_WORDS: usize = P_BUFFERS + MAX_BUFFERS;

const C_PUBLISHED: usize = 0;
const C_FLAGS: usize = 1;
const C_PLACE: usize = 2;
const C_SHAPE: usize = 3;
const C_SIZE: usize = 4;
const C_PITCH: usize = 5;
const C_HOT: usize = 6;
const C_WORDS: usize = 7;

const S_NUMBER: usize = 0;
const S_BYTES: usize = 1;
const S_PIXELS: usize = 2;

const _: () = assert!(W_MONITOR + 1 + M_WORDS <= W_PICTURE);
const _: () = assert!(W_PICTURE + 1 + P_WORDS <= W_POINTER);
const _: () = assert!(W_POINTER + 1 + C_WORDS <= W_SHAPE);

/// The section's size in bytes, whole pages.
pub const SIZE: usize = (8 * (W_SHAPE + 1 + S_PIXELS) + SHAPE_BYTES).div_ceil(PAGE) * PAGE;
/// The section's length in words.
pub const WORDS: usize = SIZE / 8;

/// [`Picture::protected`], in the flags beside the frame's number.
const PROTECTED: u32 = 1;
/// [`Picture::hdr10`] is given.
const HDR10: u32 = 2;
/// [`Snapshot::refused`].
const REFUSED: u32 = 4;

const HARDWARE: u64 = 1;
const VISIBLE: u64 = 2;
const PLACED: u64 = 4;

/// How many times a reader tries before taking the writer to be stuck mid
/// write, as one that died is.
const ATTEMPTS: u32 = 64;

/// Two halves in one word.
const fn pair(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | low as u64
}

const fn halves(word: u64) -> (u32, u32) {
    ((word >> 32) as u32, word as u32)
}

/// The longest a name's stem is, in characters with the zero that ends it.
pub const STEM: usize = 64;
/// The longest name, the same way.
pub const NAME: usize = 128;

/// What the driver shares of a monitor's frames, each under a name of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Object {
    /// The section, to map and read.
    Section,
    /// An event of the pictures' part, by [`event_at`].
    Picture(usize),
    /// An event of the pointer's part, the same way.
    Pointer(usize),
    /// A swapchain's fence, by its generation.
    Fence(u64),
    /// A buffer, by its number.
    Buffer(u64),
}

/// An object's name: the stem the driver answers a request for frames with,
/// another each time it starts, so nobody has the name before it; the number
/// of the section it goes with; and what the object is. Global to the machine,
/// so a program elsewhere than in the driver's session opens it as
/// `Global\NAME`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Name {
    text: [u16; NAME],
    len: usize,
}

impl Name {
    /// `before`, such as `Global\`, and the name of `object` of the section
    /// numbered `section`.
    pub fn of(before: &str, stem: &[u16; STEM], section: u32, object: Object) -> Self {
        let mut name = Self::stem(before, stem);
        let _ = match object {
            Object::Section => write!(name, "-{section}-section"),
            Object::Picture(event) => write!(name, "-{section}-picture-{event}"),
            Object::Pointer(event) => write!(name, "-{section}-pointer-{event}"),
            Object::Fence(generation) => write!(name, "-{section}-fence-{generation}"),
            Object::Buffer(number) => write!(name, "-{section}-buffer-{number}"),
        };
        name
    }

    /// The name of the mutex the driver owns for as long as it runs: whoever
    /// waits for it wakes when the driver ends.
    pub fn driver(before: &str, stem: &[u16; STEM]) -> Self {
        let mut name = Self::stem(before, stem);
        let _ = name.write_str("-driver");
        name
    }

    fn stem(before: &str, stem: &[u16; STEM]) -> Self {
        let mut name = Self {
            text: [0; NAME],
            len: 0,
        };
        let _ = name.write_str(before);
        for &unit in stem.iter().take_while(|&&unit| unit != 0) {
            name.push(unit);
        }
        name
    }

    fn push(&mut self, unit: u16) {
        // The last stays zero.
        if let Some(place) = self.text.get_mut(self.len).filter(|_| self.len + 1 < NAME) {
            *place = unit;
            self.len += 1;
        }
    }

    /// In UTF-16, ended by a zero, as Windows takes it.
    pub fn as_ptr(&self) -> *const u16 {
        self.text.as_ptr()
    }

    /// The characters, without the zero.
    pub fn as_slice(&self) -> &[u16] {
        self.text.get(..self.len).unwrap_or_default()
    }
}

impl Write for Name {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        text.encode_utf16().for_each(|unit| self.push(unit));
        Ok(())
    }
}

/// Which of a part's two events is set once it was published `count` times;
/// the other is reset by then. **So any number of readers wake at each
/// publish**: one that has seen `count` waits on the event of `count + 1`,
/// and reads the part again every so often, as two publishes before its wait
/// began have reset that event.
pub const fn event_at(count: u64) -> usize {
    (count & 1) as usize
}

/// The monitor a section's slot has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Monitor {
    /// Another for each monitor plugged, however often one is plugged again
    /// for a mode or a name; zero for none.
    pub number: u64,
    /// Where Windows put it, as `QueryDisplayConfig` names it.
    pub os_target_id: u32,
    pub os_adapter_luid: u64,
}

impl Monitor {
    fn encode(&self) -> [u64; M_WORDS] {
        let mut words = [0; M_WORDS];
        put(&mut words, M_NUMBER, self.number);
        put(&mut words, M_TARGET, u64::from(self.os_target_id));
        put(&mut words, M_ADAPTER, self.os_adapter_luid);
        words
    }

    fn decode(words: &[u64; M_WORDS]) -> Option<Self> {
        Some(Self {
            number: get(words, M_NUMBER),
            os_target_id: u32::try_from(get(words, M_TARGET)).ok()?,
            os_adapter_luid: get(words, M_ADAPTER),
        })
    }
}

/// The latest picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Picture {
    /// The fence's value once Windows has drawn it, one more for each picture
    /// the driver takes; zero before the first of a swapchain.
    pub sequence: u64,
    /// The number of the buffer that holds it ([`Object::Buffer`]); zero
    /// where it can't be shared, as one with protected content.
    pub buffer: u64,
    /// It's whole while [`Picture::sequence`] of the latest is below this:
    /// from then on Windows may be writing its buffer again.
    pub whole_until: u64,
    /// Windows' own number for it. The same again is the same picture: a
    /// desktop that stills is handed over once more, in another buffer.
    pub frame: u32,
    /// Windows says its content is protected from being copied.
    pub protected: bool,
    /// When the driver took it, by the performance counter.
    pub taken: u64,
    /// When Windows means it to be shown, by the same clock.
    pub due: u64,
    pub width: u32,
    pub height: u32,
    /// Its `DXGI_FORMAT`. **It may differ from one picture to the next.**
    pub format: u32,
    /// Its `DXGI_COLOR_SPACE_TYPE`.
    pub colour_space: u32,
    /// The white of SDR content in it, in nits; 80 where HDR is off.
    pub sdr_white: u32,
    /// The HDR10 metadata a program gave for it, in the order Windows has it:
    /// the red, green and blue primaries and the white point, x then y, by
    /// 50,000; the mastering display's most nits and its least by 10,000;
    /// the content's brightest and its brightest average, in nits.
    pub hdr10: Option<[u16; 12]>,
}

/// One consistent reading of the picture's part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Snapshot {
    /// How many times the part was published, which its events go by.
    pub published: u64,
    /// The monitor it's of, as [`Monitor::number`].
    pub monitor: u64,
    /// The swapchain's, another for each; zero while there's none, and then
    /// nothing below holds. Its fence ([`Object::Fence`]) reaches a picture's
    /// sequence once Windows has drawn it.
    pub generation: u64,
    /// There's none because its pictures can't be shared, as the GPU's driver
    /// has it. None comes until the next swapchain: a reader duplicates the
    /// display instead.
    pub refused: bool,
    /// The GPU it renders on, by its LUID: the only one that opens a buffer.
    pub render_luid: u64,
    /// The refresh rate Windows set the monitor to, as a fraction.
    pub refresh: (u32, u32),
    pub picture: Picture,
    /// The numbers of the buffers shared now, zero for none. **One no longer
    /// here is to be let go of**: it holds its memory while it's open.
    pub buffers: [u64; MAX_BUFFERS],
}

impl Snapshot {
    /// Whether the buffer numbered `number` is shared now.
    pub fn shares(&self, number: u64) -> bool {
        number != 0 && self.buffers.contains(&number)
    }

    /// Whether a picture taken from `then` is still whole now. **To ask once
    /// the reader's own work with it is done on the GPU**: asked when that
    /// work is queued, it says nothing of the time until it runs. One of a
    /// swapchain gone since counts as not, as nothing says when its buffers
    /// were last written.
    pub fn whole(&self, then: &Self) -> bool {
        self.generation == then.generation && self.picture.sequence < then.picture.whole_until
    }

    fn encode(&self) -> [u64; P_WORDS] {
        let mut words = [0; P_WORDS];
        let picture = &self.picture;
        let flags = if picture.protected { PROTECTED } else { 0 }
            | if picture.hdr10.is_some() { HDR10 } else { 0 }
            | if self.refused { REFUSED } else { 0 };
        for (at, value) in [
            (P_PUBLISHED, self.published),
            (P_MONITOR, self.monitor),
            (P_GENERATION, self.generation),
            (P_RENDER, self.render_luid),
            (P_REFRESH, pair(self.refresh.0, self.refresh.1)),
            (P_SEQUENCE, picture.sequence),
            (P_BUFFER, picture.buffer),
            (P_WHOLE_UNTIL, picture.whole_until),
            (P_FRAME, pair(flags, picture.frame)),
            (P_TAKEN, picture.taken),
            (P_DUE, picture.due),
            (P_SIZE, pair(picture.width, picture.height)),
            (P_FORMAT, pair(picture.colour_space, picture.format)),
            (P_WHITE, u64::from(picture.sdr_white)),
        ] {
            put(&mut words, at, value);
        }
        for (at, four) in picture
            .hdr10
            .unwrap_or_default()
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            let word = four
                .iter()
                .rev()
                .fold(0, |word, &value| (word << 16) | u64::from(value));
            put(&mut words, P_HDR10 + at, word);
        }
        for (at, &number) in self.buffers.iter().enumerate() {
            put(&mut words, P_BUFFERS + at, number);
        }
        words
    }

    /// What `words` say, or none where it can't be: a picture in a buffer
    /// they don't name. **Read as hostile**: another process wrote them.
    fn decode(words: &[u64; P_WORDS]) -> Option<Self> {
        let mut buffers = [0; MAX_BUFFERS];
        for (at, number) in buffers.iter_mut().enumerate() {
            *number = get(words, P_BUFFERS + at);
        }
        let (flags, frame) = halves(get(words, P_FRAME));
        let (width, height) = halves(get(words, P_SIZE));
        let (colour_space, format) = halves(get(words, P_FORMAT));
        let mut hdr10 = [0u16; 12];
        for (at, value) in hdr10.iter_mut().enumerate() {
            *value = (get(words, P_HDR10 + at / 4) >> (16 * (at % 4))) as u16;
        }
        let snapshot = Self {
            published: get(words, P_PUBLISHED),
            monitor: get(words, P_MONITOR),
            generation: get(words, P_GENERATION),
            refused: flags & REFUSED != 0,
            render_luid: get(words, P_RENDER),
            refresh: halves(get(words, P_REFRESH)),
            picture: Picture {
                sequence: get(words, P_SEQUENCE),
                buffer: get(words, P_BUFFER),
                whole_until: get(words, P_WHOLE_UNTIL),
                frame,
                protected: flags & PROTECTED != 0,
                taken: get(words, P_TAKEN),
                due: get(words, P_DUE),
                width,
                height,
                format,
                colour_space,
                sdr_white: u32::try_from(get(words, P_WHITE)).ok()?,
                hdr10: (flags & HDR10 != 0).then_some(hdr10),
            },
            buffers,
        };
        let buffer = snapshot.picture.buffer;
        (buffer == 0 || snapshot.shares(buffer)).then_some(snapshot)
    }
}

/// The two kinds of shape Windows hands a display driver, four bytes a pixel
/// each, numbered as desktop duplication numbers them. It turns every
/// two-colour pointer into the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    /// BGRA to blend, the colour already multiplied by the alpha.
    Colour = 2,
    /// BGRA whose alpha says, for each pixel, in place of the screen's (0) or
    /// inverting it (0xFF).
    MaskedColour = 4,
}

/// The pointer, as Windows last told the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pointer {
    /// How many times the part was published, which its events go by.
    pub published: u64,
    /// Windows leaves the pointer out of the pictures: without this it's in
    /// them, and nothing below holds.
    pub hardware: bool,
    /// It's on this monitor and shown. A pointer larger than
    /// [`POINTER_SIDE`] says it's not, as Windows draws that one itself.
    pub visible: bool,
    /// Its shape's top left, while Windows says it. **In the picture's sides**:
    /// on a turned display its place, its shape and where it points are turned
    /// as the picture is, where desktop duplication has them upright.
    pub place: Option<(i32, i32)>,
    /// Windows' number for the shape, another each time one is set; zero
    /// before the first.
    pub shape: u32,
    pub kind: Option<ShapeKind>,
    pub width: u32,
    pub height: u32,
    /// Bytes from one row of the shape's pixels to the next.
    pub pitch: u32,
    /// Where in the shape the pointer points, from its top left.
    pub hot: (u32, u32),
    /// The white to draw it at over an HDR picture, in nits; 80 where HDR is
    /// off.
    pub sdr_white: u32,
}

impl Pointer {
    /// The bytes the shape's pixels take.
    pub fn shape_bytes(&self) -> usize {
        usize::try_from(u64::from(self.pitch) * u64::from(self.height)).unwrap_or(usize::MAX)
    }

    fn encode(&self) -> [u64; C_WORDS] {
        let mut words = [0; C_WORDS];
        let (x, y) = self.place.unwrap_or_default();
        let kind = self.kind.map_or(0, |kind| kind as u32);
        for (at, value) in [
            (C_PUBLISHED, self.published),
            (
                C_FLAGS,
                if self.hardware { HARDWARE } else { 0 }
                    | if self.visible { VISIBLE } else { 0 }
                    | if self.place.is_some() { PLACED } else { 0 },
            ),
            (C_PLACE, pair(x.cast_unsigned(), y.cast_unsigned())),
            (C_SHAPE, pair(kind, self.shape)),
            (C_SIZE, pair(self.width, self.height)),
            (C_PITCH, pair(self.sdr_white, self.pitch)),
            (C_HOT, pair(self.hot.0, self.hot.1)),
        ] {
            put(&mut words, at, value);
        }
        words
    }

    /// The pointer `words` say, or none where it can't be: no such kind, or a
    /// shape larger than there's room for. Read as hostile, as the pictures.
    fn decode(words: &[u64; C_WORDS]) -> Option<Self> {
        let flags = get(words, C_FLAGS);
        let (x, y) = halves(get(words, C_PLACE));
        let (kind, shape) = halves(get(words, C_SHAPE));
        let (width, height) = halves(get(words, C_SIZE));
        let (sdr_white, pitch) = halves(get(words, C_PITCH));
        let pointer = Self {
            published: get(words, C_PUBLISHED),
            hardware: flags & HARDWARE != 0,
            visible: flags & VISIBLE != 0,
            place: (flags & PLACED != 0).then_some((x.cast_signed(), y.cast_signed())),
            shape,
            kind: match kind {
                0 => None,
                2 => Some(ShapeKind::Colour),
                4 => Some(ShapeKind::MaskedColour),
                _ => return None,
            },
            width,
            height,
            pitch,
            hot: halves(get(words, C_HOT)),
            sdr_white,
        };
        let fits = width <= POINTER_SIDE
            && height <= POINTER_SIDE
            && pointer.shape_bytes() <= SHAPE_BYTES
            && (pointer.kind.is_none() || u64::from(pitch) >= u64::from(width) * 4);
        fits.then_some(pointer)
    }
}

fn put(words: &mut [u64], at: usize, value: u64) {
    if let Some(word) = words.get_mut(at) {
        *word = value;
    }
}

fn get(words: &[u64], at: usize) -> u64 {
    words.get(at).copied().unwrap_or(0)
}

/// Prepare `section` before any reader has it. False where it's too short.
pub fn prepare(section: &[AtomicU64]) -> bool {
    let (Some(magic), Some(version)) = (section.get(W_MAGIC), section.get(W_VERSION)) else {
        return false;
    };
    if section.len() < WORDS {
        return false;
    }
    version.store(pair(REVISION, VERSION), Ordering::Relaxed);
    // Release: a reader that sees the magic sees the version too.
    magic.store(MAGIC, Ordering::Release);
    true
}

/// Whether `section` is prepared and of this version.
pub fn is_ours(section: &[AtomicU64]) -> bool {
    let (Some(magic), Some(version)) = (section.get(W_MAGIC), section.get(W_VERSION)) else {
        return false;
    };
    // Acquire: pairs with the magic's release in `prepare`.
    section.len() >= WORDS
        && magic.load(Ordering::Acquire) == MAGIC
        && halves(version.load(Ordering::Relaxed)).1 == VERSION
}

/// A part's lock, and its first `len` words.
fn part(section: &[AtomicU64], at: usize, len: usize) -> Option<(&AtomicU64, &[AtomicU64])> {
    section
        .get(at..at.checked_add(1)?.checked_add(len)?)?
        .split_first()
}

/// One consistent reading of the part at `at`: none where `section` isn't
/// ours, or a write overlapped every attempt.
fn read_part<const N: usize>(section: &[AtomicU64], at: usize) -> Option<[u64; N]> {
    if !is_ours(section) {
        return None;
    }
    let (lock, words) = part(section, at, N)?;
    let mut out = [0; N];
    for _ in 0..ATTEMPTS {
        if read_locked(lock, words, |at, value| put(&mut out, at, value)) {
            return Some(out);
        }
        core::hint::spin_loop();
    }
    None
}

/// Say which monitor the slot has: the one thread's that plugs or unplugs it.
pub fn publish_monitor(section: &[AtomicU64], monitor: &Monitor) {
    if let Some((lock, words)) = part(section, W_MONITOR, M_WORDS) {
        write_locked(lock, words, monitor.encode());
    }
}

pub fn read_monitor(section: &[AtomicU64]) -> Option<Monitor> {
    Monitor::decode(&read_part(section, W_MONITOR)?)
}

/// Publish the latest picture: the monitor's swapchain worker's alone.
pub fn publish(section: &[AtomicU64], snapshot: &Snapshot) {
    if let Some((lock, words)) = part(section, W_PICTURE, P_WORDS) {
        write_locked(lock, words, snapshot.encode());
    }
}

/// The latest picture: none where `section` isn't ours, where the writer died
/// mid write, or where what it says can't be.
pub fn read(section: &[AtomicU64]) -> Option<Snapshot> {
    Snapshot::decode(&read_part(section, W_PICTURE)?)
}

/// Publish the pointer, **after the pixels of the shape it names**
/// ([`publish_shape`]): a reader that sees a new number then finds them. The
/// worker's alone, as [`publish`].
pub fn publish_pointer(section: &[AtomicU64], pointer: &Pointer) {
    if let Some((lock, words)) = part(section, W_POINTER, C_WORDS) {
        write_locked(lock, words, pointer.encode());
    }
}

pub fn read_pointer(section: &[AtomicU64]) -> Option<Pointer> {
    Pointer::decode(&read_part(section, W_POINTER)?)
}

/// Publish the pixels of the shape Windows numbered `shape`. False for more
/// than there's room for.
pub fn publish_shape(section: &[AtomicU64], shape: u32, pixels: &[u8]) -> bool {
    if pixels.len() > SHAPE_BYTES {
        return false;
    }
    let len = S_PIXELS + pixels.len().div_ceil(8);
    let Some((lock, words)) = part(section, W_SHAPE, len) else {
        return false;
    };
    let head = [u64::from(shape), pixels.len() as u64];
    let eights = pixels.chunks(8).map(|eight| {
        eight
            .iter()
            .rev()
            .fold(0, |word, &byte| (word << 8) | u64::from(byte))
    });
    write_locked(lock, words, head.into_iter().chain(eights));
    true
}

/// Copy the pixels of the shape numbered `shape` into `into`: how many bytes,
/// or none where the section has another's by now, or they don't fit.
pub fn read_shape(section: &[AtomicU64], shape: u32, into: &mut [u8]) -> Option<usize> {
    if !is_ours(section) {
        return None;
    }
    for _ in 0..ATTEMPTS {
        // The length first, to know how many words to read; the locked read
        // after says whether it held.
        let length = section.get(W_SHAPE + 1 + S_BYTES)?.load(Ordering::Relaxed);
        let length = usize::try_from(length)
            .ok()
            .filter(|&length| length <= SHAPE_BYTES && length <= into.len())?;
        let (lock, words) = part(section, W_SHAPE, S_PIXELS + length.div_ceil(8))?;
        let mut head = [0; S_PIXELS];
        let whole = read_locked(lock, words, |at, value| {
            let Some(from) = at.checked_sub(S_PIXELS).map(|at| at * 8) else {
                put(&mut head, at, value);
                return;
            };
            if let Some(eight) = into.get_mut(from..(from + 8).min(length)) {
                for (byte, value) in eight.iter_mut().zip(value.to_le_bytes()) {
                    *byte = value;
                }
            }
        });
        if whole && get(&head, S_BYTES) == length as u64 {
            return (get(&head, S_NUMBER) == u64::from(shape)).then_some(length);
        }
        core::hint::spin_loop();
    }
    None
}

/// Write `data` into `words` under `lock`: the sequence odd before the first
/// word, even again after the last. The release fence keeps every word's store
/// after the odd one, so a reader that sees any of them sees the sequence
/// moved.
fn write_locked(lock: &AtomicU64, words: &[AtomicU64], data: impl IntoIterator<Item = u64>) {
    let sequence = lock.load(Ordering::Relaxed);
    lock.store(sequence.wrapping_add(1), Ordering::Relaxed);
    fence(Ordering::Release);
    for (word, value) in words.iter().zip(data) {
        word.store(value, Ordering::Relaxed);
    }
    // Release: a reader that sees the even sequence sees every word above.
    lock.store(sequence.wrapping_add(2), Ordering::Release);
}

/// Read `words` under `lock`, each handed to `take` with its place: true when
/// no write overlapped, and only then is what `take` was handed one write's.
fn read_locked(lock: &AtomicU64, words: &[AtomicU64], mut take: impl FnMut(usize, u64)) -> bool {
    let before = lock.load(Ordering::Acquire);
    if before & 1 == 1 {
        return false;
    }
    for (at, word) in words.iter().enumerate() {
        take(at, word.load(Ordering::Relaxed));
    }
    // Acquire: keeps the sequence's second load after the words, so one from a
    // later write is caught by the sequence it moved.
    fence(Ordering::Acquire);
    lock.load(Ordering::Relaxed) == before
}

/// How many pictures a buffer isn't used for until it's let go: shared, it
/// holds its memory, and Windows uses one still in turn again within a few.
const FORGOTTEN: u64 = 64;
/// How many of the last times a buffer came back are looked at.
const RETURNS: usize = 16;

#[derive(Debug, Clone, Copy, Default)]
struct Kept {
    /// Its number, never given to another; zero for none.
    number: u64,
    /// The sequence of the last picture in it.
    used: u64,
}

/// The buffers a swapchain's pictures come in, as the driver keeps them:
/// which it has shared, and **how soon Windows writes one again**, which is
/// measured, as Windows promises nothing.
#[derive(Debug)]
pub struct Buffers {
    kept: [Kept; MAX_BUFFERS],
    /// The number given last.
    last: u64,
    /// How many pictures after its last use each buffer came back, the last
    /// [`RETURNS`] of them.
    returns: [u64; RETURNS],
    returned: usize,
    /// Buffers seen one after another with none coming back.
    run: u64,
}

impl Buffers {
    /// For the swapchain of `generation`: no number of another's is given.
    pub fn new(generation: u64) -> Self {
        Self {
            kept: [Kept::default(); MAX_BUFFERS],
            last: generation << 32,
            returns: [0; RETURNS],
            returned: 0,
            run: 0,
        }
    }

    /// The picture numbered `sequence` is in the buffer numbered `number`:
    /// false where that isn't a buffer kept here, which is then new.
    pub fn use_again(&mut self, number: u64, sequence: u64) -> bool {
        let Some(kept) = self
            .kept
            .iter_mut()
            .find(|kept| kept.number == number && number != 0)
        else {
            return false;
        };
        let after = sequence.saturating_sub(kept.used);
        kept.used = sequence;
        if let Some(slot) = self.returns.get_mut(self.returned % RETURNS) {
            *slot = after;
        }
        self.returned += 1;
        true
    }

    /// Keep a new buffer, that the picture numbered `sequence` is in: its
    /// number, and that of the one that had to go for it, the longest unused,
    /// where there was no room.
    pub fn keep(&mut self, sequence: u64) -> (u64, Option<u64>) {
        // A new one after some came back: Windows has taken others up, as it
        // does for another format, and how many is not known yet.
        self.run = if self.returned > 0 { 1 } else { self.run + 1 };
        self.returned = 0;
        self.last += 1;
        let number = self.last;
        let mut gone = None;
        if let Some(slot) = self
            .kept
            .iter_mut()
            .min_by_key(|kept| (kept.number != 0, kept.used))
        {
            gone = Some(slot.number).filter(|&number| number != 0);
            *slot = Kept {
                number,
                used: sequence,
            };
        }
        (number, gone)
    }

    /// Let go of one not used for long, as of the picture numbered `sequence`:
    /// its number.
    pub fn forget(&mut self, sequence: u64) -> Option<u64> {
        let kept = self
            .kept
            .iter_mut()
            .find(|kept| kept.number != 0 && sequence.saturating_sub(kept.used) > FORGOTTEN)?;
        Some(core::mem::take(kept).number)
    }

    /// [`Picture::whole_until`] of the picture numbered `sequence`. With `n`
    /// buffers in turn Windows writes one again for the picture `n` later,
    /// which it may start on once the driver has taken the one before that.
    /// The fewest between two uses lately, or the buffers seen so far where
    /// none came back: too few at worst, which only errs early.
    pub fn whole_until(&self, sequence: u64) -> u64 {
        let turn = self
            .returns
            .iter()
            .take(self.returned)
            .copied()
            .min()
            .unwrap_or(self.run);
        sequence + turn.saturating_sub(1).max(1)
    }

    /// The numbers of those kept, as the picture's part names them.
    pub fn numbers(&self) -> [u64; MAX_BUFFERS] {
        self.kept.map(|kept| kept.number)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::vec::Vec;

    use super::*;

    fn section() -> Vec<AtomicU64> {
        let section: Vec<AtomicU64> = (0..WORDS).map(|_| AtomicU64::new(0)).collect();
        assert!(prepare(&section));
        section
    }

    fn snapshot() -> Snapshot {
        let mut buffers = [0; MAX_BUFFERS];
        for (at, number) in buffers.iter_mut().take(3).enumerate() {
            *number = (7 << 32) + at as u64 + 1;
        }
        Snapshot {
            published: 41,
            monitor: 3,
            generation: 7,
            refused: false,
            render_luid: (1 << 32) | 0x1_4805,
            refresh: (120, 1),
            picture: Picture {
                sequence: 1234,
                buffer: (7 << 32) + 2,
                whole_until: 1236,
                frame: 18_223,
                protected: false,
                taken: 0x0123_4567_89ab,
                due: 0x0123_4567_ffff,
                width: 2560,
                height: 1440,
                format: 10,
                colour_space: 1,
                sdr_white: 240,
                hdr10: Some([
                    35_400, 14_600, 8_500, 39_850, 6_550, 2_300, 15_635, 16_450, 1_000, 50, 900,
                    400,
                ]),
            },
            buffers,
        }
    }

    fn pointer() -> Pointer {
        Pointer {
            published: 9,
            hardware: true,
            visible: true,
            place: Some((-7, 1431)),
            shape: 0x0001_0203,
            kind: Some(ShapeKind::Colour),
            width: 32,
            height: 48,
            pitch: 128,
            hot: (7, 31),
            sdr_white: 240,
        }
    }

    /// The places of the parts and of every word in them, which programs built
    /// against `core/parsec-idd.h` read by: **a change here breaks them all**,
    /// so it takes a new version.
    #[test]
    fn the_layout_stays() {
        assert_eq!((VERSION, SIZE), (1, 66 * PAGE));
        assert_eq!(
            (W_MONITOR, W_PICTURE, W_POINTER, W_SHAPE),
            (8, 32, 160, 512)
        );
        let section = section();
        assert_eq!(section[0].load(Ordering::Relaxed), 0x736d_7266_6464_6970);
        assert_eq!(section[1].load(Ordering::Relaxed), 1);
        publish(&section, &snapshot());
        let word = |at: usize| section[at].load(Ordering::Relaxed);
        assert_eq!(word(32), 2, "the lock, even again");
        let words: Vec<u64> = (33..50).map(word).collect();
        assert_eq!(
            words,
            [
                41,
                3,
                7,
                0x1_0001_4805,
                (120 << 32) | 1,
                1234,
                (7 << 32) + 2,
                1236,
                (2 << 32) | 18_223,
                0x0123_4567_89ab,
                0x0123_4567_ffff,
                (2560 << 32) | 1440,
                (1 << 32) | 10,
                240,
                35_400 | (14_600 << 16) | (8_500 << 32) | (39_850 << 48),
                6_550 | (2_300 << 16) | (15_635 << 32) | (16_450 << 48),
                1_000 | (50 << 16) | (900 << 32) | (400 << 48)
            ]
        );
        assert_eq!((word(65), word(67)), ((7 << 32) + 1, (7 << 32) + 3));
        publish_pointer(&section, &pointer());
        let words: Vec<u64> = (161..168).map(word).collect();
        assert_eq!(
            words,
            [
                9,
                7,
                (0xffff_fff9 << 32) | 1431,
                (2 << 32) | 0x0001_0203,
                (32 << 32) | 48,
                (240 << 32) | 128,
                (7 << 32) | 31
            ]
        );
        assert!(publish_shape(&section, 5, &[1, 2, 3, 4, 5, 6, 7, 8, 9]));
        assert_eq!(
            (word(513), word(514), word(515), word(516)),
            (5, 9, 0x0807_0605_0403_0201, 9)
        );
        publish_monitor(
            &section,
            &Monitor {
                number: 3,
                os_target_id: 256,
                os_adapter_luid: 0x1_b2c3,
            },
        );
        assert_eq!((word(9), word(10), word(11)), (3, 256, 0x1_b2c3));
    }

    #[test]
    fn what_is_published_is_read_back() {
        let section = section();
        assert_eq!(read(&section), Some(Snapshot::default()), "nothing yet");
        assert_eq!(read_pointer(&section), Some(Pointer::default()));
        assert_eq!(read_monitor(&section), Some(Monitor::default()));
        publish(&section, &snapshot());
        assert_eq!(read(&section), Some(snapshot()));
        assert_eq!(
            read_pointer(&section),
            Some(Pointer::default()),
            "each part apart"
        );
        publish_pointer(&section, &pointer());
        assert_eq!(read_pointer(&section), Some(pointer()));
        let hidden = Pointer {
            place: None,
            visible: false,
            kind: Some(ShapeKind::MaskedColour),
            ..pointer()
        };
        publish_pointer(&section, &hidden);
        assert_eq!(read_pointer(&section), Some(hidden));
        let mut plain = snapshot();
        plain.picture.hdr10 = None;
        plain.picture.protected = true;
        publish(&section, &plain);
        assert_eq!(read(&section), Some(plain));
        let refused = Snapshot {
            published: 42,
            monitor: 3,
            refused: true,
            ..Default::default()
        };
        publish(&section, &refused);
        assert_eq!(read(&section), Some(refused));
        let flags = section[W_PICTURE + 1 + P_FRAME].load(Ordering::Relaxed);
        assert_eq!(flags, 4 << 32, "as the header reads it");
    }

    #[test]
    fn a_section_not_ours_is_refused() {
        let section = section();
        publish(&section, &snapshot());
        // A later revision only adds words: read as before.
        section[W_VERSION].store(pair(REVISION + 1, VERSION), Ordering::Relaxed);
        assert_eq!(read(&section), Some(snapshot()));
        section[W_VERSION].store(pair(0, VERSION + 1), Ordering::Relaxed);
        assert_eq!(read(&section), None);
        section[W_VERSION].store(pair(0, VERSION), Ordering::Relaxed);
        section[W_MAGIC].store(0, Ordering::Relaxed);
        assert_eq!(read(&section), None);
        let short: Vec<AtomicU64> = (0..WORDS - 1).map(|_| AtomicU64::new(0)).collect();
        assert!(!prepare(&short));
        assert!(!is_ours(&short));
    }

    #[test]
    fn a_write_left_half_done_is_not_taken() {
        let section = section();
        publish(&section, &snapshot());
        section[W_PICTURE].store(3, Ordering::Relaxed);
        assert_eq!(read(&section), None);
        section[W_PICTURE].store(4, Ordering::Relaxed);
        assert_eq!(read(&section), Some(snapshot()));
    }

    #[test]
    fn what_cannot_be_is_refused() {
        let section = section();
        let mut lost = snapshot();
        lost.picture.buffer = 99;
        publish(&section, &lost);
        assert_eq!(read(&section), None, "a picture in no buffer named");
        lost.picture.buffer = 0;
        publish(&section, &lost);
        assert_eq!(read(&section), Some(lost), "one that can't be shared");
        let mut wide = pointer();
        wide.width = POINTER_SIDE + 1;
        wide.pitch = wide.width * 4;
        publish_pointer(&section, &wide);
        assert_eq!(read_pointer(&section), None, "larger than there's room for");
        let mut narrow = pointer();
        narrow.pitch = narrow.width * 4 - 1;
        publish_pointer(&section, &narrow);
        assert_eq!(
            read_pointer(&section),
            None,
            "rows shorter than their pixels"
        );
        publish_pointer(&section, &pointer());
        section[W_POINTER + 1 + C_SHAPE].store(pair(3, 1), Ordering::Relaxed);
        assert_eq!(read_pointer(&section), None, "no such kind");
    }

    #[test]
    fn a_shape_is_read_by_its_number_alone() {
        let section = section();
        let pixels: Vec<u8> = (0..33).collect();
        assert!(publish_shape(&section, 7, &pixels));
        let mut into = [0; 64];
        assert_eq!(read_shape(&section, 7, &mut into), Some(33));
        assert_eq!(into[..33], pixels[..], "an odd length's last word too");
        assert_eq!(read_shape(&section, 8, &mut into), None, "another's");
        assert_eq!(read_shape(&section, 7, &mut [0; 32]), None, "no room");
        let largest = std::vec![0xA5; SHAPE_BYTES];
        assert!(publish_shape(&section, 9, &largest));
        let mut back = std::vec![0; SHAPE_BYTES];
        assert_eq!(read_shape(&section, 9, &mut back), Some(SHAPE_BYTES));
        assert_eq!(back, largest);
        let more = std::vec![0; SHAPE_BYTES + 1];
        assert!(!publish_shape(&section, 10, &more));
        assert_eq!(read_shape(&section, 9, &mut back), Some(SHAPE_BYTES));
    }

    /// A writer and two readers at once, every word of a write the same
    /// number: a reading of two writes would show two.
    #[test]
    fn a_reading_is_one_write() {
        let words: Arc<Vec<AtomicU64>> = Arc::new((0..40).map(|_| AtomicU64::new(0)).collect());
        let readers: Vec<_> = (0..2)
            .map(|_| {
                let words = Arc::clone(&words);
                std::thread::spawn(move || {
                    let (lock, rest) = words.split_first().unwrap();
                    let (mut last, mut read) = (0, 0u32);
                    while last < 20_000 {
                        let mut seen = [0; 39];
                        if read_locked(lock, rest, |at, value| seen[at] = value) {
                            assert!(seen.iter().all(|&value| value == seen[0]), "{seen:?}");
                            assert!(seen[0] >= last, "never back");
                            last = seen[0];
                            read += 1;
                        }
                    }
                    read
                })
            })
            .collect();
        let (lock, rest) = words.split_first().unwrap();
        for value in 1..=20_000 {
            write_locked(lock, rest, [value; 39]);
        }
        for reader in readers {
            assert!(reader.join().unwrap() > 0);
        }
    }

    /// Pictures from `from` on in the buffers `turn` names in order, as the
    /// driver keeps them: each is new or known by the number it was given.
    fn play(
        buffers: &mut Buffers,
        numbers: &mut [u64],
        turn: &[usize],
        from: u64,
        count: u64,
    ) -> Vec<u64> {
        (from..from + count)
            .map(|sequence| {
                let at = turn[((sequence - from) % turn.len() as u64) as usize];
                if !buffers.use_again(numbers[at], sequence) {
                    numbers[at] = buffers.keep(sequence).0;
                }
                buffers.whole_until(sequence) - sequence
            })
            .collect()
    }

    #[test]
    fn a_picture_is_whole_until_its_buffer_can_be_written_again() {
        let mut buffers = Buffers::new(1);
        let mut numbers = [0; 8];
        // Three in turn: not known yet, then two pictures each, as measured.
        let whole = play(&mut buffers, &mut numbers, &[0, 1, 2], 1, 9);
        assert_eq!(whole, [1, 1, 2, 2, 2, 2, 2, 2, 2]);
        // Three of another format: from one again, never the six there are.
        let whole = play(&mut buffers, &mut numbers, &[3, 4, 5], 10, 9);
        assert_eq!(whole, [1, 1, 2, 2, 2, 2, 2, 2, 2]);
        // Back to the first: each returns after nine or more, but the turn is
        // still told by the last ones.
        let whole = play(&mut buffers, &mut numbers, &[0, 1, 2], 19, 9);
        assert!(whole.iter().all(|&whole| whole == 2), "{whole:?}");
        // Two in turn leave one picture.
        let mut two = Buffers::new(1);
        assert_eq!(play(&mut two, &mut [0; 2], &[0, 1], 1, 5), [1, 1, 1, 1, 1]);
        // And one, none to spare: until the next.
        let mut one = Buffers::new(1);
        assert_eq!(play(&mut one, &mut [0], &[0], 1, 3), [1, 1, 1]);
    }

    #[test]
    fn whole_is_asked_of_the_latest() {
        let then = snapshot();
        let mut now = then;
        assert!(now.whole(&then));
        now.picture.sequence = 1235;
        assert!(now.whole(&then), "one newer, of three buffers");
        now.picture.sequence = 1236;
        assert!(!now.whole(&then), "its buffer may be written by now");
        now = then;
        now.generation += 1;
        now.picture.sequence = 1;
        assert!(!now.whole(&then), "another swapchain");
    }

    #[test]
    fn buffers_come_and_go() {
        let mut buffers = Buffers::new(2);
        assert!(!buffers.use_again(0, 1), "no tag is no buffer");
        let (first, gone) = buffers.keep(1);
        assert_eq!((first, gone), ((2 << 32) + 1, None));
        assert!(buffers.use_again(first, 2));
        for at in 0..MAX_BUFFERS as u64 - 1 {
            assert_eq!(buffers.keep(3 + at).1, None);
        }
        assert!(buffers.numbers().iter().all(|&number| number != 0));
        // Full: the longest unused goes, and is a new one if it comes back.
        let (last, gone) = buffers.keep(40);
        assert_eq!(gone, Some(first));
        assert!(!buffers.use_again(first, 41));
        // Not used for long: let go, one at a time.
        assert_eq!(buffers.forget(67), None);
        assert_eq!(buffers.forget(68), Some(first + 1));
        assert_eq!(buffers.forget(68), None);
        assert_eq!(buffers.forget(69), Some(first + 2));
        assert!(buffers.numbers().contains(&last));
    }

    #[test]
    fn names_are_the_stem_the_section_and_the_object() {
        let mut stem = [0; STEM];
        for (place, unit) in stem.iter_mut().zip("ParsecIdd-ab12".encode_utf16()) {
            *place = unit;
        }
        let text = |name: &Name| std::string::String::from_utf16(name.as_slice()).unwrap();
        let of = |object| text(&Name::of("Global\\", &stem, 3, object));
        assert_eq!(of(Object::Section), "Global\\ParsecIdd-ab12-3-section");
        assert_eq!(of(Object::Picture(1)), "Global\\ParsecIdd-ab12-3-picture-1");
        assert_eq!(of(Object::Pointer(0)), "Global\\ParsecIdd-ab12-3-pointer-0");
        assert_eq!(of(Object::Fence(7)), "Global\\ParsecIdd-ab12-3-fence-7");
        let longest = of(Object::Buffer(u64::MAX));
        assert_eq!(
            longest,
            "Global\\ParsecIdd-ab12-3-buffer-18446744073709551615"
        );
        assert_eq!(text(&Name::driver("", &stem)), "ParsecIdd-ab12-driver");
        // The longest stem leaves room for all of it, and the zero after.
        let full = [u16::from(b'x'); STEM];
        let name = Name::of("Global\\", &full, u32::MAX, Object::Buffer(u64::MAX));
        assert!(text(&name).ends_with("-4294967295-buffer-18446744073709551615"));
        assert_eq!(name.text[NAME - 1], 0);
    }

    #[test]
    fn the_events_take_turns() {
        assert_eq!((event_at(0), event_at(1), event_at(2)), (0, 1, 0));
        assert_ne!(event_at(u64::MAX), event_at(0));
    }
}

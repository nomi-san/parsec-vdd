//! The control interface: version, plug, unplug, replug, list, reload and
//! frames.
//!
//! **Programs outside this repository speak it too**, through
//! `core/parsec-idd.h`: a request's code, length and meaning stay as they are,
//! and what's new is a request of its own.
//!
//! Every request and reply is a fixed sequence of little-endian words with its
//! own length first, read and written field by field. A request comes from any
//! interactive user, so the driver parses it
//! and never casts the buffer; a request whose length is not the one this
//! version defines is refused rather than read in part.

use crate::MAX_MONITORS;
use crate::edid::Name;
use crate::frames::STEM;
use crate::modes::Mode;

/// The protocol a driver and a controller speak. A controller asks first and
/// refuses a driver whose version is not its own: the two ship together.
/// Version 2 gave the monitors names.
pub const VERSION: u32 = 2;

const FILE_DEVICE_UNKNOWN: u32 = 0x22;
const METHOD_BUFFERED: u32 = 0;
/// Read and write access, so a handle opened for neither cannot ask.
const FILE_READ_WRITE_ACCESS: u32 = 3;

const fn code(function: u32) -> u32 {
    (FILE_DEVICE_UNKNOWN << 16)
        | (FILE_READ_WRITE_ACCESS << 14)
        | ((0x800 + function) << 2)
        | METHOD_BUFFERED
}

/// Answers [`Version`].
pub const IOCTL_VERSION: u32 = code(1);
/// Takes [`Plug`], answers [`Plugged`].
pub const IOCTL_PLUG: u32 = code(2);
/// Takes [`Unplug`].
pub const IOCTL_UNPLUG: u32 = code(3);
/// Answers [`List`].
pub const IOCTL_LIST: u32 = code(4);
/// Takes [`Replug`], answers [`Plugged`].
pub const IOCTL_REPLUG: u32 = code(5);
/// Takes nothing: read the file again.
pub const IOCTL_RELOAD: u32 = code(6);
/// Takes [`AskFrames`], answers [`Channel`]. A driver from before it answers
/// that it knows no such request.
pub const IOCTL_FRAMES: u32 = code(7);
/// Why a request was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The buffer is shorter than its length word says, or than the request.
    Short,
    /// The length word is not this version's.
    Length,
    /// A value outside what a monitor can be.
    Range,
    /// The reply does not fit the caller's buffer.
    Room,
}

fn get_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(word.try_into().ok()?))
}

fn put_u32(out: &mut [u8], at: usize, value: u32) -> Option<()> {
    out.get_mut(at..at.checked_add(4)?)?
        .copy_from_slice(&value.to_le_bytes());
    Some(())
}

fn put_u64(out: &mut [u8], at: usize, value: u64) -> Option<()> {
    out.get_mut(at..at.checked_add(8)?)?
        .copy_from_slice(&value.to_le_bytes());
    Some(())
}

fn get_u64(bytes: &[u8], at: usize) -> Option<u64> {
    let word = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(word.try_into().ok()?))
}

/// The length word a request must carry, checked against the buffer too.
fn sized(bytes: &[u8], len: usize) -> Result<(), Refused> {
    let said = get_u32(bytes, 0).ok_or(Refused::Short)?;
    if usize::try_from(said).ok() != Some(len) {
        return Err(Refused::Length);
    }
    if bytes.len() < len {
        return Err(Refused::Short);
    }
    Ok(())
}

fn length(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

fn get_mode(bytes: &[u8], at: usize) -> Result<Mode, Refused> {
    let mode = Mode {
        width: get_u32(bytes, at).ok_or(Refused::Short)?,
        height: get_u32(bytes, at + 4).ok_or(Refused::Short)?,
        refresh_hz: get_u32(bytes, at + 8).ok_or(Refused::Short)?,
    };
    if !mode.is_valid() {
        return Err(Refused::Range);
    }
    Ok(mode)
}

fn put_mode(out: &mut [u8], at: usize, mode: Mode) -> Option<()> {
    put_u32(out, at, mode.width)?;
    put_u32(out, at + 4, mode.height)?;
    put_u32(out, at + 8, mode.refresh_hz)
}

/// A name's field: its text, then zeros to the end; all zeros for none.
const NAME_LEN: usize = 16;

fn put_name(out: &mut [u8], at: usize, name: Option<&Name>) -> Option<()> {
    let field = out.get_mut(at..at.checked_add(NAME_LEN)?)?;
    field.fill(0);
    if let Some(name) = name {
        field
            .get_mut(..name.as_bytes().len())?
            .copy_from_slice(name.as_bytes());
    }
    Some(())
}

/// A name's field read: none where it's all zeros, and refused where its
/// text is no name or anything but zeros follows it.
fn get_name(bytes: &[u8], at: usize) -> Result<Option<Name>, Refused> {
    let field = bytes
        .get(at..at.checked_add(NAME_LEN).ok_or(Refused::Short)?)
        .ok_or(Refused::Short)?;
    let len = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let (text, rest) = field.split_at(len);
    if rest.iter().any(|&b| b != 0) {
        return Err(Refused::Range);
    }
    if text.is_empty() {
        return Ok(None);
    }
    let text = core::str::from_utf8(text).map_err(|_| Refused::Range)?;
    Name::new(text).map(Some).ok_or(Refused::Range)
}

fn get_slot(bytes: &[u8], at: usize) -> Result<u8, Refused> {
    let slot = get_u32(bytes, at).ok_or(Refused::Short)?;
    usize::try_from(slot)
        .ok()
        .filter(|slot| *slot < MAX_MONITORS)
        .and_then(|slot| u8::try_from(slot).ok())
        .ok_or(Refused::Range)
}

/// The driver's answer to [`IOCTL_VERSION`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub version: u32,
    pub max_monitors: u32,
}

impl Version {
    pub const LEN: usize = 12;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_u32(out, 4, self.version).ok_or(Refused::Room)?;
        put_u32(out, 8, self.max_monitors).ok_or(Refused::Room)?;
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        Ok(Self {
            version: get_u32(bytes, 4).ok_or(Refused::Short)?,
            max_monitors: get_u32(bytes, 8).ok_or(Refused::Short)?,
        })
    }
}

/// How long a monitor lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifetime {
    /// Owned by the handle that plugged it, and unplugged by that handle's
    /// end.
    Bound,
    /// Owned by no handle; it lives until removed or until the driver stops.
    Kept,
}

impl Lifetime {
    const fn word(self) -> u32 {
        match self {
            Self::Bound => 0,
            Self::Kept => 1,
        }
    }

    const fn from_word(word: u32) -> Option<Self> {
        match word {
            0 => Some(Self::Bound),
            1 => Some(Self::Kept),
            _ => None,
        }
    }
}

/// Plug a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plug {
    /// The mode it arrives in, first and preferred in its list.
    pub mode: Mode,
    pub lifetime: Lifetime,
    /// A kept monitor the driver plugs again when it starts. The controller
    /// writes it into the file; the driver only reports it.
    pub restore: bool,
    /// The slot asked for, whose identity the system knows a monitor by; any
    /// free one when none.
    pub slot: Option<u8>,
    /// The name it shows every program, in its EDID; the EDID's own when
    /// none.
    pub name: Option<Name>,
}

impl Plug {
    pub const LEN: usize = 44;
    /// [`Plug::restore`], in the flags word.
    const RESTORE: u32 = 1;
    /// No slot asked for.
    const ANY_SLOT: u32 = u32::MAX;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_mode(out, 4, self.mode).ok_or(Refused::Room)?;
        put_u32(out, 16, self.lifetime.word()).ok_or(Refused::Room)?;
        let flags = if self.restore { Self::RESTORE } else { 0 };
        put_u32(out, 20, flags).ok_or(Refused::Room)?;
        let slot = self.slot.map_or(Self::ANY_SLOT, u32::from);
        put_u32(out, 24, slot).ok_or(Refused::Room)?;
        put_name(out, 28, self.name.as_ref()).ok_or(Refused::Room)?;
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        let mode = get_mode(bytes, 4)?;
        let lifetime =
            Lifetime::from_word(get_u32(bytes, 16).ok_or(Refused::Short)?).ok_or(Refused::Range)?;
        let flags = get_u32(bytes, 20).ok_or(Refused::Short)?;
        if flags & !Self::RESTORE != 0 {
            return Err(Refused::Range);
        }
        let restore = flags & Self::RESTORE != 0;
        // A monitor bound to a handle has nothing to come back to.
        if restore && lifetime == Lifetime::Bound {
            return Err(Refused::Range);
        }
        let slot = match get_u32(bytes, 24).ok_or(Refused::Short)? {
            Self::ANY_SLOT => None,
            _ => Some(get_slot(bytes, 24)?),
        };
        Ok(Self {
            mode,
            lifetime,
            restore,
            slot,
            name: get_name(bytes, 28)?,
        })
    }
}

/// The driver's answer to [`Plug`] and [`Replug`]: the slot, and where the
/// system put the monitor -- its adapter and its target -- so the controller
/// can find the display the system made of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plugged {
    pub slot: u32,
    pub os_target_id: u32,
    pub os_adapter_luid: u64,
}

impl Plugged {
    pub const LEN: usize = 20;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_u32(out, 4, self.slot).ok_or(Refused::Room)?;
        put_u32(out, 8, self.os_target_id).ok_or(Refused::Room)?;
        put_u64(out, 12, self.os_adapter_luid).ok_or(Refused::Room)?;
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        Ok(Self {
            slot: get_u32(bytes, 4).ok_or(Refused::Short)?,
            os_target_id: get_u32(bytes, 8).ok_or(Refused::Short)?,
            os_adapter_luid: get_u64(bytes, 12).ok_or(Refused::Short)?,
        })
    }
}

/// Unplug a monitor: one this handle plugged, or a kept one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unplug {
    pub slot: u8,
}

impl Unplug {
    pub const LEN: usize = 8;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_u32(out, 4, u32::from(self.slot)).ok_or(Refused::Room)?;
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        Ok(Self {
            slot: get_slot(bytes, 4)?,
        })
    }
}

/// Plug a monitor again at the same slot: with a mode its list lacks, first
/// and preferred, the mode added for this monitor's life; or with another
/// name, which the system takes for another monitor. The same name keeps its
/// identity. One this handle plugged, or a kept one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Replug {
    pub slot: u8,
    pub mode: Mode,
    /// The name it arrives with; the EDID's own when none.
    pub name: Option<Name>,
}

impl Replug {
    pub const LEN: usize = 36;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_u32(out, 4, u32::from(self.slot)).ok_or(Refused::Room)?;
        put_mode(out, 8, self.mode).ok_or(Refused::Room)?;
        put_name(out, 20, self.name.as_ref()).ok_or(Refused::Room)?;
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        Ok(Self {
            slot: get_slot(bytes, 4)?,
            mode: get_mode(bytes, 8)?,
            name: get_name(bytes, 20)?,
        })
    }
}

/// One slot as [`IOCTL_LIST`] reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Entry {
    pub slot: u32,
    /// [`Entry::IN_USE`], [`Entry::OWNED`], [`Entry::SWAPCHAIN`],
    /// [`Entry::KEPT`], [`Entry::RESTORE`], [`Entry::EXPOSED`].
    pub flags: u32,
    /// The mode the system committed, or the plug's before it has.
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
    pub os_target_id: u32,
    /// The adapter the system made the monitor's target on, with
    /// [`Entry::os_target_id`] where a controller finds its display.
    pub os_adapter_luid: u64,
    /// The GPU the system renders the monitor's desktop on, from its last
    /// swapchain; zero before one.
    pub render_luid: u64,
    /// Pictures the system handed over, from every swapchain the monitor had.
    pub frames: u64,
    /// The name it was given, which its EDID shows; none for the EDID's own.
    pub name: Option<Name>,
}

impl Entry {
    pub const IN_USE: u32 = 1;
    /// Plugged through the handle asking.
    pub const OWNED: u32 = 2;
    /// A swapchain is assigned now.
    pub const SWAPCHAIN: u32 = 4;
    /// Owned by no handle.
    pub const KEPT: u32 = 8;
    /// Plugged again when the driver starts.
    pub const RESTORE: u32 = 16;
    /// Any program could open the buffers Windows draws the monitor in, and
    /// one that did sees all that's drawn there till Windows makes others, as
    /// it does for another mode.
    pub const EXPOSED: u32 = 32;
    pub const LEN: usize = 64;

    fn encode(&self, out: &mut [u8]) -> Option<()> {
        put_u32(out, 0, self.slot)?;
        put_u32(out, 4, self.flags)?;
        put_u32(out, 8, self.width)?;
        put_u32(out, 12, self.height)?;
        put_u32(out, 16, self.refresh_hz)?;
        put_u32(out, 20, self.os_target_id)?;
        put_u64(out, 24, self.os_adapter_luid)?;
        put_u64(out, 32, self.render_luid)?;
        put_u64(out, 40, self.frames)?;
        put_name(out, 48, self.name.as_ref())
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        Some(Self {
            slot: get_u32(bytes, 0)?,
            flags: get_u32(bytes, 4)?,
            width: get_u32(bytes, 8)?,
            height: get_u32(bytes, 12)?,
            refresh_hz: get_u32(bytes, 16)?,
            os_target_id: get_u32(bytes, 20)?,
            os_adapter_luid: get_u64(bytes, 24)?,
            render_luid: get_u64(bytes, 32)?,
            frames: get_u64(bytes, 40)?,
            name: get_name(bytes, 48).ok()?,
        })
    }
}

/// The driver's answer to [`IOCTL_LIST`]: every slot, in use or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct List {
    pub entries: [Entry; MAX_MONITORS],
}

impl List {
    pub const LEN: usize = 8 + MAX_MONITORS * Entry::LEN;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        if out.len() < Self::LEN {
            return Err(Refused::Room);
        }
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_u32(out, 4, length(MAX_MONITORS)).ok_or(Refused::Room)?;
        for (entry, at) in self.entries.iter().zip((8..).step_by(Entry::LEN)) {
            let room = out.get_mut(at..).ok_or(Refused::Room)?;
            entry.encode(room).ok_or(Refused::Room)?;
        }
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        let count = get_u32(bytes, 4).ok_or(Refused::Short)?;
        if usize::try_from(count).ok() != Some(MAX_MONITORS) {
            return Err(Refused::Length);
        }
        let mut list = Self::default();
        for (entry, at) in list.entries.iter_mut().zip((8..).step_by(Entry::LEN)) {
            let bytes = bytes.get(at..).ok_or(Refused::Short)?;
            *entry = Entry::decode(bytes).ok_or(Refused::Short)?;
        }
        Ok(list)
    }
}

/// Ask for a monitor's pictures: the one Windows has at this target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AskFrames {
    pub os_target_id: u32,
    pub os_adapter_luid: u64,
}

impl AskFrames {
    pub const LEN: usize = 16;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_u32(out, 4, self.os_target_id).ok_or(Refused::Room)?;
        put_u64(out, 8, self.os_adapter_luid).ok_or(Refused::Room)?;
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        Ok(Self {
            os_target_id: get_u32(bytes, 4).ok_or(Refused::Short)?,
            os_adapter_luid: get_u64(bytes, 8).ok_or(Refused::Short)?,
        })
    }
}

/// The driver's answer to [`AskFrames`]: where the monitor's pictures are
/// published ([`crate::frames`]). **It gives names, and opening what they name
/// is what Windows allows or not**, so anyone may ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    /// The section's layout, [`crate::frames::VERSION`].
    pub version: u32,
    /// The section's size in bytes.
    pub size: u32,
    /// The section's number, which the names of all that goes with it have.
    pub section: u32,
    /// The monitor asked for, as [`crate::frames::Monitor::number`].
    pub monitor: u64,
    /// The stem of the names, in UTF-16, ended by a zero
    /// ([`crate::frames::Name`]).
    pub stem: [u16; STEM],
}

impl Channel {
    pub const LEN: usize = 24 + 2 * STEM;

    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Refused> {
        put_u32(out, 0, length(Self::LEN)).ok_or(Refused::Room)?;
        put_u32(out, 4, self.version).ok_or(Refused::Room)?;
        put_u32(out, 8, self.size).ok_or(Refused::Room)?;
        put_u32(out, 12, self.section).ok_or(Refused::Room)?;
        put_u64(out, 16, self.monitor).ok_or(Refused::Room)?;
        let stem = out.get_mut(24..Self::LEN).ok_or(Refused::Room)?;
        for (bytes, unit) in stem.as_chunks_mut::<2>().0.iter_mut().zip(self.stem) {
            *bytes = unit.to_le_bytes();
        }
        Ok(Self::LEN)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refused> {
        sized(bytes, Self::LEN)?;
        let word = |at: usize| get_u32(bytes, at).ok_or(Refused::Short);
        let mut stem = [0; STEM];
        let text = bytes.get(24..Self::LEN).ok_or(Refused::Short)?;
        for (unit, bytes) in stem.iter_mut().zip(text.as_chunks::<2>().0) {
            *unit = u16::from_le_bytes(*bytes);
        }
        if stem.last() != Some(&0) {
            return Err(Refused::Range);
        }
        Ok(Self {
            version: word(4)?,
            size: word(8)?,
            section: word(12)?,
            monitor: get_u64(bytes, 16).ok_or(Refused::Short)?,
            stem,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_their_answer_round_trip() {
        assert_eq!(IOCTL_FRAMES, 0x0022_E01C);
        let ask = AskFrames {
            os_target_id: 257,
            os_adapter_luid: 0x1_0002_b3c4,
        };
        let mut bytes = [0xA5; 160];
        assert_eq!(ask.encode(&mut bytes), Ok(AskFrames::LEN));
        assert_eq!(AskFrames::decode(&bytes), Ok(ask));
        assert_eq!(AskFrames::decode(&bytes[..15]), Err(Refused::Short));
        assert_eq!(ask.encode(&mut [0; 15]), Err(Refused::Room));
        let mut channel = Channel {
            version: crate::frames::VERSION,
            size: crate::frames::SIZE as u32,
            section: 3,
            monitor: 5,
            stem: [0; STEM],
        };
        channel.stem[..2].copy_from_slice(&[u16::from(b'P'), 0x1ea3]);
        assert_eq!(channel.encode(&mut bytes), Ok(Channel::LEN));
        assert_eq!(Channel::decode(&bytes), Ok(channel));
        // Byte by byte, as a C program reads it.
        assert_eq!(
            bytes[..16],
            [152, 0, 0, 0, 1, 0, 0, 0, 0, 32, 4, 0, 3, 0, 0, 0]
        );
        assert_eq!(bytes[24..30], [b'P', 0, 0xa3, 0x1e, 0, 0]);
        assert_eq!(channel.encode(&mut [0; 151]), Err(Refused::Room));
        channel.stem = [1; STEM];
        channel.encode(&mut bytes).unwrap();
        assert_eq!(Channel::decode(&bytes), Err(Refused::Range), "no end");
        bytes[0] = 64;
        assert_eq!(Channel::decode(&bytes), Err(Refused::Length));
    }

    #[test]
    fn the_codes_are_the_systems_buffered_read_write_form() {
        // CTL_CODE(FILE_DEVICE_UNKNOWN, 0x801.., METHOD_BUFFERED,
        // FILE_READ_ACCESS | FILE_WRITE_ACCESS), as the system's macro makes it.
        assert_eq!(IOCTL_VERSION, 0x0022_E004);
        assert_eq!(IOCTL_PLUG, 0x0022_E008);
        assert_eq!(IOCTL_UNPLUG, 0x0022_E00C);
        assert_eq!(IOCTL_LIST, 0x0022_E010);
        assert_eq!(IOCTL_REPLUG, 0x0022_E014);
        assert_eq!(IOCTL_RELOAD, 0x0022_E018);
    }

    fn plug(lifetime: Lifetime, restore: bool, slot: Option<u8>) -> Plug {
        Plug {
            mode: Mode::new(2560, 1440, 120),
            lifetime,
            restore,
            slot,
            name: None,
        }
    }

    fn name(text: &str) -> Option<Name> {
        Some(Name::new(text).expect("a name"))
    }

    #[test]
    fn a_plug_round_trips_and_its_mode_is_checked() {
        let mut buf = [0u8; Plug::LEN];
        for asked in [
            plug(Lifetime::Bound, false, None),
            plug(Lifetime::Kept, false, Some(0)),
            plug(Lifetime::Kept, true, Some(15)),
            Plug {
                name: name("Living room"),
                ..plug(Lifetime::Kept, true, Some(3))
            },
            Plug {
                name: name("Thirteen char"),
                ..plug(Lifetime::Bound, false, None)
            },
        ] {
            assert_eq!(asked.encode(&mut buf), Ok(Plug::LEN));
            assert_eq!(Plug::decode(&buf), Ok(asked));
        }

        let tiny = Plug {
            mode: Mode::new(16, 16, 60),
            ..plug(Lifetime::Bound, false, None)
        };
        tiny.encode(&mut buf).expect("room");
        assert_eq!(Plug::decode(&buf), Err(Refused::Range));
    }

    #[test]
    fn a_plug_refuses_what_no_monitor_can_be() {
        let mut buf = [0u8; Plug::LEN];
        let at = |buf: &mut [u8; Plug::LEN], offset: usize, word: u32| {
            buf[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        };
        plug(Lifetime::Kept, true, Some(3))
            .encode(&mut buf)
            .expect("room");
        let good = buf;

        at(&mut buf, 16, 2);
        assert_eq!(Plug::decode(&buf), Err(Refused::Range), "a third lifetime");
        buf = good;
        at(&mut buf, 20, 3);
        assert_eq!(
            Plug::decode(&buf),
            Err(Refused::Range),
            "a flag not defined"
        );
        buf = good;
        at(&mut buf, 24, 16);
        assert_eq!(
            Plug::decode(&buf),
            Err(Refused::Range),
            "a slot past the last"
        );
        buf = good;
        at(&mut buf, 16, 0);
        assert_eq!(
            Plug::decode(&buf),
            Err(Refused::Range),
            "a bound monitor restored"
        );
        buf = good;
        at(&mut buf, 24, u32::MAX);
        assert_eq!(
            Plug::decode(&buf).map(|p| p.slot),
            Ok(None),
            "any free slot"
        );
    }

    #[test]
    fn a_name_field_holds_a_name_and_zeros_alone() {
        let mut buf = [0u8; Plug::LEN];
        Plug {
            name: name("Desk"),
            ..plug(Lifetime::Kept, true, Some(3))
        }
        .encode(&mut buf)
        .expect("room");
        assert_eq!(&buf[28..32], b"Desk");
        assert!(buf[32..44].iter().all(|&b| b == 0), "zeros after it");
        let good = buf;
        for (offset, byte, why) in [
            (35, b'x', "a byte after the zeros"),
            (28, b' ', "a space first"),
            (29, 0x01, "a control character"),
            (30, 0xc3, "no ASCII"),
        ] {
            buf = good;
            buf[offset] = byte;
            assert_eq!(Plug::decode(&buf), Err(Refused::Range), "{why}");
        }
        buf = good;
        buf[28..44].fill(b'a');
        assert_eq!(Plug::decode(&buf), Err(Refused::Range), "sixteen letters");
        buf[28..42].fill(b'a');
        buf[42..44].fill(0);
        assert_eq!(Plug::decode(&buf), Err(Refused::Range), "fourteen letters");
        buf[41] = 0;
        assert_eq!(
            Plug::decode(&buf).map(|p| p.name),
            Ok(name("aaaaaaaaaaaaa")),
            "thirteen"
        );
        buf[28..44].fill(0);
        assert_eq!(Plug::decode(&buf).map(|p| p.name), Ok(None), "no name");
    }

    #[test]
    fn a_request_of_another_length_is_refused_not_read_in_part() {
        let mut buf = [0u8; Plug::LEN + 4];
        plug(Lifetime::Bound, false, None)
            .encode(&mut buf)
            .expect("room");
        assert!(Plug::decode(&buf).is_ok(), "trailing room is the caller's");
        buf[0] = 16;
        assert_eq!(Plug::decode(&buf), Err(Refused::Length), "a shorter plug");
        assert_eq!(Plug::decode(&buf[..10]), Err(Refused::Length));
        let short = [44u8, 0, 0, 0, 0, 0];
        assert_eq!(Plug::decode(&short), Err(Refused::Short));
        let mut older = [0u8; 28];
        older[0] = 28;
        assert_eq!(
            Plug::decode(&older),
            Err(Refused::Length),
            "version 1's plug"
        );
        assert_eq!(Plug::decode(&[]), Err(Refused::Short));
    }

    #[test]
    fn an_unplug_or_replug_past_the_last_slot_is_refused() {
        let mut buf = [0u8; Unplug::LEN];
        Unplug { slot: 15 }.encode(&mut buf).expect("room");
        assert_eq!(Unplug::decode(&buf), Ok(Unplug { slot: 15 }));
        Unplug { slot: 16 }.encode(&mut buf).expect("room");
        assert_eq!(Unplug::decode(&buf), Err(Refused::Range));

        let mut buf = [0u8; Replug::LEN];
        let replug = Replug {
            slot: 15,
            mode: Mode::new(3000, 2000, 120),
            name: None,
        };
        assert_eq!(replug.encode(&mut buf), Ok(Replug::LEN));
        assert_eq!(Replug::decode(&buf), Ok(replug));
        let renamed = Replug {
            name: name("Booth"),
            ..replug
        };
        renamed.encode(&mut buf).expect("room");
        assert_eq!(Replug::decode(&buf), Ok(renamed));
        buf[20] = b' ';
        assert_eq!(
            Replug::decode(&buf),
            Err(Refused::Range),
            "no name a monitor shows"
        );
        Replug { slot: 16, ..replug }
            .encode(&mut buf)
            .expect("room");
        assert_eq!(Replug::decode(&buf), Err(Refused::Range));
        Replug {
            mode: Mode::new(1920, 1080, 500),
            ..replug
        }
        .encode(&mut buf)
        .expect("room");
        assert_eq!(
            Replug::decode(&buf),
            Err(Refused::Range),
            "a mode no monitor is"
        );
    }

    #[test]
    fn replies_round_trip_and_refuse_a_short_buffer() {
        let version = Version {
            version: VERSION,
            max_monitors: 16,
        };
        let mut buf = [0u8; 64];
        assert_eq!(version.encode(&mut buf), Ok(Version::LEN));
        assert_eq!(Version::decode(&buf), Ok(version));
        assert_eq!(version.encode(&mut buf[..8]), Err(Refused::Room));

        let plugged = Plugged {
            slot: 3,
            os_target_id: 0x1234,
            os_adapter_luid: 0x0000_0001_0002_0003,
        };
        assert_eq!(plugged.encode(&mut buf), Ok(Plugged::LEN));
        assert_eq!(Plugged::decode(&buf), Ok(plugged));

        let mut list = List::default();
        list.entries[2] = Entry {
            slot: 2,
            flags: Entry::IN_USE | Entry::KEPT | Entry::RESTORE,
            width: 1920,
            height: 1080,
            refresh_hz: 60,
            os_target_id: 7,
            os_adapter_luid: 0x0000_0001_1a2b_3c4d,
            render_luid: 0xdead_beef,
            frames: 1 << 40,
            name: name("Stream"),
        };
        list.entries[9] = Entry {
            slot: 9,
            flags: Entry::IN_USE | Entry::OWNED,
            ..Entry::default()
        };
        let mut big = [0u8; List::LEN];
        assert_eq!(list.encode(&mut big), Ok(List::LEN));
        assert_eq!(List::decode(&big), Ok(list));
        let mut fewer = big;
        fewer[4] = 15;
        assert_eq!(
            List::decode(&fewer),
            Err(Refused::Length),
            "a list of another count"
        );
        assert_eq!(list.encode(&mut big[..List::LEN - 1]), Err(Refused::Room));
    }
}

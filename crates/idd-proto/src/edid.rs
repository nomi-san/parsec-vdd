//! A monitor's EDID: one block per slot.
//!
//! **Nothing in it changes but the serial, which carries the slot.** The system
//! knows a monitor by its EDID, so one that changed across a replug -- a new
//! preferred timing for a new mode, say -- would be a new monitor and lose its
//! arrangement; the modes travel in the lists the driver answers with instead.
//! The serial is also how the driver finds a monitor's slot when the system
//! asks for the modes of a description and names no monitor.
//!
//! The block is the driver's own, or a real monitor's a person dumped and
//! named in the settings file; either way its serial is patched per slot. A
//! different block is a different monitor to the system, with nothing of the
//! old one's arrangement.

use core::ops::Range;

use crate::MAX_MONITORS;

/// The driver's own maker, product and name, the name a person sees in the
/// display settings: its field holds thirteen characters.
pub const MAKER: [u8; 3] = *b"PDD";
pub const PRODUCT: u16 = 1;
pub const NAME: &str = "ParsecDisplay";

/// One block.
pub const LEN: usize = 128;
/// The most an EDID here carries: the base block and one extension.
pub const MAX_LEN: usize = 2 * LEN;

const HEADER: [u8; 8] = [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00];
/// The maker's three letters, packed into two bytes.
const MAKER_AT: Range<usize> = 8..10;
/// The product's number, low byte first.
const PRODUCT_AT: Range<usize> = 10..12;
/// The extension count, in the base block.
const EXTENSIONS: usize = 126;
/// The name a person sees: the text of the base block's second descriptor.
const NAME_AT: Range<usize> = 77..90;
/// The longest name: its descriptor's thirteen characters.
const MAX_NAME: usize = NAME_AT.end - NAME_AT.start;

/// The generated block, before its maker, product and name.
const TEMPLATE: [u8; LEN] = [
    // Header.
    0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, //
    // Maker and product, serial (patched per slot).
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
    // Week 1 of 2026; version 1.4.
    0x01, 36, 0x01, 0x04, //
    // Digital input, eight bits a component, over DisplayPort; size unknown,
    // so no physical size scales the desktop; gamma 2.2; sRGB, the preferred
    // timing native.
    0xa5, 0x00, 0x00, 0x78, 0x06, //
    // The sRGB primaries and white point.
    0xee, 0x91, 0xa3, 0x54, 0x4c, 0x99, 0x26, 0x0f, 0x50, 0x54, //
    // No established timings; the eight standard timings unused.
    0x00, 0x00, 0x00, //
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, //
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, //
    // Detailed timing: 1920x1080 at 60, 148.5 MHz, positive syncs.
    0x02, 0x3a, 0x80, 0x18, 0x71, 0x38, 0x2d, 0x40, 0x58, 0x2c, 0x45, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x1e, //
    // The name a person sees.
    0x00, 0x00, 0x00, 0xfc, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, //
    // Two descriptors left unused.
    0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, //
    0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, //
    // No extension; the checksum.
    0x00, 0x00,
];

/// The sum of a block's bytes, which a valid block's checksum makes zero.
pub fn sum(block: &[u8]) -> u8 {
    block.iter().fold(0u8, |sum, b| sum.wrapping_add(*b))
}

/// Whether these bytes are an EDID of one block or two: the header first,
/// each block's checksum right, and the extension count saying how many
/// follow.
pub fn valid(bytes: &[u8]) -> bool {
    (bytes.len() == LEN || bytes.len() == MAX_LEN)
        && bytes.get(..HEADER.len()) == Some(&HEADER[..])
        && bytes.chunks(LEN).all(|block| sum(block) == 0)
        && bytes
            .get(EXTENSIONS)
            .is_some_and(|count| usize::from(*count) == bytes.len() / LEN - 1)
}

/// Whether a maker is three capital letters, as a block packs them.
fn maker_valid(letters: &[u8]) -> bool {
    letters.len() == 3 && letters.iter().all(u8::is_ascii_uppercase)
}

/// Whether a name fits its descriptor: one to thirteen printable characters.
fn name_valid(name: &[u8]) -> bool {
    (1..=MAX_NAME).contains(&name.len()) && name.iter().all(|c| (0x20..=0x7e).contains(c))
}

/// The three letters a block's maker packs, five bits each, or `None` where
/// one is not a letter.
pub fn maker(block: &[u8]) -> Option<[u8; 3]> {
    let packed = u16::from_be_bytes(block.get(MAKER_AT)?.try_into().ok()?);
    let letter = |shift: u16| {
        let value = u8::try_from((packed >> shift) & 31).ok()?;
        (1..=26).contains(&value).then_some(b'@' + value)
    };
    Some([letter(10)?, letter(5)?, letter(0)?])
}

/// The block generated for a maker, a product and a name, its checksum
/// right; `None` for a maker that isn't three capital letters or a name that
/// doesn't fit. A name shorter than its field ends with a line feed, the rest
/// spaces.
pub fn generate(maker: &[u8], product: u16, name: &[u8]) -> Option<[u8; LEN]> {
    if !maker_valid(maker) || !name_valid(name) {
        return None;
    }
    let mut packed = 0u16;
    for letter in maker {
        packed = (packed << 5) | u16::from(letter - b'@');
    }
    let mut block = TEMPLATE;
    block
        .get_mut(MAKER_AT)?
        .copy_from_slice(&packed.to_be_bytes());
    block
        .get_mut(PRODUCT_AT)?
        .copy_from_slice(&product.to_le_bytes());
    let field = block.get_mut(NAME_AT)?;
    field.fill(b' ');
    field.get_mut(..name.len())?.copy_from_slice(name);
    if let Some(end) = field.get_mut(name.len()) {
        *end = b'\n';
    }
    let checksum = 0u8.wrapping_sub(sum(block.get(..LEN - 1)?));
    *block.get_mut(LEN - 1)? = checksum;
    Some(block)
}

/// The serial's upper half, the maker's first two letters; the slot is the
/// lower.
const SERIAL_BASE: u32 = u32::from_be_bytes([MAKER[0], MAKER[1], 0, 0]);
/// Where the serial sits, and how far a description must match the block
/// before it: the header, the manufacturer and the product.
const SERIAL: core::ops::Range<usize> = 12..16;

/// An EDID of one block or two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edid {
    bytes: [u8; MAX_LEN],
    len: usize,
}

impl Default for Edid {
    fn default() -> Self {
        Self::own()
    }
}

impl Edid {
    /// The driver's own.
    pub fn own() -> Self {
        // The maker and the name are in form, so there is always a block.
        let block = generate(&MAKER, PRODUCT, NAME.as_bytes()).unwrap_or(TEMPLATE);
        let mut bytes = [0u8; MAX_LEN];
        for (to, from) in bytes.iter_mut().zip(block) {
            *to = from;
        }
        Self { bytes, len: LEN }
    }

    /// A dumped EDID: one block or two, the header first, each block's
    /// checksum right, and the extension count saying how many follow.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if !valid(bytes) {
            return None;
        }
        let mut edid = Self {
            bytes: [0u8; MAX_LEN],
            len: bytes.len(),
        };
        edid.bytes.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(edid)
    }

    pub fn as_slice(&self) -> &[u8] {
        self.bytes.get(..self.len).unwrap_or(&[])
    }

    /// This EDID for a slot: its serial carries the slot, and the base block's
    /// checksum follows. A slot past the last is clamped to it rather than
    /// refused, since the driver never asks for one.
    pub fn for_slot(&self, slot: u8) -> Self {
        let slot = slot.min(u8::try_from(MAX_MONITORS - 1).unwrap_or(u8::MAX));
        let mut edid = *self;
        let serial = SERIAL_BASE | u32::from(slot);
        if let Some(field) = edid.bytes.get_mut(SERIAL) {
            field.copy_from_slice(&serial.to_le_bytes());
        }
        let total = sum(edid.bytes.get(..LEN - 1).unwrap_or(&[]));
        if let Some(checksum) = edid.bytes.get_mut(LEN - 1) {
            *checksum = 0u8.wrapping_sub(total);
        }
        edid
    }

    /// The slot a description of this EDID's names, or `None` for any other.
    pub fn slot_of(&self, description: &[u8]) -> Option<u8> {
        if description.len() < LEN {
            return None;
        }
        if description.get(..SERIAL.start)? != self.bytes.get(..SERIAL.start)? {
            return None;
        }
        let serial = u32::from_le_bytes(description.get(SERIAL)?.try_into().ok()?);
        if serial & 0xffff_0000 != SERIAL_BASE {
            return None;
        }
        let slot = usize::try_from(serial & 0xffff).ok()?;
        if slot >= MAX_MONITORS {
            return None;
        }
        u8::try_from(slot).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name descriptor's text in a block.
    fn name_of(block: &[u8]) -> &[u8] {
        let descriptor = &block[NAME_AT.start - 5..NAME_AT.end];
        assert_eq!(&descriptor[..5], &[0, 0, 0, 0xfc, 0], "the name's tag");
        &descriptor[5..]
    }

    #[test]
    fn a_generated_block_carries_its_maker_product_and_name() {
        let block = generate(b"ACM", 0x1a2b, b"Acme Display").expect("generated");
        assert!(valid(&block));
        assert_eq!(maker(&block), Some(*b"ACM"));
        assert_eq!(&block[PRODUCT_AT], &[0x2b, 0x1a], "low byte first");
        assert_eq!(name_of(&block), b"Acme Display\n");
        // Everything else is the template's.
        for (i, (got, template)) in block.iter().zip(TEMPLATE.iter()).enumerate() {
            if !(8..12).contains(&i) && !NAME_AT.contains(&i) && i != LEN - 1 {
                assert_eq!(got, template, "byte {i}");
            }
        }
        for letters in [*b"AAA", *b"ZZZ", MAKER] {
            let block = generate(&letters, 1, b"x").expect("generated");
            assert_eq!(maker(&block), Some(letters));
        }
    }

    #[test]
    fn the_drivers_own_name_fills_its_field() {
        assert_eq!(name_of(Edid::own().as_slice()), NAME.as_bytes());
        // A shorter one ends with a line feed and spaces.
        let one = generate(&MAKER, 1, b"A").expect("generated");
        assert_eq!(name_of(&one), b"A\n           ");
    }

    #[test]
    fn a_maker_or_name_out_of_form_is_refused() {
        for maker in [&b"AC"[..], b"ACME", b"acm", b"A1M", b"AC@", b"AC["] {
            assert!(generate(maker, 1, b"x").is_none(), "{maker:?}");
        }
        for name in [&b""[..], b"Fourteen chars", b"tab\there", b"caf\xc3\xa9"] {
            assert!(generate(b"ACM", 1, name).is_none(), "{name:?}");
        }
        assert!(generate(b"ACM", 1, b"Thirteen char").is_some(), "thirteen");
        let mut block = Edid::own().for_slot(0).as_slice().to_vec();
        block[8] = 0x6f;
        assert_eq!(maker(&block), None, "a letter past Z");
    }

    #[test]
    fn every_slots_block_is_valid_and_names_its_slot() {
        let own = Edid::own();
        for slot in 0..u8::try_from(MAX_MONITORS).expect("fits") {
            let block = own.for_slot(slot);
            assert_eq!(&block.as_slice()[..8], &HEADER);
            assert!(valid(block.as_slice()), "slot {slot}: the checksum");
            assert_eq!(own.slot_of(block.as_slice()), Some(slot));
        }
        assert_eq!(
            own.slot_of(own.for_slot(200).as_slice()),
            Some(15),
            "past the last, clamped"
        );
    }

    #[test]
    fn slots_differ_in_the_serial_and_checksum_alone() {
        let a = Edid::own().for_slot(0);
        let b = Edid::own().for_slot(9);
        for (i, (x, y)) in a.as_slice().iter().zip(b.as_slice()).enumerate() {
            if !SERIAL.contains(&i) && i != LEN - 1 {
                assert_eq!(x, y, "byte {i} differs between slots");
            }
        }
        assert_ne!(a.as_slice()[SERIAL], b.as_slice()[SERIAL]);
    }

    /// **The serial's upper half is the maker's first two letters.**
    #[test]
    fn the_serial_carries_the_makers_first_two_letters_and_the_slot() {
        let block = Edid::own().for_slot(7);
        let maker = maker(block.as_slice()).expect("three letters");
        assert_eq!(
            &block.as_slice()[SERIAL],
            &[7, 0, maker[1], maker[0]],
            "low byte first"
        );
    }

    #[test]
    fn a_foreign_or_short_description_names_no_slot() {
        let own = Edid::own();
        let mut block = *own
            .for_slot(3)
            .as_slice()
            .first_chunk::<LEN>()
            .expect("a block");
        assert_eq!(own.slot_of(&block[..LEN - 1]), None);
        block[9] ^= 1;
        assert_eq!(own.slot_of(&block), None);
        let mut far = *own
            .for_slot(3)
            .as_slice()
            .first_chunk::<LEN>()
            .expect("a block");
        far[12] = 0x40;
        assert_eq!(own.slot_of(&far), None, "a slot past the last");
        let mut other = *own
            .for_slot(3)
            .as_slice()
            .first_chunk::<LEN>()
            .expect("a block");
        other[15] ^= 0x80;
        assert_eq!(own.slot_of(&other), None, "another serial range");
    }

    /// A real monitor's two blocks, as a person would dump them: another
    /// maker, one extension, both checksums right.
    fn dumped() -> [u8; MAX_LEN] {
        let mut bytes = [0u8; MAX_LEN];
        bytes[..LEN].copy_from_slice(&generate(b"DEL", 0x1234, b"Dell").expect("a block"));
        bytes[8..12].copy_from_slice(&[0x10, 0xac, 0x34, 0x12]);
        bytes[12..16].copy_from_slice(&[0xaa, 0xbb, 0xcc, 0xdd]);
        bytes[EXTENSIONS] = 1;
        bytes[LEN - 1] = 0u8.wrapping_sub(sum(&bytes[..LEN - 1]));
        bytes[LEN] = 0x02;
        bytes[LEN + 1] = 0x03;
        bytes[MAX_LEN - 1] = 0u8.wrapping_sub(sum(&bytes[LEN..MAX_LEN - 1]));
        bytes
    }

    #[test]
    fn a_dumped_edid_is_taken_whole_and_patched_per_slot() {
        let bytes = dumped();
        let edid = Edid::parse(&bytes).expect("valid");
        assert_eq!(edid.as_slice(), &bytes[..]);
        let five = edid.for_slot(5);
        assert!(valid(five.as_slice()), "both checksums after the patch");
        assert_eq!(edid.slot_of(five.as_slice()), Some(5));
        assert_eq!(
            &five.as_slice()[8..12],
            &[0x10, 0xac, 0x34, 0x12],
            "its maker kept"
        );
        assert_eq!(
            &five.as_slice()[LEN..],
            &bytes[LEN..],
            "the extension untouched"
        );
        assert_eq!(
            Edid::own().slot_of(five.as_slice()),
            None,
            "not the driver's own block's"
        );
    }

    #[test]
    fn a_damaged_dump_is_refused() {
        let good = dumped();
        assert!(Edid::parse(&good).is_some());
        // One good block and a zero byte: every checksum holds, the length
        // alone is wrong.
        let mut long = [0u8; LEN + 1];
        long[..LEN].copy_from_slice(
            Edid::own()
                .for_slot(0)
                .as_slice()
                .get(..LEN)
                .expect("a block"),
        );
        assert!(Edid::parse(&long).is_none(), "a length of no block count");
        // A header broken with its checksum kept right.
        let mut header = good;
        header[1] = 0;
        header[LEN - 1] = 0u8.wrapping_sub(sum(&header[..LEN - 1]));
        assert!(Edid::parse(&header).is_none(), "the header");
        let mut base = good;
        base[20] ^= 1;
        assert!(Edid::parse(&base).is_none(), "the base block's checksum");
        let mut extension = good;
        extension[LEN + 5] ^= 1;
        assert!(
            Edid::parse(&extension).is_none(),
            "the extension's checksum"
        );
        let mut count = *good.first_chunk::<LEN>().expect("a block");
        count[EXTENSIONS] = 1;
        count[LEN - 1] = 0u8.wrapping_sub(sum(&count[..LEN - 1]));
        assert!(
            Edid::parse(&count).is_none(),
            "one block saying another follows"
        );
        let own = Edid::own().for_slot(0);
        assert!(Edid::parse(own.as_slice()).is_some(), "the driver's own");
    }
}

//! What parsec-idd, our display driver, and its controller share: the
//! driver's identity, the control interface's requests and replies, the
//! monitors' modes and EDIDs, the settings file, and the section their
//! pictures are published in.
//!
//! No platform code and no allocation: the driver is a library inside
//! Windows' driver host, the controller a part of the app and of `vdd`, and
//! both compile this, so a request's layout and a monitor's identity are
//! written once and tested without the driver kit.

#![no_std]
#![deny(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
// A failing assertion is a test's point.
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

#[cfg(test)]
extern crate std;

pub mod control;
pub mod edid;
pub mod frames;
pub mod modes;
pub mod settings;

/// A GUID as Windows lays it out.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

/// The adapter's name in the device list, which people read and nothing is
/// found by.
pub const DEVICE: &str = "Open Parsec Display Adapter";
/// The driver's provider and the adapter's maker. Windows' prompt before it
/// installs the driver names it with the class: "Open Parsec Display adapters".
pub const PROVIDER: &str = "Open Parsec";

// The driver's identity. **None of it ever changes**: Windows knows the
// driver, its monitors and where each was on the desktop by these.

pub const HARDWARE_ID: &str = r"Root\parsec-idd";
/// The driver's name in its log's lines.
pub const LOG: &str = "parsec-idd";
/// The settings file's folder, under `%ProgramData%`.
pub const FOLDER: &str = r"ParsecDisplay\idd";
/// Where the switches are that an administrator alone may turn, under
/// `HKEY_LOCAL_MACHINE`: the settings file is anyone's to write.
pub const SWITCHES: &str = r"SOFTWARE\ParsecDisplay";
/// The switch that lets any program of a person signed in read the monitors'
/// pictures ([`frames`]): on with a number that isn't zero. Without it
/// administrators' programs alone may.
pub const FRAMES_FOR_ALL: &str = "DirectFramesForAll";
/// The monitors' code in their hardware IDs: [`edid::MAKER`] and
/// [`edid::PRODUCT`], as Windows writes them.
pub const MONITOR_ID: &str = "PDD0001";

/// The interface the controller opens, {63001ed0-7f89-4eb2-9e35-ed7b471316ab}.
pub const CONTROL_INTERFACE: Guid = Guid {
    data1: 0x6300_1ed0,
    data2: 0x7f89,
    data3: 0x4eb2,
    data4: [0x9e, 0x35, 0xed, 0x7b, 0x47, 0x13, 0x16, 0xab],
};

/// The monitors' container, {a7f482f3-38ca-49c9-bbd3-39046c7b1700}, the slot
/// its last byte.
const CONTAINER: Guid = Guid {
    data1: 0xa7f4_82f3,
    data2: 0x38ca,
    data3: 0x49c9,
    data4: [0xbb, 0xd3, 0x39, 0x04, 0x6c, 0x7b, 0x17, 0x00],
};

/// How many monitors the adapter carries, each a slot.
pub const MAX_MONITORS: usize = 16;

/// A monitor's container, the same for a slot across replugs and reboots, so
/// Windows keeps the display's arrangement for it.
pub const fn container_id(slot: u8) -> Guid {
    let [a, b, c, d, e, f, g, _] = CONTAINER.data4;
    Guid {
        data4: [a, b, c, d, e, f, g, slot],
        ..CONTAINER
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::string::String;

    use super::*;

    #[test]
    fn a_slots_container_carries_the_slot_and_nothing_else_differs() {
        for slot in [0, 15] {
            let id = container_id(slot);
            assert_eq!(
                (id.data1, id.data2, id.data3),
                (CONTAINER.data1, CONTAINER.data2, CONTAINER.data3)
            );
            assert_eq!(id.data4[..7], CONTAINER.data4[..7]);
            assert_eq!(id.data4[7], slot);
        }
        assert_ne!(container_id(3), container_id(4), "each slot its own");
    }

    /// The identity is given out with the first install: a change here makes
    /// every display a new one to Windows, and the driver another driver.
    #[test]
    fn the_identity_stays() {
        let text = |id: Guid| {
            let [a, b, tail @ ..] = id.data4;
            let tail: String = tail.iter().map(|byte| format!("{byte:02x}")).collect();
            format!(
                "{:08x}-{:04x}-{:04x}-{a:02x}{b:02x}-{tail}",
                id.data1, id.data2, id.data3
            )
        };
        assert_eq!(
            text(CONTROL_INTERFACE),
            "63001ed0-7f89-4eb2-9e35-ed7b471316ab"
        );
        assert_eq!(
            text(container_id(0)),
            "a7f482f3-38ca-49c9-bbd3-39046c7b1700"
        );
        assert_eq!(HARDWARE_ID, r"Root\parsec-idd");
        let own = edid::Edid::own();
        let maker = edid::maker(own.as_slice()).unwrap();
        let product = u16::from_le_bytes([own.as_slice()[10], own.as_slice()[11]]);
        assert_eq!(
            format!("{}{product:04X}", core::str::from_utf8(&maker).unwrap()),
            MONITOR_ID
        );
    }
}

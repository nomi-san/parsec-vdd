//! What Sunshine, the streaming host, wants to know of a display, and what it
//! says of the client it streams to.
//!
//! **It knows a display by an ID**, which its `output_name` takes. Since
//! January 2025 that is no `\\.\DISPLAYn`, whose number can be another one once
//! a monitor comes back, and one that Sunshine doesn't know has it stream the
//! main screen. It is a UUID that its library, libdisplaydevice, makes of the
//! monitor's EDID and the lasting parts of its instance ID. So a display keeps
//! its ID over restarts and modes, and when it's added again at its index. It
//! gets another one with another EDID, which a name is part of, and with its
//! adapter at another place in the device tree.

use std::ptr::null;

use parsec_vdd::INDEX_BASE;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};

use crate::driver::Driver;
use crate::{display, pnp};

/// The mode that a stream's client asks for, such as `2340x1080@90`: Sunshine
/// tells it to the commands it runs. None where Sunshine runs none of this.
pub fn client_mode() -> Option<String> {
    mode_in(|name| std::env::var(name).ok())
}

fn mode_in(variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    let number = |name| {
        let number: u32 = variable(name)?.trim().parse().ok()?;
        (number > 0).then_some(number)
    };
    let (width, height) = (
        number("SUNSHINE_CLIENT_WIDTH")?,
        number("SUNSHINE_CLIENT_HEIGHT")?,
    );
    let hz = number("SUNSHINE_CLIENT_FPS")?;
    Some(format!("{width}x{height}@{hz}"))
}

/// The ID of `driver`'s display at `index`, on or off, whatever session asks.
/// None while there's no such display.
pub fn id(driver: &dyn Driver, index: u32) -> Option<String> {
    // IddCx numbers a monitor's connector by its index from this base, with
    // either driver.
    let monitor = monitor(driver.hardware_id(), INDEX_BASE + index)?;
    id_of(&pnp::edid(monitor.devinst)?, &monitor.instance_id)
}

/// The monitor on connector `uid` of the adapter with this hardware ID. Not
/// found by its code, which a dumped EDID brings its own of.
fn monitor(hardware_id: &str, uid: u32) -> Option<pnp::ClassDevice> {
    pnp::class_devices(&pnp::MONITOR_CLASS)
        .into_iter()
        .find(|monitor| {
            display::uid(&monitor.instance_id) == uid
                && pnp::parent(monitor.devinst)
                    .and_then(|(adapter, _)| pnp::hardware_id(adapter))
                    .is_some_and(|id| id.eq_ignore_ascii_case(hardware_id))
        })
}

/// The ID Sunshine makes of a monitor with this EDID, as Windows keeps it, and
/// this instance ID, as the device tree spells it. None for an instance ID
/// that isn't in a monitor's form.
///
/// `DISPLAY\PDD0001\1&28A6823A&4&UID256` counts the adapter's installs after
/// the second `&`, which is the one part left out. The first number is made of
/// the adapter's own instance ID, the last is the connector's.
pub fn id_of(edid: &[u8], instance_id: &str) -> Option<String> {
    let mut ands = instance_id.match_indices('&').map(|(at, _)| at).skip(1);
    let (count, connector) = (ands.next()?, ands.next()?);
    let lasting = [&instance_id[..count], &instance_id[connector..]].concat();
    // A version 5 UUID hashes its namespace first, here the null one. The
    // library hashes the string's ending zero as well.
    let mut hashed = vec![0u8; 16];
    hashed.extend_from_slice(edid);
    hashed.extend(lasting.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    let mut uuid = sha1(&hashed)?;
    uuid[6] = uuid[6] & 0x0f | 0x50;
    uuid[8] = uuid[8] & 0x3f | 0x80;
    let hex: String = uuid[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let [a, b, c, d, e] = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    Some(format!("{{{a}-{b}-{c}-{d}-{e}}}"))
}

/// SHA-1, by Windows' own provider.
fn sha1(data: &[u8]) -> Option<[u8; 20]> {
    let mut digest = [0u8; 20];
    let size = u32::try_from(data.len()).ok()?;
    // SAFETY: SHA-1's pseudo-handle, no secret, `size` bytes of input and an
    // output of the digest's size.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA1_ALG_HANDLE,
            null(),
            0,
            data.as_ptr(),
            size,
            digest.as_mut_ptr(),
            digest.len() as u32,
        )
    };
    (status == 0).then_some(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parsec VDD's EDID of display 0, as `docs/PARSEC_VDD_SPECS.md` has it.
    const PARSEC: [u8; 256] = [
        0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x42, 0x63, 0xd0, 0xcd, 0xed, 0x5f, 0x84,
        0x00, 0x11, 0x1e, 0x01, 0x04, 0xa5, 0x35, 0x1e, 0x78, 0x3b, 0x57, 0xe0, 0xa5, 0x54, 0x4f,
        0x9d, 0x26, 0x12, 0x50, 0x54, 0x27, 0xcf, 0x00, 0x71, 0x4f, 0x81, 0x80, 0x81, 0x40, 0x81,
        0xc0, 0x81, 0x00, 0x95, 0x00, 0xb3, 0x00, 0x01, 0x01, 0x86, 0x6f, 0x80, 0xa0, 0x70, 0x38,
        0x40, 0x40, 0x30, 0x20, 0x35, 0x00, 0xe0, 0x0e, 0x11, 0x00, 0x00, 0x1a, 0x00, 0x00, 0x00,
        0xfd, 0x00, 0x30, 0xa5, 0xc1, 0xc1, 0x29, 0x01, 0x0a, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20,
        0x00, 0x00, 0x00, 0xfc, 0x00, 0x50, 0x61, 0x72, 0x73, 0x65, 0x63, 0x56, 0x44, 0x41, 0x0a,
        0x20, 0x20, 0x20, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0xc6, 0x02, 0x03, 0x10, 0x00, 0x4b, 0x90, 0x05,
        0x04, 0x03, 0x02, 0x01, 0x11, 0x12, 0x13, 0x14, 0x1f, 0x8a, 0x4d, 0x80, 0xa0, 0x70, 0x38,
        0x2c, 0x40, 0x30, 0x20, 0x35, 0x00, 0xe0, 0x0e, 0x11, 0x00, 0x00, 0x1a, 0xfe, 0x5b, 0x80,
        0xa0, 0x70, 0x38, 0x35, 0x40, 0x30, 0x20, 0x35, 0x00, 0xe0, 0x0e, 0x11, 0x00, 0x00, 0x1a,
        0xfc, 0x7e, 0x80, 0x88, 0x70, 0x38, 0x12, 0x40, 0x18, 0x20, 0x35, 0x00, 0xe0, 0x0e, 0x11,
        0x00, 0x00, 0x1e, 0xa4, 0x9c, 0x80, 0xa0, 0x70, 0x38, 0x59, 0x40, 0x30, 0x20, 0x35, 0x00,
        0xe0, 0x0e, 0x11, 0x00, 0x00, 0x1a, 0x02, 0x3a, 0x80, 0x18, 0x71, 0x38, 0x2d, 0x40, 0x58,
        0x2c, 0x45, 0x00, 0xe0, 0x0e, 0x11, 0x00, 0x00, 0x1e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0xa6,
    ];

    /// On the third such adapter of a PC.
    const THIRD: &str = r"DISPLAY\PSCCDD0\1&33320F0&0&UID256";

    /// What somebody's Sunshine wrote in its log of their display: issue 3571
    /// of github.com/SunshineStream/Sunshine, in January 2025.
    #[test]
    fn makes_the_id_that_sunshine_logged_for_a_parsec_display() {
        assert_eq!(
            id_of(&PARSEC, THIRD).as_deref(),
            Some("{fb5c30ab-9671-54c9-8739-00b008ae5da6}")
        );
    }

    #[test]
    fn takes_the_clients_mode_where_sunshine_says_all_of_it() {
        let said = |width: &str, height: &str, fps: &str| {
            let said = [
                ("SUNSHINE_CLIENT_WIDTH", width.to_string()),
                ("SUNSHINE_CLIENT_HEIGHT", height.to_string()),
                ("SUNSHINE_CLIENT_FPS", fps.to_string()),
            ];
            mode_in(|name| {
                let value = &said.iter().find(|(known, _)| *known == name)?.1;
                (!value.is_empty()).then(|| value.clone())
            })
        };
        assert_eq!(said("2340", "1080", "90").as_deref(), Some("2340x1080@90"));
        for (width, height, fps) in [
            ("", "1080", "90"),
            ("2340", "", "90"),
            ("2340", "1080", ""),
            // What Sunshine says of a client that asked for nothing.
            ("0", "0", "0"),
            ("wide", "1080", "90"),
        ] {
            assert_eq!(said(width, height, fps), None, "{width} {height} {fps}");
        }
    }

    #[test]
    fn a_reinstalled_driver_keeps_the_id() {
        let again = THIRD.replace("&0&UID", "&12&UID");
        assert_ne!(again, THIRD);
        assert_eq!(id_of(&PARSEC, &again), id_of(&PARSEC, THIRD));
    }

    #[test]
    fn another_connector_adapter_or_edid_is_another_id() {
        let one = id_of(&PARSEC, THIRD);
        assert!(one.is_some());
        for instance_id in [
            THIRD.replace("UID256", "UID257"),
            THIRD.replace("33320F0", "28A6823A"),
        ] {
            assert_ne!(id_of(&PARSEC, &instance_id), one, "{instance_id}");
        }
        let mut named = PARSEC;
        named[95] = b'p';
        assert_ne!(id_of(&named, THIRD), one);
    }

    #[test]
    fn an_instance_id_of_another_form_has_none() {
        for instance_id in ["", r"DISPLAY\PSCCDD0", r"DISPLAY\PSCCDD0\1&33320F0&0"] {
            assert_eq!(id_of(&PARSEC, instance_id), None, "{instance_id}");
        }
    }
}

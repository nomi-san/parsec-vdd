//! Parsec VDD's driver files, taken out of Parsec's own installer: the
//! setup downloads the installer from Parsec, and nothing of Parsec's is
//! carried in ours. The installer must be one of the releases pinned here, by
//! its SHA-256, and its three files are found by their own.
//!
//! The installer is NSIS's, uncompressed but for its blocks: after the stub, on
//! a 512-byte boundary, a header of 28 bytes (flags, signature, the words
//! `NullsoftInst`, the header's size, the archive's size), then each stored
//! file as a 32-bit size, its top bit set when the block is compressed, and
//! the block, raw deflate when compressed. Walking the blocks and keeping those
//! whose digest is pinned needs neither 7-Zip nor NSIS's script.

use std::ptr::null;

use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

/// The driver's files, the INF first.
pub const FILES: [&str; 3] = ["mm.inf", "mm.cat", "mm.dll"];

/// A release of Parsec VDD whose installer this takes apart.
pub struct Release {
    pub version: &'static str,
    /// The installer's SHA-256, as `https://builds.parsec.app/vdd/` serves it.
    installer: &'static str,
    /// Its files' SHA-256, in `FILES`' order.
    files: [&'static str; 3],
}

/// 0.41 below Windows 10 22H2, 0.45 from it; 0.38 is left out, as 0.41 runs
/// wherever it does.
/// Checked 2026-12-21: the installers byte for byte Parsec's links and the
/// `distro` branch's copies, the files signed by Microsoft.
pub const RELEASES: [Release; 2] = [
    Release {
        version: "0.41",
        installer: "317977c5abd58f1c3f7b27ef7f96947efd07e6d35b27e415cea5daa6007629b1",
        files: [
            "b003d2fe10c366fb454324149b46d6b14fb17abb75f79fa8bc9e0043fc56c942",
            "5852d0c23ec74a2f5594bc498525e7beb29ce25bd7adac4906ddbdcbf539b1f9",
            "7f2e8860d56461ea5eb2d2d54a63fc934f3694b32eda72170e069797d846d6c7",
        ],
    },
    Release {
        version: "0.45",
        installer: "e23332448fdaf5aa017cb308db5ef6855fac526a7ded05d80c039404126d5362",
        files: [
            "34da9ff45c13577631f67e33d11b8a26e3d22ca685d00c388b6122a795800588",
            "136e64ac07dce5a3b4935d5a9c5cfe03983c0b3065f46a30a45536d5b1681d5c",
            "96db6ae2f950b56e52be3e68f92893afa94645eae09fea2abd5dd1985758150a",
        ],
    },
];

/// The header's signature and words, 4 bytes into it.
const SIGNATURE: &[u8] = b"\xef\xbe\xad\xdeNullsoftInst";
/// No block of these installers comes near it.
const LIMIT: usize = 16 << 20;

/// A release's driver, taken out of its installer.
pub struct Driver {
    pub release: &'static Release,
    /// In `FILES`' order.
    pub files: [Vec<u8>; 3],
}

/// The driver in `installer`, which must be a pinned release's.
pub fn take_apart(installer: &[u8]) -> Result<Driver, String> {
    let digest = sha256(installer)?;
    let release = RELEASES
        .iter()
        .find(|release| release.installer == digest)
        .ok_or_else(|| {
            format!(
                "That isn't Parsec VDD {}'s installer as Parsec serves it (its SHA-256 is \
                 {digest}).",
                RELEASES.map(|release| release.version).join(" or ")
            )
        })?;
    let mut files: [Option<Vec<u8>>; 3] = Default::default();
    for block in blocks(installer)? {
        let digest = sha256(&block)?;
        if let Some(at) = release.files.iter().position(|file| *file == digest) {
            files[at] = Some(block);
        }
    }
    let mut found = Vec::with_capacity(3);
    for (file, name) in files.into_iter().zip(FILES) {
        found.push(
            file.ok_or_else(|| {
                format!("No {name} in Parsec VDD {}'s installer.", release.version)
            })?,
        );
    }
    let files: [Vec<u8>; 3] = found.try_into().map_err(|_| "three files")?;
    Ok(Driver { release, files })
}

/// Every stored block of an NSIS installer, inflated: the header's first.
fn blocks(data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let not_nsis = || "That isn't an NSIS installer.".to_string();
    let start = (0..data.len())
        .step_by(512)
        .find(|start| data.get(start + 4..start + 4 + SIGNATURE.len()) == Some(SIGNATURE))
        .ok_or_else(not_nsis)?;
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    let total = word(start + 24).ok_or_else(not_nsis)? as usize;
    let end = start
        .checked_add(total)
        .filter(|end| *end <= data.len())
        .ok_or_else(not_nsis)?;
    let mut at = start + 28;
    let mut blocks = Vec::new();
    // The archive ends with a 4-byte checksum, which no block fits in.
    while let Some(size_word) = word(at).filter(|_| at + 4 <= end) {
        let size = (size_word & 0x7fff_ffff) as usize;
        let body = at + 4;
        if size == 0 || body + size > end {
            break;
        }
        let raw = &data[body..body + size];
        blocks.push(if size_word & 0x8000_0000 != 0 {
            miniz_oxide::inflate::decompress_to_vec_with_limit(raw, LIMIT)
                .map_err(|failure| format!("A block won't inflate ({failure:?})."))?
        } else {
            raw.to_vec()
        });
        at = body + size;
    }
    Ok(blocks)
}

/// SHA-256 in lowercase hex, by Windows' own provider.
pub fn sha256(data: &[u8]) -> Result<String, String> {
    let mut digest = [0u8; 32];
    let size = u32::try_from(data.len()).map_err(|_| "Too large to hash.".to_string())?;
    // SAFETY: SHA-256's pseudo-handle, no secret, `size` bytes of input and an
    // output of the digest's size.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            null(),
            0,
            data.as_ptr(),
            size,
            digest.as_mut_ptr(),
            digest.len() as u32,
        )
    };
    if status != 0 {
        return Err(format!("Hashing failed (NTSTATUS {status:#x})."));
    }
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes() {
        assert_eq!(
            sha256(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256(b"").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    /// An installer's shape: a stub, the header on a 512-byte boundary, a
    /// compressed block, a stored one, the checksum.
    fn installer(blocks: &[(&[u8], bool)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (data, compressed) in blocks {
            let stored = if *compressed {
                miniz_oxide::deflate::compress_to_vec(data, 6)
            } else {
                data.to_vec()
            };
            let mut size = stored.len() as u32;
            if *compressed {
                size |= 0x8000_0000;
            }
            body.extend(size.to_le_bytes());
            body.extend(stored);
        }
        let mut data = vec![0x4d; 1024];
        let total = (28 + body.len() + 4) as u32;
        data.extend(0u32.to_le_bytes());
        data.extend(SIGNATURE);
        data.extend(0u32.to_le_bytes());
        data.extend(total.to_le_bytes());
        data.extend(body);
        data.extend([1, 2, 3, 4]);
        data
    }

    #[test]
    fn walks_the_blocks() {
        let header = b"the header".repeat(20);
        let file = b"[Version]\r\nClass=Display\r\n".to_vec();
        let data = installer(&[(&header, true), (&file, false), (b"third", true)]);
        let found = blocks(&data).unwrap();
        assert_eq!(found, vec![header, file, b"third".to_vec()]);
        assert!(blocks(&[0u8; 2048]).is_err());
    }

    #[test]
    fn refuses_an_installer_not_pinned() {
        let data = installer(&[(b"header", true), (b"mm.inf", false)]);
        let refusal = take_apart(&data).err().unwrap();
        assert!(refusal.contains("0.41 or 0.45"), "{refusal}");
    }

    /// Parsec's real installers: `PARSEC_VDD_INSTALLERS` names a folder with
    /// `parsec-vdd-0.41.0.0.exe` and `parsec-vdd-0.45.0.0.exe`, such as the
    /// `distro` branch's `drivers`. `cargo test -p vdd -- --ignored`.
    #[test]
    #[ignore]
    fn takes_apart_parsecs_installers() {
        let folder = std::path::PathBuf::from(std::env::var_os("PARSEC_VDD_INSTALLERS").unwrap());
        for release in &RELEASES {
            let data =
                std::fs::read(folder.join(format!("parsec-vdd-{}.0.0.exe", release.version)))
                    .unwrap();
            let driver = take_apart(&data).unwrap();
            assert_eq!(driver.release.version, release.version);
            for (file, pinned) in driver.files.iter().zip(release.files) {
                assert_eq!(sha256(file).unwrap(), pinned);
            }
            assert!(
                String::from_utf8_lossy(
                    &driver.files[0]
                        .iter()
                        .copied()
                        .filter(|b| *b != 0)
                        .collect::<Vec<_>>()
                )
                .contains(r"Root\Parsec\VDA")
            );
        }
    }
}

//! Checking GitHub for a newer release, as v1 did; it only tells.

use std::cmp::Ordering;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Networking::WinHttp::{
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
};

use crate::wide::wide;

/// Where a person gets the latest release.
pub const RELEASES: &str = "https://github.com/nomi-san/parsec-vdd/releases/latest";

const HOST: &str = "api.github.com";
const LATEST: &str = "/repos/nomi-san/parsec-vdd/releases/latest";

/// The latest release's version when it's newer than this app's.
pub fn check() -> Result<Option<String>, String> {
    let body = get(HOST, LATEST)?;
    let tag = tag_name(&body).ok_or("GitHub answered no release")?;
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    Ok(newer(&version, env!("CARGO_PKG_VERSION")).then_some(version))
}

/// The `"tag_name"` of a release's JSON.
fn tag_name(json: &str) -> Option<String> {
    let after = &json[json.find("\"tag_name\"")? + "\"tag_name\"".len()..];
    let after = after
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    Some(after[..after.find('"')?].to_string())
}

/// `version` is past `current` in semantic versioning's order: by their
/// numbers, then a release past its own pre-releases (2.0.0 is past
/// 2.0.0-beta.1, so a beta hears of its release), then pre-releases by their
/// dot-separated parts, numbers by value and below words. What follows a `+`
/// counts for nothing.
fn newer(version: &str, current: &str) -> bool {
    order(version, current) == Ordering::Greater
}

fn order(a: &str, b: &str) -> Ordering {
    // The numbers, three of them however many are written, and the
    // pre-release after the first `-`.
    let parts = |text: &str| -> ([u32; 3], Option<String>) {
        let text = text.split('+').next().unwrap_or_default();
        let (numbers, pre) = match text.split_once('-') {
            Some((numbers, pre)) => (numbers, Some(pre.to_string())),
            None => (text, None),
        };
        let mut out = [0; 3];
        for (slot, part) in out.iter_mut().zip(numbers.split('.')) {
            *slot = part.parse().unwrap_or(0);
        }
        (out, pre)
    };
    let ((a_numbers, a_pre), (b_numbers, b_pre)) = (parts(a), parts(b));
    a_numbers
        .cmp(&b_numbers)
        .then_with(|| match (a_pre, b_pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => pre_release_order(&a, &b),
        })
}

fn pre_release_order(a: &str, b: &str) -> Ordering {
    let mut a = a.split('.');
    let mut b = b.split('.');
    loop {
        let found = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                (Ok(_), Err(_)) => Ordering::Less,
                (Err(_), Ok(_)) => Ordering::Greater,
                (Err(_), Err(_)) => a.cmp(b),
            },
        };
        if found != Ordering::Equal {
            return found;
        }
    }
}

/// A GET over HTTPS through WinHTTP, which brings Windows' own proxy and
/// certificate settings.
fn get(host: &str, path: &str) -> Result<String, String> {
    struct Handle(*mut std::ffi::c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle WinHTTP gave.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }
    let failed = |what: &str| format!("{what} failed ({})", std::io::Error::last_os_error());
    let agent = wide("ParsecDisplay");
    let (host, path, verb) = (wide(host), wide(path), wide("GET"));
    // SAFETY: NUL-terminated strings; every handle is closed when dropped.
    unsafe {
        let session = Handle(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ));
        if session.0.is_null() {
            return Err(failed("Opening WinHTTP"));
        }
        WinHttpSetTimeouts(session.0, 5_000, 5_000, 5_000, 10_000);
        let connection = Handle(WinHttpConnect(
            session.0,
            host.as_ptr(),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ));
        if connection.0.is_null() {
            return Err(failed("Connecting"));
        }
        let request = Handle(WinHttpOpenRequest(
            connection.0,
            verb.as_ptr(),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null()
            || WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return Err(failed("The request"));
        }
        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut size,
            null_mut(),
        );
        if status != 200 {
            return Err(format!("GitHub answered {status}"));
        }
        let mut body = Vec::new();
        loop {
            let mut available = 0u32;
            if WinHttpQueryDataAvailable(request.0, &mut available) == 0 {
                return Err(failed("Reading"));
            }
            if available == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + available as usize, 0);
            let mut read = 0u32;
            if WinHttpReadData(
                request.0,
                body[start..].as_mut_ptr().cast(),
                available,
                &mut read,
            ) == 0
            {
                return Err(failed("Reading"));
            }
            body.truncate(start + read as usize);
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_tag() {
        let json = r#"{"url":"x","tag_name": "v1.0.2","name":"ParsecDisplay v1.0.2"}"#;
        assert_eq!(super::tag_name(json).as_deref(), Some("v1.0.2"));
        assert_eq!(super::tag_name("{}"), None);
    }

    /// Asks GitHub for real: `cargo test -p parsec-display -- --ignored`.
    #[test]
    #[ignore]
    fn asks_github() {
        let answer = super::check();
        println!("GitHub: {answer:?}");
        assert!(answer.is_ok());
    }

    #[test]
    fn compares_versions_by_their_numbers() {
        assert!(!super::newer("1.0.2", "2.0.0-dev"));
        assert!(super::newer("2.0.1", "2.0.0-dev"));
        assert!(super::newer("2.1", "2.0.9"));
        assert!(!super::newer("2.0.0", "2.0.0"));
        assert!(!super::newer("2.0", "2.0.0"));
    }

    #[test]
    fn a_release_is_past_its_pre_releases() {
        assert!(super::newer("2.0.0", "2.0.0-beta.1"));
        assert!(super::newer("2.0.0", "2.0.0-dev"));
        assert!(!super::newer("2.0.0-beta.1", "2.0.0"));
        assert!(!super::newer("2.0.0-beta.9", "2.0.1-beta.1"));
    }

    #[test]
    fn compares_pre_releases_by_their_parts() {
        assert!(super::newer("2.0.0-beta.2", "2.0.0-beta.1"));
        assert!(super::newer("2.0.0-beta.10", "2.0.0-beta.9"));
        assert!(super::newer("2.0.0-rc.1", "2.0.0-beta.3"));
        assert!(super::newer("2.0.0-beta.1", "2.0.0-beta"));
        assert!(super::newer("2.0.0-beta", "2.0.0-1"));
        assert!(!super::newer("2.0.0-beta.1", "2.0.0-beta.1"));
        assert!(!super::newer("2.0.0+abc", "2.0.0"));
    }
}

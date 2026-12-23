//! Checking GitHub for a newer release, as v1 did; it only tells. A
//! pre-release hears of newer pre-releases too, a release of releases alone.

use std::cmp::Ordering;

#[cfg(target_os = "linux")]
mod program;
#[cfg(windows)]
mod winhttp;

#[cfg(target_os = "linux")]
use program::get;
#[cfg(target_os = "linux")]
pub use program::is_here as can_check;
#[cfg(windows)]
use winhttp::get;

/// Where a person finds every release, each on a page of its own below it.
pub const RELEASES: &str = "https://github.com/nomi-san/parsec-vdd/releases";

const HOST: &str = "api.github.com";
/// What GitHub calls the latest, which leaves pre-releases out.
const LATEST: &str = "/repos/nomi-san/parsec-vdd/releases/latest";
/// The last few, pre-releases among them.
const LAST: &str = "/repos/nomi-san/parsec-vdd/releases?per_page=10";

/// A release that is newer than this app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer {
    tag: String,
}

impl Newer {
    pub fn version(&self) -> &str {
        version(&self.tag)
    }

    /// Where a person gets it.
    pub fn page(&self) -> String {
        format!("{RELEASES}/tag/{}", self.tag)
    }
}

/// The newest release, when it's newer than this app.
pub fn check() -> Result<Option<Newer>, String> {
    let current = env!("CARGO_PKG_VERSION");
    let path = if current.contains('-') { LAST } else { LATEST };
    find(&get(HOST, path)?, current)
}

fn find(json: &str, current: &str) -> Result<Option<Newer>, String> {
    let newest = tags(json)
        .into_iter()
        .max_by(|a, b| order(version(a), version(b)));
    let tag = newest.ok_or("GitHub answered no release")?;
    Ok(newer(version(tag), current).then(|| Newer { tag: tag.into() }))
}

/// What follows the `v` of a tag.
fn version(tag: &str) -> &str {
    tag.trim_start_matches(['v', 'V'])
}

/// The `"tag_name"` of each release in GitHub's JSON, but for one that can't
/// be in an address as it is.
fn tags(json: &str) -> Vec<&str> {
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-_+".contains(c);
    json.split("\"tag_name\"")
        .skip(1)
        .filter_map(text)
        .filter(|tag| !tag.is_empty() && tag.chars().all(plain))
        .collect()
}

/// The text a key has, from right after the key.
fn text(after: &str) -> Option<&str> {
    let after = after.trim_start().strip_prefix(':')?;
    let after = after.trim_start().strip_prefix('"')?;
    Some(&after[..after.find('"')?])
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

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_tags() {
        let json = r#"{"url":"x","tag_name": "v1.0.2","name":"ParsecDisplay v1.0.2"}"#;
        assert_eq!(super::tags(json), ["v1.0.2"]);
        let two = r#"[{"tag_name":"v2","body":"a \"tag_name\": \"v9\""},{"tag_name":"v1"}]"#;
        assert_eq!(super::tags(two), ["v2", "v1"], "not what the notes say");
        let odd = r#"[{"tag_name":"v9/../x"},{"tag_name":""},{"tag_name":"v 3"},{"tag_name":7,"id":"v8"}]"#;
        assert!(super::tags(odd).is_empty(), "{:?}", super::tags(odd));
    }

    #[test]
    fn finds_the_newest_that_is_newer() {
        let found = |tags: &[&str], current: &str| {
            let one = |tag: &&str| format!(r#"{{"url":"x","tag_name":"{tag}","draft":false}}"#);
            let all: Vec<_> = tags.iter().map(one).collect();
            let found = super::find(&format!("[{}]", all.join(",")), current).unwrap();
            found.map(|newer| (newer.version().to_string(), newer.page()))
        };
        let page = |tag: &str| format!("https://github.com/nomi-san/parsec-vdd/releases/tag/{tag}");
        let betas = [
            "v0.45.1",
            "v2.0.0-beta.9",
            "v2.0.0-beta.10",
            "v2.0.0-beta.2",
        ];
        assert_eq!(
            found(&betas, "2.0.0-beta.1"),
            Some(("2.0.0-beta.10".into(), page("v2.0.0-beta.10")))
        );
        assert_eq!(found(&betas, "2.0.0-beta.10"), None);
        // What a release asks for has the one.
        assert_eq!(
            found(&["v2.0.1"], "2.0.0"),
            Some(("2.0.1".into(), page("v2.0.1")))
        );
        assert_eq!(found(&["v0.45.1"], "2.0.0-beta.1"), None);
        assert!(super::find("[]", "2.0.0-beta.1").is_err());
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

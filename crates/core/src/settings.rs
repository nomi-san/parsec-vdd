//! The settings shared by the app, the CLI and the service: a file in
//! `%ProgramData%\ParsecDisplay` that every user may edit, one `key = value`
//! a line; on Linux each person's own, in `~/.config/parsec-display`. And the
//! record a keeper keeps of the Parsec VDD displays it brings back,
//! `state.conf` in a folder of the keeper's own.

use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::driver::DriverKind;

/// The settings folder, `%ProgramData%\ParsecDisplay`.
#[cfg(windows)]
pub fn folder() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(|root| PathBuf::from(root).join("ParsecDisplay"))
}

/// The settings folder, `parsec-display` in `$XDG_CONFIG_HOME` or `~/.config`.
#[cfg(not(windows))]
pub fn folder() -> Option<PathBuf> {
    let set = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    // A relative path there is to be passed over, by the specification.
    set.filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".config")))
        .map(|root| root.join("parsec-display"))
}

/// The settings file, `settings.conf` in [`folder`].
pub fn file() -> Option<PathBuf> {
    folder().map(|folder| folder.join("settings.conf"))
}

/// The settings, with v1's defaults where the file says nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// `driver = parsec` or `driver = idd`: the driver a person prefers.
    pub driver: Option<DriverKind>,
    /// `restore = on`: bring Parsec VDD's displays back when keeping starts;
    /// on Linux, the displays there were at the last sign-out. On unless
    /// turned off, as in v1.
    pub restore: bool,
    /// `fallback = on`: add a display while no other is connected. Off
    /// unless turned on, as in v1.
    pub fallback: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            driver: None,
            restore: true,
            fallback: false,
        }
    }
}

impl Settings {
    /// The settings file's settings; the defaults when there's none.
    pub fn load() -> Self {
        file()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    pub fn parse(text: &str) -> Self {
        let default = Self::default();
        Self {
            driver: value(text, "driver").and_then(DriverKind::parse),
            restore: value(text, "restore")
                .and_then(switch)
                .unwrap_or(default.restore),
            fallback: value(text, "fallback")
                .and_then(switch)
                .unwrap_or(default.fallback),
        }
    }
}

/// When the settings file last changed; None while there's none.
pub fn modified() -> Option<SystemTime> {
    std::fs::metadata(file()?)
        .and_then(|meta| meta.modified())
        .ok()
}

/// The driver a person prefers, `driver = parsec` or `driver = idd`.
pub fn preferred_driver() -> Option<DriverKind> {
    Settings::load().driver
}

/// Whether the settings file sets `key`.
pub fn is_set(key: &str) -> bool {
    get(key).is_some()
}

/// What the settings file sets `key` to, if it does.
pub fn get(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(file()?).ok()?;
    value(&text, key).map(str::to_string)
}

/// Set `key` to `value` in the settings file, keeping its other lines; the
/// folder is made when there's none.
pub fn set(key: &str, value: &str) -> io::Result<()> {
    let folder = folder().ok_or_else(|| io::Error::other("no settings folder"))?;
    std::fs::create_dir_all(&folder)?;
    let path = folder.join("settings.conf");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    write_aside(&folder, &path, &with_value(&text, key, value))
}

/// Whether a switch is on, as the settings file writes it.
pub fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// `text` with `key` set to `value`: its last line for the key changed, the
/// others for it dropped, or a line added.
fn with_value(text: &str, key: &str, value: &str) -> String {
    let line = format!("{key} = {value}");
    let mut lines: Vec<String> = Vec::new();
    let mut set = false;
    for existing in text.lines().rev() {
        let named = existing
            .split_once('=')
            .is_some_and(|(name, _)| name.trim() == key);
        if !named {
            lines.push(existing.to_string());
        } else if !set {
            lines.push(line.clone());
            set = true;
        }
    }
    lines.reverse();
    if !set {
        lines.push(line);
    }
    lines.join("\n") + "\n"
}

/// Write `text` beside `path` and move it into place, so the file is never
/// half written, nor written through a link left in its place.
pub fn write_aside(folder: &Path, path: &Path, text: &str) -> io::Result<()> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let aside = folder.join(format!("{name}.new"));
    let _ = std::fs::remove_file(&aside);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&aside)?;
    file.write_all(text.as_bytes())?;
    drop(file);
    std::fs::rename(&aside, path)
}

const STATE: &str = "state.conf";

/// The Parsec VDD displays recorded in `folder`'s `state.conf`, by index.
pub fn recorded(folder: &Path) -> BTreeSet<u32> {
    std::fs::read_to_string(folder.join(STATE))
        .ok()
        .and_then(|text| value(&text, "displays").map(indices))
        .unwrap_or_default()
}

/// Record `displays` in `folder`'s `state.conf`. Written aside and moved
/// into place, so the file is never half written, nor written through a
/// link left in its place.
pub fn record(folder: &Path, displays: &BTreeSet<u32>) -> io::Result<()> {
    let list = displays
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    write_aside(
        folder,
        &folder.join(STATE),
        &format!("# The Parsec VDD displays to bring back, by index.\ndisplays = {list}\n"),
    )
}

/// `0, 2` as the indices 0 and 2; Parsec VDD's run 0 to 15.
fn indices(text: &str) -> BTreeSet<u32> {
    text.split(',')
        .filter_map(|part| part.trim().parse().ok())
        .filter(|index| *index < 16)
        .collect()
}

fn switch(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Some(true),
        "off" | "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// The last value of `key` in `text`.
fn value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| name.trim() == key)
        .map(|(_, value)| value.trim())
        .next_back()
}

#[cfg(test)]
mod tests {
    use super::{Settings, indices, value};
    use crate::driver::DriverKind;

    #[test]
    fn reads_the_last_value_of_a_key() {
        let text = "driver = parsec\nother=1\n driver=idd \n";
        assert_eq!(value(text, "driver"), Some("idd"));
        assert_eq!(value(text, "missing"), None);
    }

    #[test]
    fn settings_default_as_v1() {
        let settings = Settings::parse("# nothing set\n");
        assert_eq!(settings, Settings::default());
        assert!(settings.restore);
        assert!(!settings.fallback);

        let driver = DriverKind::ALL[0];
        let settings = Settings::parse(&format!(
            "driver = {}\nrestore = off\nfallback = ON\n",
            driver.id()
        ));
        assert_eq!(settings.driver, Some(driver));
        assert!(!settings.restore);
        assert!(settings.fallback);

        // A value it can't read keeps the default.
        assert!(Settings::parse("restore = maybe").restore);
    }

    #[test]
    fn sets_a_value_keeping_the_rest() {
        let text = "# shared\ndriver = parsec\nrestore = on\nrestore=off\n";
        assert_eq!(
            super::with_value(text, "restore", "on"),
            "# shared\ndriver = parsec\nrestore = on\n"
        );
        assert_eq!(
            super::with_value(text, "fallback", "on"),
            "# shared\ndriver = parsec\nrestore = on\nrestore=off\nfallback = on\n"
        );
        assert_eq!(super::with_value("", "driver", "idd"), "driver = idd\n");
    }

    #[test]
    fn reads_indices() {
        assert_eq!(indices(" 0, 2,x, 16, 15"), [0, 2, 15].into_iter().collect());
        assert!(indices("").is_empty());
    }

    #[test]
    fn records_and_reads_back() {
        let folder = std::env::temp_dir().join(format!("vdd-settings-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let displays = [0, 1, 3].into_iter().collect();
        super::record(&folder, &displays).unwrap();
        assert_eq!(super::recorded(&folder), displays);
        super::record(&folder, &Default::default()).unwrap();
        assert!(super::recorded(&folder).is_empty());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

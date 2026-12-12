//! The settings shared by the app, the CLI and the service: a file in
//! `%ProgramData%\ParsecDisplay` that every user may edit, one `key = value`
//! a line.

use std::path::PathBuf;

use crate::driver::DriverKind;

/// The settings folder, `%ProgramData%\ParsecDisplay`.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(|root| PathBuf::from(root).join("ParsecDisplay"))
}

/// The driver a person prefers, `driver = parsec` or `driver = lowlat`.
pub fn preferred_driver() -> Option<DriverKind> {
    let text = std::fs::read_to_string(folder()?.join("settings.conf")).ok()?;
    value(&text, "driver").and_then(DriverKind::parse)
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
    #[test]
    fn reads_the_last_value_of_a_key() {
        let text = "driver = parsec\nother=1\n driver=lowlat \n";
        assert_eq!(super::value(text, "driver"), Some("lowlat"));
        assert_eq!(super::value(text, "missing"), None);
    }
}

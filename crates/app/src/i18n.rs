//! The app's texts, from `lang/*.lang`: v1's keys and strings, one
//! `key = value` a line, a newline written as `\n`. A text the language in
//! use lacks is English's.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The languages, English first: each its code and its file.
const FILES: [(&str, &str); 3] = [
    ("en", include_str!("../lang/en.lang")),
    ("vi", include_str!("../lang/vi.lang")),
    ("zh", include_str!("../lang/zh.lang")),
];

/// The language in use, by its place in [`FILES`].
static CURRENT: AtomicUsize = AtomicUsize::new(0);

fn tables() -> &'static [HashMap<&'static str, String>] {
    static TABLES: OnceLock<Vec<HashMap<&'static str, String>>> = OnceLock::new();
    TABLES.get_or_init(|| FILES.iter().map(|(_, text)| parse(text)).collect())
}

fn parse(text: &'static str) -> HashMap<&'static str, String> {
    text.lines()
        .filter_map(|line| line.split_once(" = "))
        .map(|(key, value)| (key.trim(), value.replace("\\n", "\n")))
        .collect()
}

/// Each language's code and its name for itself, as v1's menu listed them.
pub fn languages() -> Vec<(&'static str, String)> {
    FILES
        .iter()
        .zip(tables())
        .map(|((code, _), table)| {
            let name = table
                .get("lang_name")
                .cloned()
                .unwrap_or_else(|| code.to_string());
            (*code, name)
        })
        .collect()
}

/// The language in use.
pub fn current() -> &'static str {
    FILES[CURRENT.load(Ordering::Relaxed)].0
}

/// Use a language, by its code; one with no file is ignored.
pub fn set(code: &str) {
    if let Some(at) = FILES.iter().position(|(known, _)| *known == code) {
        CURRENT.store(at, Ordering::Relaxed);
    }
}

/// The language a name stands for, as v1 saved its choice: by the name.
#[cfg(windows)]
pub fn code_of(name: &str) -> Option<&'static str> {
    languages()
        .into_iter()
        .find(|(_, own)| own == name)
        .map(|(code, _)| code)
}

/// A language's name for itself, as v1 saved it.
#[cfg(windows)]
pub fn name_of(code: &str) -> Option<String> {
    languages()
        .into_iter()
        .find(|(known, _)| *known == code)
        .map(|(_, name)| name)
}

/// The text for `key`, else English's, else the key itself.
pub fn t(key: &str) -> String {
    let tables = tables();
    tables[CURRENT.load(Ordering::Relaxed)]
        .get(key)
        .or_else(|| tables[0].get(key))
        .cloned()
        .unwrap_or_else(|| key.to_string())
}

/// The text for `key` with `{0}` set to `arg`.
pub fn t1(key: &str, arg: impl Display) -> String {
    t(key).replace("{0}", &arg.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_every_v1_string() {
        let table = parse(FILES[0].1);
        // v1's but its question on exit, which went with the app's keeping;
        // the settings page's, the mirrors' and their menu's, the drivers',
        // the service's install, the word before Windows' driver prompt, the
        // one on a copy with parts missing, the two while installing, Linux'
        // own, why nothing can be changed from another session, the two on a
        // display that's off, the one on a monitor Windows turned off, when a
        // custom mode counts, and a refused change.
        assert_eq!(table.len(), 101);
        assert_eq!(table["t_add_display"], "Add display");
        assert!(table["t_msg_update_available"].contains('\n'));
        assert_eq!(
            t1("t_msg_exceeded_display_limit", 8).matches('8').count(),
            1
        );
    }

    #[test]
    fn every_language_says_what_english_says() {
        let english = parse(FILES[0].1);
        for (code, text) in FILES {
            let table = parse(text);
            let mut keys: Vec<_> = table.keys().collect();
            let mut want: Vec<_> = english.keys().collect();
            keys.sort();
            want.sort();
            assert_eq!(keys, want, "{code}");
            for (key, value) in &table {
                let placeholder = english[key].contains("{0}");
                assert_eq!(value.contains("{0}"), placeholder, "{code} {key}");
                assert_eq!(
                    value.matches('\n').count(),
                    english[key].matches('\n').count(),
                    "{code} {key}"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn names_languages_as_v1_saved_them() {
        assert_eq!(code_of("English"), Some("en"));
        assert_eq!(code_of("Tiếng Việt"), Some("vi"));
        assert_eq!(code_of("简体中文"), Some("zh"));
        assert_eq!(code_of("Klingon"), None);
        assert_eq!(name_of("vi").as_deref(), Some("Tiếng Việt"));
    }
}

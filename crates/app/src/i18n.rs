//! The app's texts, from `lang/*.lang`: v1's keys and strings, one
//! `key = value` a line, a newline written as `\n`.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;

const EN: &str = include_str!("../lang/en.lang");

fn table() -> &'static HashMap<&'static str, String> {
    static TABLE: OnceLock<HashMap<&'static str, String>> = OnceLock::new();
    TABLE.get_or_init(|| parse(EN))
}

fn parse(text: &'static str) -> HashMap<&'static str, String> {
    text.lines()
        .filter_map(|line| line.split_once(" = "))
        .map(|(key, value)| (key.trim(), value.replace("\\n", "\n")))
        .collect()
}

/// The text for `key`; the key itself when there's none.
pub fn t(key: &str) -> String {
    table().get(key).cloned().unwrap_or_else(|| key.to_string())
}

/// The text for `key` with `{0}` set to `arg`.
pub fn t1(key: &str, arg: impl Display) -> String {
    t(key).replace("{0}", &arg.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_every_v1_string() {
        let table = super::parse(super::EN);
        // v1's 40, and the settings page's.
        assert_eq!(table.len(), 52);
        assert_eq!(table["t_add_display"], "Add display");
        assert!(table["t_msg_prompt_leave_all"].contains('\n'));
        assert_eq!(
            super::t1("t_msg_exceeded_display_limit", 8)
                .matches('8')
                .count(),
            1
        );
    }
}

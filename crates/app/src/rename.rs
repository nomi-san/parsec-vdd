//! Giving one of our driver's displays a name, over the home page as the
//! settings page lies: a box with the name it shows now, what a name may be,
//! and what a rename costs. Empty, the display shows its own name again.

use egui::Ui;

use crate::ask::{Ask, AskAction, Words};
use crate::i18n::{t, t1};
use crate::menus::Target;

/// The rename, while its box is open.
#[derive(Debug, Clone)]
pub struct Rename {
    pub target: Target,
    /// Its number among the displays, for the title; 0 when unknown.
    number: u32,
    /// The name it shows now, which the box starts with.
    pub shown: String,
    pub ask: Ask,
}

impl Rename {
    pub fn new(target: Target, number: u32, shown: &str) -> Self {
        Self {
            target,
            number,
            shown: shown.to_string(),
            ask: Ask::new(shown, parsec_idd::MAX_NAME, false),
        }
    }

    /// The name to give, spaces around it dropped: none for the display's
    /// own; `Err` for text that is no name.
    pub fn name(&self) -> Result<Option<String>, ()> {
        let text = self.ask.text.trim();
        if text.is_empty() {
            Ok(None)
        } else if parsec_idd::valid_name(text) {
            Ok(Some(text.to_string()))
        } else {
            Err(())
        }
    }

    pub fn show(&mut self, ui: &mut Ui, actions: &mut Vec<AskAction>) {
        let number = match self.number {
            0 => "?".to_string(),
            number => number.to_string(),
        };
        let words = Words {
            title: t1("t_rename_title", number),
            // What a name may be, and costs.
            hint: t("t_rename_hint"),
            wrong: self.name().is_err().then(|| t("t_name_invalid")),
        };
        self.ask.show(ui, words, actions);
    }
}

#[cfg(test)]
mod tests {
    use vdd_core::DriverKind;

    use super::*;

    fn typed(text: &str) -> Rename {
        let mut rename = Rename::new(
            Target {
                driver: DriverKind::Idd,
                index: 0,
            },
            2,
            "OpenParsecVDA",
        );
        rename.ask.text = text.to_string();
        rename
    }

    #[test]
    fn reads_the_box_as_a_name_or_the_displays_own() {
        assert_eq!(
            typed("OpenParsecVDA").ask.text,
            "OpenParsecVDA",
            "starts as shown"
        );
        assert_eq!(
            typed("  Living room ").name(),
            Ok(Some("Living room".into()))
        );
        assert_eq!(typed("").name(), Ok(None), "its own name");
        assert_eq!(typed("   ").name(), Ok(None), "spaces alone are nothing");
        assert_eq!(typed("M\u{e0}n h\u{ec}nh").name(), Err(()), "no ASCII");
        assert_eq!(typed("Fourteen chars").name(), Err(()), "too long");
        assert_eq!(
            typed("Thirteen char").name(),
            Ok(Some("Thirteen char".into()))
        );
    }
}

//! Giving one of our driver's displays a name, over the home page as the
//! settings page lies: a box with the name it shows now, what a name may be,
//! and what a rename costs. Empty, the display shows its own name again.

use egui::{
    Align2, Color32, FontId, Key, Pos2, Rect, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};

use crate::home::{self, SIZE};
use crate::i18n::{t, t1};
use crate::menus::Target;
use crate::page::{BOX, BOX_FOCUS, BOX_HOVER, DIM, SCRIM};

/// The words when the text is no name: amber, on the dark scrim.
const WARN: Color32 = Color32::from_rgb(0xff, 0xc0, 0x60);
/// The box, centered under the title's half of the page.
const FIELD: Rect = Rect::from_min_max(pos2(240.0, 150.0), pos2(560.0, 182.0));
/// The words under it, as wide as they wrap.
const WORDS_WIDTH: f32 = 480.0;

/// The rename, while its box is open.
#[derive(Debug, Clone)]
pub struct Rename {
    pub target: Target,
    /// Its number among the displays, for the title; 0 when unknown.
    pub number: u32,
    /// The name it shows now, which the box starts with.
    pub shown: String,
    /// As typed.
    pub text: String,
    /// Renaming: the buttons wait for it.
    pub busy: bool,
    /// The box has taken the keyboard once.
    focused: bool,
}

/// What a person did in the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameAction {
    Apply,
    Cancel,
}

impl Rename {
    pub fn new(target: Target, number: u32, shown: &str) -> Self {
        Self {
            target,
            number,
            shown: shown.to_string(),
            text: shown.to_string(),
            busy: false,
            focused: false,
        }
    }

    /// The name to give, spaces around it dropped: none for the display's
    /// own; `Err` for text that is no name.
    pub fn name(&self) -> Result<Option<String>, ()> {
        let text = self.text.trim();
        if text.is_empty() {
            Ok(None)
        } else if parsec_idd::valid_name(text) {
            Ok(Some(text.to_string()))
        } else {
            Err(())
        }
    }

    pub fn show(&mut self, ui: &mut Ui, actions: &mut Vec<RenameAction>) {
        let whole = Rect::from_min_size(Pos2::ZERO, SIZE);
        ui.painter().rect_filled(whole, 0.0, SCRIM);
        let number = match self.number {
            0 => "?".to_string(),
            number => number.to_string(),
        };
        let title = home::text(ui, t1("t_rename_title", number), 12.0, Color32::WHITE);
        ui.painter().galley(pos2(10.0, 10.0), title, Color32::WHITE);

        let id = ui.make_persistent_id("rename");
        let edit = TextEdit::singleline(&mut self.text)
            .id(id)
            .frame(egui::Frame::NONE)
            .align(Align2::CENTER_CENTER)
            .font(FontId::proportional(16.0))
            .text_color(Color32::WHITE)
            .char_limit(parsec_idd::MAX_NAME)
            .desired_width(FIELD.width() - 8.0)
            .interactive(!self.busy);
        let response = ui.put(FIELD.shrink2(vec2(4.0, 2.0)), edit);
        if !self.focused {
            response.request_focus();
            self.focused = true;
        }
        let border = if response.has_focus() {
            BOX_FOCUS
        } else if response.hovered() {
            BOX_HOVER
        } else {
            BOX
        };
        ui.painter()
            .rect_stroke(FIELD, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);

        // What a name may be and costs, or why this text is none.
        let valid = self.name().is_ok();
        let (words, color) = if valid {
            (t("t_rename_hint"), DIM)
        } else {
            (t("t_name_invalid"), WARN)
        };
        let words = ui
            .painter()
            .layout(words, FontId::proportional(12.0), color, WORDS_WIDTH);
        let at = pos2((SIZE.x - WORDS_WIDTH) / 2.0, FIELD.bottom() + 14.0);
        ui.painter().galley(at, words, color);

        let ready = valid && !self.busy;
        let apply = home::button(
            ui,
            Rect::from_min_max(pos2(655.0, 389.0), pos2(775.0, 425.0)),
            "rename-apply",
            ready,
        );
        label(ui, apply.rect, t("t_apply"), ready);
        let cancel = home::button(
            ui,
            Rect::from_min_max(pos2(525.0, 389.0), pos2(645.0, 425.0)),
            "rename-cancel",
            !self.busy,
        );
        label(ui, cancel.rect, t("t_cancel"), !self.busy);

        let (enter, escape) = ui.input(|input| {
            (
                input.key_pressed(Key::Enter),
                input.key_pressed(Key::Escape),
            )
        });
        if apply.clicked() || (enter && ready) {
            actions.push(RenameAction::Apply);
        } else if cancel.clicked() || (escape && !self.busy) {
            actions.push(RenameAction::Cancel);
        }
    }
}

fn label(ui: &Ui, rect: Rect, words: String, enabled: bool) {
    let color = if enabled {
        Color32::WHITE
    } else {
        Color32::WHITE.gamma_multiply(0.5)
    };
    let galley = home::text(ui, words, 14.0, color);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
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
        rename.text = text.to_string();
        rename
    }

    #[test]
    fn reads_the_box_as_a_name_or_the_displays_own() {
        assert_eq!(
            typed("OpenParsecVDA").text,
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

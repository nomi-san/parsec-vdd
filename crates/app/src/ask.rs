//! A box over the home page, as the settings page lies, that asks for a line
//! of words: what it starts with, and under it what it takes or why this
//! won't do.

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;
use egui::{
    Align2, Color32, FontId, Key, Pos2, Rect, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};

use crate::home::{self, BOX, BOX_FOCUS, BOX_HOVER, DIM, SCRIM, SIZE, WARN};
use crate::i18n::t;

/// The box, centered under the title's half of the page.
const FIELD: Rect = Rect::from_min_max(pos2(240.0, 150.0), pos2(560.0, 182.0));
/// The words under it, as wide as they wrap.
const WORDS_WIDTH: f32 = 480.0;

/// What is typed, while the box is open.
#[derive(Debug, Clone)]
pub struct Ask {
    pub text: String,
    /// The most characters it takes.
    limit: usize,
    /// Doing what was asked: the buttons wait for it.
    pub busy: bool,
    /// The box has taken the keyboard once.
    focused: bool,
    /// What it starts with is selected, so that typing replaces it.
    replace: bool,
}

/// What it says beside what is typed.
#[derive(Debug, Clone, Default)]
pub struct Words {
    pub title: String,
    /// What it takes.
    pub hint: String,
    /// Why what is typed won't do, in the hint's place.
    pub wrong: Option<String>,
}

/// What a person did in the box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskAction {
    Apply,
    Cancel,
}

impl Ask {
    pub fn new(text: &str, limit: usize, replace: bool) -> Self {
        Self {
            text: text.to_string(),
            limit,
            busy: false,
            focused: false,
            replace,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, words: Words, actions: &mut Vec<AskAction>) {
        let whole = Rect::from_min_size(Pos2::ZERO, SIZE);
        ui.painter().rect_filled(whole, 0.0, SCRIM);
        let title = home::text(ui, words.title, 12.0, Color32::WHITE);
        ui.painter().galley(pos2(10.0, 10.0), title, Color32::WHITE);

        let id = ui.make_persistent_id("ask");
        let edit = TextEdit::singleline(&mut self.text)
            .id(id)
            .frame(egui::Frame::NONE)
            .align(Align2::CENTER_CENTER)
            .font(FontId::proportional(16.0))
            .text_color(Color32::WHITE)
            .char_limit(self.limit)
            .desired_width(FIELD.width() - 8.0)
            .interactive(!self.busy);
        let response = ui.put(FIELD.shrink2(vec2(4.0, 2.0)), edit);
        // Enter, and a click beside the box, would take the keyboard from it.
        let free = ui.memory(|memory| memory.focused().is_none());
        if !self.focused || (free && !self.busy) {
            response.request_focus();
        }
        if !self.focused {
            self.focused = true;
            if self.replace {
                let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
                let end = CCursor::new(self.text.chars().count());
                let all = CCursorRange::two(CCursor::new(0), end);
                state.cursor.set_char_range(Some(all));
                state.store(ui.ctx(), id);
            }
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

        let valid = words.wrong.is_none();
        let (under, color) = match words.wrong {
            Some(wrong) => (wrong, WARN),
            None => (words.hint, DIM),
        };
        let under = ui
            .painter()
            .layout(under, FontId::proportional(12.0), color, WORDS_WIDTH);
        let at = pos2((SIZE.x - WORDS_WIDTH) / 2.0, FIELD.bottom() + 14.0);
        ui.painter().galley(at, under, color);

        let ready = valid && !self.busy;
        let apply = home::button(
            ui,
            Rect::from_min_max(pos2(655.0, 389.0), pos2(775.0, 425.0)),
            "ask-apply",
            ready,
        );
        home::label(ui, apply.rect, t("t_apply"), ready);
        let cancel = home::button(
            ui,
            Rect::from_min_max(pos2(525.0, 389.0), pos2(645.0, 425.0)),
            "ask-cancel",
            !self.busy,
        );
        home::label(ui, cancel.rect, t("t_cancel"), !self.busy);

        let (enter, escape) = ui.input(|input| {
            (
                input.key_pressed(Key::Enter),
                input.key_pressed(Key::Escape),
            )
        });
        if apply.clicked() || (enter && ready) {
            actions.push(AskAction::Apply);
        } else if cancel.clicked() || (escape && !self.busy) {
            actions.push(AskAction::Cancel);
        }
    }
}

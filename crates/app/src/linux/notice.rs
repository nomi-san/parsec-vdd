//! A message over the page, until the person has read it.

use egui::{Color32, FontId, Key, Pos2, Rect, Sense, Ui, pos2, vec2};

use crate::home::{self, SCRIM, SIZE};
use crate::i18n::t;

const WIDTH: f32 = 560.0;
/// Between the middles of two buttons.
const APART: f32 = 152.0;

/// What came of it, so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Unread,
    Read,
    /// The person took what it offered.
    Taken,
}

/// Draw it. `offer` is what there is to do about it, as a button says it.
pub fn show(ui: &mut Ui, words: &str, offer: Option<String>) -> Outcome {
    let whole = Rect::from_min_size(Pos2::ZERO, SIZE);
    // Nothing below it hears the pointer.
    ui.interact(
        whole,
        ui.make_persistent_id("notice"),
        Sense::click_and_drag(),
    );
    ui.painter().rect_filled(whole, 0.0, SCRIM);
    let words = ui.painter().layout(
        words.to_string(),
        FontId::proportional(14.0),
        Color32::WHITE,
        WIDTH,
    );
    let at = pos2(
        (SIZE.x - words.size().x) / 2.0,
        ((SIZE.y - words.size().y) / 2.0 - 30.0).max(40.0),
    );
    ui.painter().galley(at, words, Color32::WHITE);
    let button = |x: f32, id: &str, words: String| {
        let place = Rect::from_center_size(pos2(x, 340.0), vec2(136.0, 36.0));
        let button = home::button(ui, place, id, true);
        home::label(ui, button.rect, words, true);
        button.clicked()
    };
    let (enter, escape) = ui.input(|input| {
        (
            input.key_pressed(Key::Enter),
            input.key_pressed(Key::Escape),
        )
    });
    let middle = SIZE.x / 2.0;
    let (taken, read) = match offer {
        Some(offer) => (
            button(middle - APART / 2.0, "notice-offer", offer) || enter,
            button(middle + APART / 2.0, "notice-ok", t("t_cancel")) || escape,
        ),
        None => (
            false,
            button(middle, "notice-ok", t("t_ok")) || enter || escape,
        ),
    };
    match (taken, read) {
        (true, _) => Outcome::Taken,
        (_, true) => Outcome::Read,
        _ => Outcome::Unread,
    }
}

//! A message over the page, until the person has read it.

use egui::{Color32, FontId, Key, Pos2, Rect, Sense, Ui, pos2, vec2};

use crate::home::{self, SCRIM, SIZE};
use crate::i18n::t;

const WIDTH: f32 = 560.0;

/// Draw it: true once it's to go.
pub fn show(ui: &mut Ui, words: &str) -> bool {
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
    let place = Rect::from_center_size(pos2(SIZE.x / 2.0, 340.0), vec2(120.0, 36.0));
    let ok = home::button(ui, place, "notice-ok", true);
    home::label(ui, ok.rect, t("t_ok"), true);
    let read = ui.input(|input| input.key_pressed(Key::Enter) || input.key_pressed(Key::Escape));
    ok.clicked() || read
}

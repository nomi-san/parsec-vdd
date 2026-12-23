//! A menu drawn on the page, at the pointer. A Wayland window has no menu of
//! the desktop's to open, and none that passes its edges, so this one moves
//! to stay inside.

use egui::{
    Align2, Color32, FontId, Key, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use vdd_session::menu::Entry;

use crate::home::SIZE;

const ROW: f32 = 23.0;
const LINE: f32 = 9.0;
/// Between a menu's edge and its rows.
const PADDING: f32 = 5.0;
const SIDE: f32 = 4.0;
/// Where a row's words start, after the room for its tick, and what stays
/// free after them.
const WORDS: f32 = 24.0;
const AFTER: f32 = 22.0;
/// The narrowest menu.
const LEAST: f32 = 120.0;
/// What stays free between a menu and the window's edge.
const EDGE: f32 = 8.0;
const FONT: f32 = 12.5;

const FILL: Color32 = Color32::from_rgba_premultiplied(29, 29, 33, 248);
const BORDER: Color32 = Color32::from_rgba_premultiplied(0x33, 0x33, 0x33, 0x33);
const RULE: Color32 = Color32::from_rgba_premultiplied(0x22, 0x22, 0x22, 0x22);
const HOT: Color32 = Color32::from_rgb(0x2f, 0x6f, 0xb5);
const LIT: Color32 = Color32::from_rgb(0xee, 0xee, 0xee);
const GREY: Color32 = Color32::from_rgb(0x99, 0x99, 0x99);

#[derive(Debug)]
pub struct Popup<P> {
    entries: Vec<Entry<P>>,
    at: Pos2,
    /// What the pointer or the keyboard is on, menu by menu: the second is an
    /// entry of the menu beside the first.
    on: Vec<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome<P> {
    /// It stays open.
    Open,
    Closed,
    Picked(P),
}

/// A menu's place, and each entry's.
#[derive(Debug)]
struct Panel {
    rect: Rect,
    rows: Vec<Rect>,
}

impl<P: Clone> Popup<P> {
    pub fn new(entries: Vec<Entry<P>>, at: Pos2) -> Self {
        Self {
            entries,
            at,
            on: Vec::new(),
        }
    }

    /// Draw it over all that was drawn before, which hears nothing of the
    /// pointer meanwhile.
    pub fn show(&mut self, ui: &mut Ui) -> Outcome<P> {
        let whole = Rect::from_min_size(Pos2::ZERO, SIZE);
        ui.interact(
            whole,
            ui.make_persistent_id("popup"),
            Sense::click_and_drag(),
        );
        let width = |entries: &[Entry<P>]| {
            let words = entries.iter().map(|entry| {
                let words = words(entry).to_string();
                let galley =
                    ui.painter()
                        .layout_no_wrap(words, FontId::proportional(FONT), Color32::WHITE);
                galley.size().x
            });
            let widest = words.fold(0.0, f32::max);
            (widest + 2.0 * SIDE + WORDS + AFTER).max(LEAST).ceil()
        };
        let (at, moved, towards, pressed, released) = ui.input(|input| {
            let pointer = &input.pointer;
            let speed = pointer.velocity();
            (
                pointer.latest_pos(),
                pointer.delta() != egui::Vec2::ZERO,
                speed.x > speed.y.abs() / 2.0 && speed.x > 0.0,
                pointer.any_pressed(),
                pointer.any_released(),
            )
        });
        let panels = self.panels(&width);
        let under = at.map(|at| under(&panels, at));
        if moved && let Some(under) = under {
            self.hover(under, towards);
        }
        if let Some(outcome) = self.keys(ui) {
            return outcome;
        }
        match under {
            Some(None) if pressed => return Outcome::Closed,
            Some(Some((level, Some(row)))) if released => {
                if let Some(Entry::Pick {
                    pick,
                    enabled: true,
                    ..
                }) = self.menu(level).and_then(|menu| menu.get(row))
                {
                    return Outcome::Picked(pick.clone());
                }
            }
            _ => {}
        }
        for (level, panel) in self.panels(&width).iter().enumerate() {
            let on = self.on.get(level).copied();
            if let Some(entries) = self.menu(level) {
                draw(ui.painter(), panel, entries, on);
            }
        }
        Outcome::Open
    }

    /// The entries of the menu that many menus in.
    fn menu(&self, level: usize) -> Option<&[Entry<P>]> {
        let mut entries = self.entries.as_slice();
        for on in self.on.get(..level)? {
            entries = below(entries.get(*on)?)?;
        }
        Some(entries)
    }

    /// Every menu that is open, the first one first.
    fn panels(&self, width: &dyn Fn(&[Entry<P>]) -> f32) -> Vec<Panel> {
        let first = Panel::new(&self.entries, width(&self.entries), |size| {
            pos2(self.at.x.min(SIZE.x - EDGE - size.x), self.at.y)
        });
        let mut panels = vec![first];
        while let Some(entries) = self.menu(panels.len()) {
            let level = panels.len() - 1;
            let beside = &panels[level];
            let row = beside.rows[self.on[level]];
            let panel = Panel::new(entries, width(entries), |size| {
                let right = beside.rect.right() - 2.0;
                let x = if right + size.x > SIZE.x - EDGE {
                    beside.rect.left() + 2.0 - size.x
                } else {
                    right
                };
                pos2(x, row.top() - PADDING)
            });
            panels.push(panel);
        }
        panels
    }

    /// The pointer moved: over no menu, over one, or over an entry of one.
    fn hover(&mut self, under: Option<(usize, Option<usize>)>, towards: bool) {
        let level = under.map_or(0, |(level, _)| level);
        let row = under.and_then(|(_, row)| row);
        let row = row.filter(|row| {
            let menu = self.menu(level);
            menu.and_then(|menu| menu.get(*row)).is_some_and(live)
        });
        let Some(row) = row else {
            // What is open stays; only what could be picked is let go.
            let last = self.on.len().saturating_sub(1);
            if self.menu(self.on.len()).is_none() {
                self.on.truncate(last);
            }
            return;
        };
        if self.on.get(level) == Some(&row) {
            self.on.truncate(level + 1);
            return;
        }
        // On its way to the menu beside, the pointer crosses other entries.
        let beside = self.menu(level + 1).is_some();
        if beside && towards {
            return;
        }
        self.on.truncate(level);
        self.on.push(row);
    }

    fn keys(&mut self, ui: &Ui) -> Option<Outcome<P>> {
        let pressed = |key| ui.input(|input| input.key_pressed(key));
        if pressed(Key::Escape) {
            if self.on.len() < 2 {
                return Some(Outcome::Closed);
            }
            self.on.pop();
        }
        if pressed(Key::ArrowDown) {
            self.step(1);
        }
        if pressed(Key::ArrowUp) {
            self.step(-1);
        }
        if pressed(Key::ArrowLeft) && self.on.len() > 1 {
            self.on.pop();
        }
        let enter = pressed(Key::Enter) || pressed(Key::Space);
        if !enter && !pressed(Key::ArrowRight) {
            return None;
        }
        let level = self.on.len().checked_sub(1)?;
        match self.menu(level)?.get(self.on[level])? {
            Entry::Pick { pick, .. } if enter => Some(Outcome::Picked(pick.clone())),
            Entry::Below { entries, .. } => {
                let first = entries.iter().position(live)?;
                self.on.push(first);
                None
            }
            _ => None,
        }
    }

    /// Go to the next entry that can be picked or opened, or the one before.
    fn step(&mut self, by: isize) {
        let level = self.on.len().saturating_sub(1);
        let Some(menu) = self.menu(level) else {
            return;
        };
        let count = menu.len().cast_signed();
        let from = match self.on.get(level) {
            Some(on) => on.cast_signed(),
            None if by > 0 => -1,
            None => count,
        };
        let next = (1..=count)
            .map(|far| (from + by * far).rem_euclid(count).cast_unsigned())
            .find(|row| menu.get(*row).is_some_and(live));
        if let Some(next) = next {
            self.on.truncate(level);
            self.on.push(next);
        }
    }
}

impl Panel {
    /// A menu this wide, its corner where `place` puts one of its size, but
    /// for what keeps it inside the window.
    fn new<P>(entries: &[Entry<P>], width: f32, place: impl FnOnce(egui::Vec2) -> Pos2) -> Self {
        let height = |entry: &Entry<P>| match entry {
            Entry::Line => LINE,
            _ => ROW,
        };
        let tall = entries.iter().map(height).sum::<f32>() + 2.0 * PADDING;
        let size = vec2(width, tall);
        let at = place(size);
        let at = pos2(at.x.max(EDGE), at.y.min(SIZE.y - EDGE - tall).max(EDGE));
        let mut top = at.y + PADDING;
        let rows = entries
            .iter()
            .map(|entry| {
                let row = Rect::from_min_size(
                    pos2(at.x + SIDE, top),
                    vec2(width - 2.0 * SIDE, height(entry)),
                );
                top = row.bottom();
                row
            })
            .collect();
        Self {
            rect: Rect::from_min_size(at, size),
            rows,
        }
    }
}

/// The menu at a place, by how many menus in it is, and the entry: the last
/// one opened lies on top.
fn under(panels: &[Panel], at: Pos2) -> Option<(usize, Option<usize>)> {
    let (level, panel) = panels
        .iter()
        .enumerate()
        .rev()
        .find(|(_, panel)| panel.rect.contains(at))?;
    Some((level, panel.rows.iter().position(|row| row.contains(at))))
}

fn below<P>(entry: &Entry<P>) -> Option<&[Entry<P>]> {
    match entry {
        Entry::Below {
            entries,
            enabled: true,
            ..
        } => Some(entries),
        _ => None,
    }
}

/// Something to pick, or a menu to open.
fn live<P>(entry: &Entry<P>) -> bool {
    matches!(
        entry,
        Entry::Pick { enabled: true, .. } | Entry::Below { enabled: true, .. }
    )
}

fn words<P>(entry: &Entry<P>) -> &str {
    match entry {
        Entry::Line => "",
        Entry::Title(words) | Entry::Pick { words, .. } | Entry::Below { words, .. } => words,
    }
}

fn draw<P>(painter: &Painter, panel: &Panel, entries: &[Entry<P>], on: Option<usize>) {
    for grow in [5.0, 3.0, 1.0] {
        let shadow = panel.rect.expand(grow).translate(vec2(0.0, 2.0));
        painter.rect_filled(shadow, 9.0, Color32::from_black_alpha(28));
    }
    let border = Stroke::new(1.0, BORDER);
    painter.rect(panel.rect, 6.0, FILL, border, StrokeKind::Inside);
    for (at, (entry, row)) in entries.iter().zip(&panel.rows).enumerate() {
        if matches!(entry, Entry::Line) {
            let rule = row.x_range().shrink(SIDE);
            painter.hline(rule, row.center().y, Stroke::new(1.0, RULE));
            continue;
        }
        let live = live(entry);
        if live && on == Some(at) {
            painter.rect_filled(*row, 4.0, HOT);
        }
        let color = if live { LIT } else { GREY };
        painter.text(
            pos2(row.left() + WORDS, row.center().y),
            Align2::LEFT_CENTER,
            words(entry),
            FontId::proportional(FONT),
            color,
        );
        match entry {
            Entry::Pick {
                ticked: Some(true), ..
            } => {
                let middle = pos2(row.left() + WORDS / 2.0, row.center().y);
                let tick = [vec2(-4.0, 0.0), vec2(-1.0, 3.0), vec2(4.5, -3.5)];
                let tick = tick.map(|part| middle + part).to_vec();
                painter.add(Shape::line(tick, Stroke::new(1.6, color)));
            }
            Entry::Below { .. } => {
                let middle = pos2(row.right() - 10.0, row.center().y);
                let arrow = [vec2(-2.0, -3.5), vec2(1.5, 0.0), vec2(-2.0, 3.5)];
                let arrow = arrow.map(|part| middle + part).to_vec();
                painter.add(Shape::line(arrow, Stroke::new(1.4, color)));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Vec<Entry<u8>> {
        let sizes = (10..23)
            .map(|size| Entry::pick(size.to_string(), size))
            .collect();
        vec![
            Entry::title("ParsecDisplay 1"),
            Entry::Line,
            Entry::below("Resolution", sizes),
            Entry::below("Refresh rate", vec![Entry::pick("60 Hz", 1)]),
            Entry::pick("Primary", 2).enabled(false),
            Entry::pick("Remove", 3),
        ]
    }

    fn wide(entries: &[Entry<u8>]) -> f32 {
        if entries.len() == 6 { 200.0 } else { 130.0 }
    }

    #[test]
    fn stays_inside_the_window_wherever_it_opens() {
        let window = Rect::from_min_size(Pos2::ZERO, SIZE).shrink(EDGE - 0.1);
        for at in [pos2(0.0, 0.0), pos2(300.0, 210.0), pos2(799.0, 449.0)] {
            let mut popup = Popup::new(menu(), at);
            popup.on = vec![2];
            let panels = popup.panels(&wide);
            assert_eq!(panels.len(), 2, "the menu beside is open");
            for panel in &panels {
                assert!(window.contains_rect(panel.rect), "{at:?}: {:?}", panel.rect);
                assert_eq!(
                    panel.rows.last().unwrap().bottom(),
                    panel.rect.bottom() - 5.0
                );
            }
            let (first, beside) = (panels[0].rect, panels[1].rect);
            assert!(first.intersect(beside).width() <= 2.0, "side by side");
            assert_eq!(beside.left() < first.left(), at.x > 700.0);
        }
        // Where there's room, it opens at the pointer, and beside the entry.
        let mut popup = Popup::new(menu(), pos2(300.0, 60.0));
        popup.on = vec![3];
        let panels = popup.panels(&wide);
        assert_eq!(panels[0].rect.min, pos2(300.0, 60.0));
        assert_eq!(panels[1].rows[0].top(), panels[0].rows[3].top());
    }

    #[test]
    fn follows_the_pointer() {
        let mut popup = Popup::new(menu(), pos2(300.0, 60.0));
        popup.hover(Some((0, Some(0))), false);
        assert_eq!(popup.on, [0; 0], "a title is nothing to be on");
        popup.hover(Some((0, Some(2))), false);
        assert_eq!(popup.on, [2]);
        // Into the menu beside, over another entry on the way.
        popup.hover(Some((0, Some(3))), true);
        assert_eq!(popup.on, [2], "on its way");
        popup.hover(Some((1, Some(4))), true);
        assert_eq!(popup.on, [2, 4]);
        popup.hover(None, false);
        assert_eq!(popup.on, [2], "the menu beside stays open");
        popup.hover(Some((0, Some(3))), false);
        assert_eq!(popup.on, [3]);
        popup.hover(Some((0, Some(5))), false);
        assert_eq!(popup.on, [5]);
        assert_eq!(popup.panels(&wide).len(), 1);
        popup.hover(Some((0, Some(4))), false);
        assert_eq!(popup.on, [0; 0], "greyed out");
    }

    #[test]
    fn finds_what_is_under_the_pointer() {
        let mut popup = Popup::new(menu(), pos2(300.0, 60.0));
        popup.on = vec![2];
        let panels = popup.panels(&wide);
        let center = |level: usize, row: usize| panels[level].rows[row].center();
        assert_eq!(under(&panels, center(0, 5)), Some((0, Some(5))));
        assert_eq!(under(&panels, center(1, 12)), Some((1, Some(12))));
        let padding = panels[0].rect.min + vec2(10.0, 1.0);
        assert_eq!(under(&panels, padding), Some((0, None)));
        assert_eq!(under(&panels, pos2(10.0, 10.0)), None);
    }

    #[test]
    fn steps_over_what_cannot_be_picked() {
        let mut popup = Popup::new(menu(), pos2(0.0, 0.0));
        let mut steps = |by, expected: usize| {
            popup.step(by);
            assert_eq!(popup.on, [expected]);
        };
        steps(1, 2);
        steps(1, 3);
        steps(1, 5);
        steps(1, 2);
        steps(-1, 5);
        popup.on = vec![3, 0];
        popup.step(1);
        assert_eq!(popup.on, [3, 0], "the one there is");
    }
}

//! The window's page, as v1 drew it: the background, a tile for each
//! display, the driver and repository links, and the buttons, each where
//! v1's 800 x 450 layout put it.

use std::borrow::Cow;
use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, CursorIcon, FontFamily, FontId, Galley, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, TextureId, Ui, Vec2, pos2, vec2,
};
#[cfg(windows)]
use vdd_core::DriverKind;
use vdd_core::VirtualDisplay;

use crate::assets::Textures;
#[cfg(windows)]
use crate::drivers::Adding;
use crate::i18n::t;

/// The window's size, in v1's units.
pub const SIZE: Vec2 = vec2(800.0, 450.0);

/// A tile's box, its border 4 inside it.
const TILE: Vec2 = vec2(180.0, 110.0);
/// Where tiles wrap: v1's panel, 20 from each side and 52 from the bottom.
const TILES: Rect = Rect::from_min_max(pos2(20.0, 0.0), pos2(780.0, 398.0));
/// On a tile's top line: after the driver's name, a space's width at 12;
/// before the marks on the right, at least this much.
const NAME_GAP: f32 = 3.3;
const MARK_GAP: f32 = 6.0;
const CLOSE: Rect = Rect::from_min_max(pos2(752.0, 0.0), pos2(800.0, 30.0));
/// The buttons' row, 25 from the right and the bottom.
const BUTTONS_TOP: f32 = 389.0;
const BUTTONS_BOTTOM: f32 = 425.0;
/// The links' column, 25 from the left and 20 from the bottom.
const LINKS_LEFT: f32 = 25.0;
const LINKS_BOTTOM: f32 = 430.0;
/// WPF's label padding, around each link's text.
const PADDING: f32 = 5.0;

/// The TV's screen in the background picture: the empty page's hint is on it.
const TV: Rect = Rect::from_min_max(pos2(300.0, 147.0), pos2(500.0, 253.0));

/// A whole texture.
pub const WHOLE: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
const LINK_HOVER: Color32 = Color32::from_rgb(0x66, 0xb3, 0xff);
/// v1's `#C222`, over the home page, for what lies on it.
pub const SCRIM: Color32 = Color32::from_rgba_premultiplied(27, 27, 27, 204);
/// WPF's text box border, and under the pointer, and with the keyboard.
pub const BOX: Color32 = Color32::from_rgb(0xab, 0xad, 0xb3);
pub const BOX_HOVER: Color32 = Color32::from_rgb(0x7e, 0xb4, 0xea);
pub const BOX_FOCUS: Color32 = Color32::from_rgb(0x56, 0x9d, 0xe5);
pub const DIM: Color32 = Color32::from_rgb(0xaa, 0xaa, 0xaa);
/// Why something won't do: amber, on the dark scrim.
pub const WARN: Color32 = Color32::from_rgb(0xff, 0xc0, 0x60);
const HINT: Color32 = Color32::from_rgb(0xaa, 0xaa, 0xaa);

pub const SEMIBOLD: &str = "semibold";

/// White at one of WPF's 4-bit alphas: `#AFFF` is `white(0xA)`.
const fn white(alpha: u8) -> Color32 {
    let a = alpha * 0x11;
    Color32::from_rgba_premultiplied(a, a, a, a)
}

/// The add button, by what adding a display comes to now. Words are the keys
/// of [`t`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Adder {
    pub words: &'static str,
    /// What a click asks for; none while it's greyed out.
    pub action: Option<Action>,
    /// Why it's greyed out.
    pub why_not: Option<&'static str>,
    /// What the page says while it has no display: what stands between a
    /// person and a first one.
    pub hint: Cow<'static, str>,
}

/// What the page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Model {
    /// Every driver's displays, by their number.
    pub displays: Vec<VirtualDisplay>,
    /// How large each shows text and windows, in percent, in the same order:
    /// 100 as it is, or where that isn't known.
    pub scales: Vec<u32>,
    /// This session isn't the one on the PC's screens, as over Remote Desktop:
    /// it doesn't see how the displays are there.
    pub elsewhere: bool,
    /// The preferred driver and its version, as v1's label read.
    pub label: String,
    /// Adding on the driver new displays go on.
    pub adder: Adder,
    /// The desktop has no settings for its displays, so there's no button.
    pub no_settings: bool,
    /// The add button's menu: each installed driver, and ours to install when
    /// it's missing, the driver new displays go on first.
    #[cfg(windows)]
    pub adders: Vec<(DriverKind, Adding)>,
}

#[cfg(windows)]
impl Model {
    /// The installed drivers, each with a settings page.
    pub fn installed(&self) -> Vec<DriverKind> {
        DriverKind::ALL
            .into_iter()
            .filter(|kind| {
                self.adders
                    .iter()
                    .any(|(adder, adding)| adder == kind && *adding != Adding::Install)
            })
            .collect()
    }
}

/// What a person did on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Close,
    /// Pressed on the background: the window follows the pointer.
    Drag,
    /// A tile, by its place in the model.
    Tile(usize),
    DriverInfo,
    Repository,
    DisplaySettings,
    Sync,
    /// The settings page.
    #[cfg(windows)]
    Custom,
    Add,
    /// The add button where our driver is missing or older than the app:
    /// install it.
    #[cfg(windows)]
    InstallDriver,
    /// The add button where Parsec VDD has no service and the app can install
    /// it.
    #[cfg(windows)]
    InstallService,
    /// The add button's menu of every installed driver.
    #[cfg(windows)]
    AddMenu,
    /// Shift and an arrow: the window goes to the next screen, or the one before.
    #[cfg(windows)]
    Screen {
        forward: bool,
    },
}

/// The home page. `covered`, the settings page lies over it, as v1's did:
/// the tiles and buttons go, and the links only show through.
pub fn show(
    ui: &mut Ui,
    textures: &Textures,
    model: &Model,
    covered: bool,
    actions: &mut Vec<Action>,
) {
    let whole = Rect::from_min_size(Pos2::ZERO, SIZE);
    // First, so everything after it is on top for the pointer.
    let background = ui.interact(whole, ui.make_persistent_id("background"), Sense::drag());
    if background.drag_started() {
        actions.push(Action::Drag);
    }
    ui.painter()
        .image(textures.background.id(), whole, WHOLE, Color32::WHITE);

    if model.displays.is_empty() {
        let words = t(&model.adder.hint);
        let hint = text(ui, words.as_str(), 16.0, HINT);
        if hint.size().x <= TV.width() {
            // v1's label: 183 from the top, plus its padding.
            let at = pos2((SIZE.x - hint.size().x) / 2.0, 183.0 + PADDING);
            ui.painter().galley(at, hint, HINT);
        } else {
            let hint = on_the_tv(ui, &words);
            let at = pos2(TV.center().x, TV.center().y - hint.size().y / 2.0);
            ui.painter().galley(at, hint, HINT);
        }
    }
    if covered {
        links(ui, textures, model, false, actions);
        return;
    }
    let named = model
        .displays
        .iter()
        .any(|display| display.driver != model.displays[0].driver);
    for (at, (display, rect)) in model
        .displays
        .iter()
        .zip(tile_rects(model.displays.len()))
        .enumerate()
    {
        let missing = if model.elsewhere {
            "[other session]"
        } else {
            "[offline]"
        };
        let scale = model.scales.get(at).copied().unwrap_or(100);
        let bottom = bottom_line(display, scale, missing);
        let mut response = tile(ui, rect, display, bottom, named, at);
        // The name its monitor shows other programs, where the driver says.
        if let Some(name) = &display.monitor_name {
            response = response.on_hover_text(name);
        }
        if response.clicked() || response.secondary_clicked() {
            actions.push(Action::Tile(at));
        }
    }

    links(ui, textures, model, true, actions);
    buttons(ui, textures, model, actions);
}

/// The close mark, top right, over everything; and Shift with an arrow.
pub fn close(ui: &mut Ui, actions: &mut Vec<Action>) {
    let close = ui.interact(
        CLOSE,
        ui.make_persistent_id("close"),
        Sense::click_and_drag(),
    );
    let fill = if close.is_pointer_button_down_on() {
        white(8)
    } else if close.hovered() {
        white(4)
    } else {
        Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(CLOSE, 0.0, fill);
    // v1's mark, a glyph 12 wide and 11 high, drawn as two strokes.
    let (center, reach) = (pos2(775.75, 16.5), vec2(5.5, 5.0));
    let stroke = Stroke::new(1.2, Color32::WHITE);
    painter.line_segment([center - reach, center + reach], stroke);
    let flipped = vec2(reach.x, -reach.y);
    painter.line_segment([center - flipped, center + flipped], stroke);
    if close.clicked() {
        actions.push(Action::Close);
    }
    // Where a window can choose its place.
    #[cfg(windows)]
    next_screen(ui, actions);
}

#[cfg(windows)]
fn next_screen(ui: &Ui, actions: &mut Vec<Action>) {
    let screen = ui.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                modifiers,
                ..
            } if modifiers.shift => match key {
                egui::Key::ArrowLeft => Some(false),
                egui::Key::ArrowRight => Some(true),
                _ => None,
            },
            _ => None,
        })
    });
    if let Some(forward) = screen {
        actions.push(Action::Screen { forward });
    }
}

/// Where each of `count` tiles sits, as WPF's wrap panel put them: rows of
/// as many as fit, the block centered, each row filled from its left.
pub fn tile_rects(count: usize) -> Vec<Rect> {
    let per_row = ((TILES.width() / TILE.x) as usize).max(1);
    let columns = count.min(per_row);
    let rows = count.div_ceil(per_row);
    let left = TILES.left() + (TILES.width() - columns as f32 * TILE.x) / 2.0;
    let top = (TILES.top() + (TILES.height() - rows as f32 * TILE.y) / 2.0).max(TILES.top());
    (0..count)
        .map(|at| {
            let (row, column) = (at / per_row, at % per_row);
            Rect::from_min_size(
                pos2(left + column as f32 * TILE.x, top + row as f32 * TILE.y),
                TILE,
            )
        })
        .collect()
}

/// What a tile says at its bottom: the display's mode, and its scale where it
/// isn't 100%; `missing` for one this desktop doesn't show.
fn bottom_line(display: &VirtualDisplay, scale: u32, missing: &str) -> String {
    match (display.active, display.mode) {
        (true, Some(mode)) if scale != 100 => format!("{mode}, {scale}%"),
        (true, Some(mode)) => mode.to_string(),
        (true, None) => String::new(),
        (false, _) => missing.to_string(),
    }
}

fn tile(
    ui: &Ui,
    rect: Rect,
    display: &VirtualDisplay,
    bottom: String,
    named: bool,
    at: usize,
) -> Response {
    // Clicks, and drags too: a press on a tile is the tile's, as v1's took
    // the mouse; else egui hands its drag to the background below, and the
    // window starts moving.
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("tile", at)),
        Sense::click_and_drag(),
    );
    let painter = ui.painter();
    let border = rect.shrink(4.0);
    let (fill, stroke) = if response.hovered() {
        (white(3), white(0xA))
    } else {
        (white(1), white(8))
    };
    painter.rect(
        border,
        8.0,
        fill,
        Stroke::new(2.0, stroke),
        StrokeKind::Inside,
    );
    let inner = border.shrink(2.0);

    let number = match display.number {
        0 => "?".to_string(),
        number => number.to_string(),
    };
    let number = galley(
        ui,
        number,
        FontId::new(24.0, FontFamily::Name(SEMIBOLD.into())),
        Color32::WHITE,
    );
    // Centered above v1's bottom margin of 5; egui's line box sits half a
    // pixel lower than WPF's for this face.
    let center = pos2(
        inner.center().x,
        (inner.top() + inner.bottom() - 5.0) / 2.0 - 0.5,
    );
    painter.galley(center - number.size() / 2.0, number, Color32::WHITE);

    let bottom = text(ui, bottom, 12.0, Color32::WHITE);
    let at = pos2(
        inner.center().x - bottom.size().x / 2.0,
        inner.bottom() - 8.0 - bottom.size().y,
    );
    painter.galley(at, bottom, Color32::WHITE);

    // Top right: [P] on the primary display, then [HDR] when HDR is on.
    let marks: Vec<&str> = [
        display.primary.then_some("[P]"),
        (display.hdr == Some(true)).then_some("[HDR]"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut marks_left = inner.right() - 8.0;
    if !marks.is_empty() {
        let marks = text(ui, marks.join(" "), 12.0, Color32::WHITE);
        marks_left -= marks.size().x;
        painter.galley(pos2(marks_left, inner.top() + 4.0), marks, Color32::WHITE);
    }

    // Top left: the driver when both drivers' tiles show, then how far the
    // display is turned. The driver's name takes what room the marks leave,
    // cut short with an ellipsis when it doesn't fit.
    let mut corner = pos2(inner.left() + 8.0, inner.top() + 4.0);
    let degrees = display.orientation.degrees();
    let turned = (degrees != 0).then(|| text(ui, degrees.to_string(), 12.0, Color32::WHITE));
    if named {
        // The degree sign's ring reaches 4 px past the digits.
        let turned_width = turned.as_ref().map_or(0.0, |turned| turned.size().x + 4.0);
        let room = marks_left - MARK_GAP - turned_width - corner.x - NAME_GAP;
        let name = text_within(ui, display.driver.name(), 12.0, Color32::WHITE, room);
        let width = name.size().x;
        painter.galley(corner, name, Color32::WHITE);
        corner.x += width + NAME_GAP;
    }
    if let Some(turned) = turned {
        let right = corner.x + turned.size().x;
        painter.galley(corner, turned, Color32::WHITE);
        // The degree sign, drawn: a small ring by the digits' tops.
        painter.circle_stroke(
            pos2(right + 2.4, corner.y + 6.2),
            1.6,
            Stroke::new(1.0, Color32::WHITE),
        );
    }
    response
}

/// The driver's label and the repository's, bottom left, each after its icon.
fn links(ui: &Ui, textures: &Textures, model: &Model, live: bool, actions: &mut Vec<Action>) {
    let rows = [
        (
            model.label.clone(),
            textures.icon.id(),
            vec2(18.0, 18.0),
            Action::DriverInfo,
        ),
        (
            "@github/parsec-vdd".to_string(),
            textures.github.id(),
            vec2(20.0, 20.0),
            Action::Repository,
        ),
    ];
    let galleys: Vec<_> = rows
        .iter()
        .map(|(label, ..)| text(ui, label.clone(), 14.0, Color32::WHITE))
        .collect();
    let heights: Vec<f32> = galleys
        .iter()
        .map(|galley| galley.size().y + 2.0 * PADDING)
        .collect();
    let mut top = LINKS_BOTTOM - heights.iter().sum::<f32>();
    for ((label, icon, icon_size, action), (galley, height)) in
        rows.into_iter().zip(galleys.into_iter().zip(heights))
    {
        let row = Rect::from_min_max(pos2(LINKS_LEFT, top), pos2(SIZE.x, top + height));
        top += height;
        // The icon's 20 wide box, the image centered in it.
        let icon_rect = Rect::from_center_size(pos2(LINKS_LEFT + 10.0, row.center().y), icon_size);
        ui.painter().image(icon, icon_rect, WHOLE, Color32::WHITE);
        let text_left = LINKS_LEFT + 20.0 + 5.0;
        let area = Rect::from_min_size(
            pos2(text_left, row.top()),
            vec2(galley.size().x + 2.0 * PADDING, height),
        );
        let sense = if live {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let mut response =
            ui.interact(area, ui.make_persistent_id(("link", label.as_str())), sense);
        if live {
            response = response.on_hover_cursor(CursorIcon::PointingHand);
        }
        let color = if live && response.hovered() {
            LINK_HOVER
        } else {
            Color32::WHITE
        };
        ui.painter().galley_with_override_text_color(
            pos2(text_left + PADDING, row.top() + PADDING),
            galley,
            color,
        );
        if response.clicked() {
            actions.push(action);
        }
    }
}

/// The buttons, bottom right: display settings, sync, custom and add.
fn buttons(ui: &Ui, textures: &Textures, model: &Model, actions: &mut Vec<Action>) {
    let place = |left: f32, width: f32| {
        Rect::from_min_max(pos2(left, BUTTONS_TOP), pos2(left + width, BUTTONS_BOTTOM))
    };
    // Without the settings page, the two beside its button move up to the add
    // button.
    let left = if cfg!(windows) { 426.0 } else { 551.0 };
    if !model.no_settings {
        let settings = button(ui, place(left, 42.0), "settings", true);
        picture(ui, settings.rect, textures.settings.id(), true);
        if settings.clicked() {
            actions.push(Action::DisplaySettings);
        }
    }
    let sync = button(ui, place(left + 52.0, 42.0), "sync", true);
    picture(ui, sync.rect, textures.sync.id(), true);
    if sync.clicked() {
        actions.push(Action::Sync);
    }
    #[cfg(windows)]
    {
        let custom = button(ui, place(530.0, 100.0), "custom", true);
        label(ui, custom.rect, t("t_custom"), true);
        if custom.clicked() {
            actions.push(Action::Custom);
        }
    }
    // Greyed out where a display added would not last, or while the driver is
    // being installed, with the reason; and still hearing the right click:
    // another driver may take one.
    let adder = &model.adder;
    let ready = adder.action.is_some();
    let mut add = button_sensing(
        ui,
        place(655.0, 120.0),
        "add",
        ready,
        Sense::click_and_drag(),
    );
    label(ui, add.rect, t(adder.words), ready);
    if let Some(why_not) = adder.why_not {
        add = add.on_hover_text(t(why_not));
    }
    if add.clicked() {
        actions.extend(adder.action);
    }
    #[cfg(windows)]
    if add.secondary_clicked() && model.adders.len() > 1 {
        actions.push(Action::AddMenu);
    }
}

/// v1's button: a faint fill that brightens under the pointer and more when
/// pressed, and half opacity when it's off.
/// It takes drags as well as clicks, so a press on it never moves the window.
pub fn button(ui: &Ui, rect: Rect, id: &str, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    button_sensing(ui, rect, id, enabled, sense)
}

/// The button with its look and what it hears told apart: one that looks off
/// may still hear a click.
fn button_sensing(ui: &Ui, rect: Rect, id: &str, enabled: bool, sense: Sense) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(("button", id)), sense);
    let fill = if !enabled {
        white(1)
    } else if response.is_pointer_button_down_on() {
        white(4)
    } else if response.hovered() {
        white(2)
    } else {
        white(1)
    };
    let opacity = if enabled { 1.0 } else { 0.5 };
    ui.painter().rect(
        rect,
        4.0,
        fill.gamma_multiply(opacity),
        Stroke::new(1.0, white(6).gamma_multiply(opacity)),
        StrokeKind::Inside,
    );
    response
}

fn picture(ui: &Ui, rect: Rect, texture: TextureId, enabled: bool) {
    let tint = if enabled {
        Color32::WHITE
    } else {
        Color32::WHITE.gamma_multiply(0.5)
    };
    let at = Rect::from_center_size(rect.center(), vec2(24.0, 24.0));
    ui.painter().image(texture, at, WHOLE, tint);
}

/// A button's words, in its middle.
pub fn label(ui: &Ui, rect: Rect, words: String, enabled: bool) {
    let color = if enabled {
        Color32::WHITE
    } else {
        Color32::WHITE.gamma_multiply(0.5)
    };
    let galley = text(ui, words, 14.0, color);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
}

pub fn text(ui: &Ui, words: impl Into<String>, size: f32, color: Color32) -> Arc<Galley> {
    galley(ui, words.into(), FontId::proportional(size), color)
}

fn galley(ui: &Ui, words: String, font: FontId, color: Color32) -> Arc<Galley> {
    ui.painter().layout_no_wrap(words, font, color)
}

/// A hint of more than a line, wrapped on the TV's screen and as large as it
/// fits there.
fn on_the_tv(ui: &Ui, words: &str) -> Arc<Galley> {
    let room = TV.shrink2(vec2(8.0, 4.0));
    let wrapped = |size: f32| {
        let font = FontId::proportional(size);
        let mut job = LayoutJob::simple(words.into(), font, HINT, room.width());
        job.halign = Align::Center;
        ui.painter().layout_job(job)
    };
    let mut sizes = [16.0, 14.0, 12.0].into_iter().map(wrapped);
    let fits = sizes.find(|hint| hint.size().y <= room.height());
    fits.unwrap_or_else(|| wrapped(10.0))
}

/// Text on one line, cut short with an ellipsis where it runs past `width`.
fn text_within(ui: &Ui, words: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(words.into(), FontId::proportional(size), color);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_tiles_out_as_wpf_did() {
        // One tile: centered both ways in v1's panel.
        let one = tile_rects(1);
        assert_eq!(one[0].min, pos2(310.0, 144.0));
        // Four fill a row; a fifth starts the next row at the block's left.
        let five = tile_rects(5);
        assert_eq!(five[0].min, pos2(40.0, 89.0));
        assert_eq!(five[3].min, pos2(580.0, 89.0));
        assert_eq!(five[4].min, pos2(40.0, 199.0));
        // Rows that don't fit start at the panel's top.
        assert_eq!(tile_rects(16)[0].min.y, 0.0);
        assert!(tile_rects(0).is_empty());
    }

    #[test]
    fn says_a_displays_mode_scale_or_why_neither() {
        let mut display = VirtualDisplay {
            driver: vdd_core::DriverKind::ALL[0],
            index: 0,
            device_name: String::new(),
            number: 1,
            monitor_id: String::new(),
            active: true,
            primary: false,
            mode: Some(vdd_core::Mode {
                width: 3840,
                height: 2160,
                hz: 144,
            }),
            orientation: Default::default(),
            hdr: None,
            restore: None,
            monitor_name: None,
        };
        let line = |display: &VirtualDisplay, scale| bottom_line(display, scale, "[offline]");
        assert_eq!(line(&display, 100), "3840 x 2160 @ 144 Hz");
        assert_eq!(line(&display, 150), "3840 x 2160 @ 144 Hz, 150%");
        // Off, whatever mode its driver holds for it.
        display.active = false;
        assert_eq!(line(&display, 150), "[offline]");
    }

    #[test]
    fn reads_wpf_colors() {
        assert_eq!(white(0xA), Color32::from_white_alpha(0xAA));
        assert_eq!(white(1), Color32::from_white_alpha(0x11));
    }
}

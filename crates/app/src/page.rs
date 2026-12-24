//! The settings page, over the home page as v1's custom page was: Parsec
//! VDD's five custom modes and parent GPU, laid out as v1's, and parsec-idd's
//! custom modes, GPU, EDID and who may read its frames, each on its tab when
//! both drivers are installed.

use egui::{
    Align2, Color32, CursorIcon, FontFamily, FontId, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, TextEdit, Ui, pos2, vec2,
};
use parsec_idd::{GpuName, GpuSetting};
use vdd_core::parsec::{self, CustomMode};
use vdd_core::{DriverKind, Mode};

use crate::assets::Textures;
use crate::home::{self, BOX, BOX_FOCUS, BOX_HOVER, DIM, SCRIM, SIZE};
use crate::i18n::t;

/// A combo box's fill, dark and nearly opaque: the home page's links lie
/// under the parent GPU's, as under v1's.
const COMBO_FILL: Color32 = Color32::from_rgba_premultiplied(27, 27, 27, 235);
const COMBO_HOVER: Color32 = Color32::from_rgba_premultiplied(44, 44, 44, 235);
const LABEL: Color32 = Color32::from_rgb(0xdd, 0xdd, 0xdd);

/// A slot row as v1 laid it out: the label, width, `x`, height, `@`, rate
/// and `Hz`, by their left edges from the row's.
const ROW_WIDTH: f32 = 334.0;
const ROW_PITCH: f32 = 31.0;
const BOX_HEIGHT: f32 = 26.0;
/// The digits a field takes.
const DIGITS: usize = 5;
/// How far a check box's words are from its left edge.
const CHECK_WORDS: f32 = 19.0;

/// A slot's three fields, as typed.
pub type Slot = [String; 3];

/// Parsec VDD's settings, as v1's page held them.
#[derive(Debug, Clone)]
pub struct ParsecForm {
    slots: [Slot; parsec::MAX_CUSTOM_MODES],
    /// The parent GPU's vendor; none for Auto.
    pub parent: Option<u32>,
    saved_modes: Vec<CustomMode>,
    saved_parent: Option<u32>,
}

impl ParsecForm {
    pub fn load() -> Self {
        let saved_modes = parsec::custom_modes();
        let saved_parent = parsec::parent_gpu_vendor();
        Self {
            slots: Self::slots_of(&saved_modes),
            parent: saved_parent,
            saved_modes,
            saved_parent,
        }
    }

    /// The slots as they show these modes.
    fn slots_of(modes: &[CustomMode]) -> [Slot; parsec::MAX_CUSTOM_MODES] {
        let mut slots: [Slot; parsec::MAX_CUSTOM_MODES] = Default::default();
        for (slot, mode) in slots.iter_mut().zip(modes) {
            *slot = [
                mode.width.to_string(),
                mode.height.to_string(),
                mode.hz.to_string(),
            ];
        }
        slots
    }

    /// The words for `vdd` that save what changed; none when nothing did.
    /// An error names the slot, from 1, that holds a mode out of bounds. **The
    /// slots are judged only once somebody changed one**: whatever was saved
    /// there before, both drivers' settings are applied with one button.
    pub fn changes(&self) -> Result<Option<Vec<String>>, usize> {
        let modes: Vec<CustomMode> = if self.slots == Self::slots_of(&self.saved_modes) {
            self.saved_modes.clone()
        } else {
            slot_modes(&self.slots)?
                .into_iter()
                .map(|mode| CustomMode {
                    width: mode.width,
                    height: mode.height,
                    hz: mode.hz,
                })
                .collect()
        };
        let mut words = vec!["custom".to_string()];
        if modes != self.saved_modes {
            if modes.is_empty() {
                words.push("clear".into());
            }
            words.extend(
                modes
                    .iter()
                    .map(|mode| format!("{}x{}@{}", mode.width, mode.height, mode.hz)),
            );
        }
        if self.parent != self.saved_parent {
            words.push("--parent".into());
            words.push(parent_word(self.parent).into());
        }
        Ok((words.len() > 1).then_some(words))
    }
}

/// parsec-idd's settings.
#[derive(Debug, Clone)]
pub struct IddForm {
    slots: [Slot; parsec_idd::MAX_CUSTOM_MODES],
    pub gpu: GpuSetting,
    pub gpus: Vec<GpuName>,
    /// A dumped EDID; the driver's own when none.
    pub edid: Option<Vec<u8>>,
    /// The file it came from, when loaded on this page.
    pub edid_file: Option<String>,
    /// Any program may read the displays' frames, not administrators' alone:
    /// an administrator's to change, so not among the settings.
    pub frames_for_all: bool,
    saved_frames_for_all: bool,
    saved: parsec_idd::Settings,
    /// Why the settings couldn't be read, if they couldn't.
    pub unreadable: Option<String>,
}

impl IddForm {
    pub fn load() -> Self {
        let (saved, unreadable) = match parsec_idd::settings() {
            Ok(settings) => (settings, None),
            Err(error) => (parsec_idd::Settings::default(), Some(error.to_string())),
        };
        let mut slots: [Slot; parsec_idd::MAX_CUSTOM_MODES] = Default::default();
        for (slot, mode) in slots.iter_mut().zip(&saved.modes) {
            *slot = [
                mode.width.to_string(),
                mode.height.to_string(),
                mode.hz.to_string(),
            ];
        }
        let frames_for_all = parsec_idd::frames::for_all();
        Self {
            slots,
            frames_for_all,
            saved_frames_for_all: frames_for_all,
            gpu: saved.gpu,
            gpus: parsec_idd::gpus(),
            edid: saved.edid.clone(),
            edid_file: None,
            saved,
            unreadable,
        }
    }

    /// The settings to write; none when nothing changed. An error names the
    /// slot, from 1, that holds a mode the driver won't take.
    pub fn changes(&self) -> Result<Option<parsec_idd::Settings>, usize> {
        let modes = slot_modes(&self.slots)?;
        if let Some(at) = modes.iter().position(|mode| !parsec_idd::valid_mode(*mode)) {
            // The slot it came from: modes skip only slots left unfilled.
            let slot = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot_mode(slot).is_some())
                .nth(at)
                .map_or(at, |(slot, _)| slot);
            return Err(slot + 1);
        }
        let wanted = parsec_idd::Settings {
            modes,
            gpu: self.gpu,
            edid: self.edid.clone(),
        };
        Ok((wanted != self.saved).then_some(wanted))
    }

    /// The words for `vdd` that change who may read the frames; none when
    /// that stays.
    pub fn frames_words(&self) -> Option<Vec<String>> {
        let who = if self.frames_for_all { "all" } else { "admin" };
        (self.frames_for_all != self.saved_frames_for_all)
            .then(|| vec!["frames".to_string(), who.to_string()])
    }

    /// What the GPU field shows.
    pub fn gpu_label(&self) -> String {
        match self.gpu {
            GpuSetting::Auto => t("t_gpu_auto"),
            GpuSetting::PowerSaving => t("t_gpu_power_saving"),
            GpuSetting::Maker(maker) => vdd_core::gpu::vendor::name(u32::from(maker))
                .map_or_else(|| format!("{maker:04X}"), str::to_string),
            GpuSetting::Exact { vendor, device } => self
                .gpus
                .iter()
                .find(|gpu| gpu.vendor == vendor && gpu.device == device)
                .map_or_else(
                    || format!("{vendor:04X}:{device:04X}"),
                    |gpu| gpu.name.clone(),
                ),
        }
    }
}

/// The page.
#[derive(Debug, Clone)]
pub struct Page {
    pub tab: DriverKind,
    /// The installed drivers, each a tab; none or one shows no tabs.
    pub tabs: Vec<DriverKind>,
    pub preferred: DriverKind,
    pub parsec: ParsecForm,
    pub idd: IddForm,
    /// Saving: Apply waits for it.
    pub busy: bool,
}

/// What a person did on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageAction {
    Tab(DriverKind),
    Prefer(DriverKind),
    /// A combo's menu, under the combo: its bottom left, in points.
    ParentMenu(Pos2),
    GpuMenu(Pos2),
    LoadEdid,
    ResetEdid,
    Apply,
}

impl Page {
    pub fn new(tabs: Vec<DriverKind>, preferred: DriverKind) -> Self {
        let tab = if tabs.contains(&preferred) {
            preferred
        } else {
            tabs.first().copied().unwrap_or(DriverKind::Parsec)
        };
        Self {
            tab,
            tabs,
            preferred,
            parsec: ParsecForm::load(),
            idd: IddForm::load(),
            busy: false,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, textures: &Textures, actions: &mut Vec<PageAction>) {
        let whole = Rect::from_min_size(Pos2::ZERO, SIZE);
        ui.painter().rect_filled(whole, 0.0, SCRIM);
        self.header(ui, actions);
        match self.tab {
            DriverKind::Parsec => self.parsec_tab(ui, actions),
            DriverKind::Idd => self.idd_tab(ui, actions),
        }
        let apply = home::button(
            ui,
            Rect::from_min_max(pos2(655.0, 389.0), pos2(775.0, 425.0)),
            "apply",
            !self.busy,
        );
        let words = home::text(ui, t("t_apply"), 14.0, Color32::WHITE);
        if self.tab == DriverKind::Parsec || self.idd.frames_words().is_some() {
            // v1's: the shield, then the word, as one group.
            let shield = Rect::from_min_size(pos2(689.0, 399.0), vec2(16.0, 16.0));
            ui.painter().image(
                textures.admin.id(),
                shield,
                home::WHOLE,
                opacity(!self.busy),
            );
            let at = pos2(711.0, apply.rect.center().y - words.size().y / 2.0);
            ui.painter().galley(at, words, opacity(!self.busy));
        } else {
            ui.painter().galley(
                apply.rect.center() - words.size() / 2.0,
                words,
                opacity(!self.busy),
            );
        }
        if apply.clicked() {
            actions.push(PageAction::Apply);
        }
    }

    /// The tabs, or v1's title when there's one driver, and whether new
    /// displays go on this tab's driver.
    fn header(&self, ui: &Ui, actions: &mut Vec<PageAction>) {
        if self.tabs.len() < 2 {
            let title = home::text(ui, t("t_custom"), 12.0, Color32::WHITE);
            ui.painter().galley(pos2(10.0, 10.0), title, Color32::WHITE);
            return;
        }
        let mut left = 10.0;
        for &kind in &self.tabs {
            let name = home::text(ui, kind.name(), 12.0, Color32::WHITE);
            let area = Rect::from_min_size(pos2(left - 4.0, 6.0), name.size() + vec2(8.0, 8.0));
            let response = ui
                .interact(
                    area,
                    ui.make_persistent_id(("tab", kind.id())),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(CursorIcon::PointingHand);
            let color = if kind == self.tab || response.hovered() {
                Color32::WHITE
            } else {
                DIM
            };
            let width = name.size().x;
            ui.painter()
                .galley_with_override_text_color(pos2(left, 10.0), name, color);
            if kind == self.tab {
                ui.painter().line_segment(
                    [pos2(left, 29.0), pos2(left + width, 29.0)],
                    Stroke::new(2.0, Color32::WHITE),
                );
            }
            if response.clicked() && kind != self.tab {
                actions.push(PageAction::Tab(kind));
            }
            left += width + 20.0;
        }
        // Whether this tab's driver takes new displays, which one always does.
        let checked = self.preferred == self.tab;
        let words = home::text(ui, t("t_use_for_new_displays"), 12.0, LABEL);
        let left = 740.0 - words.size().x - CHECK_WORDS;
        if check_box(ui, pos2(left, 17.5), "prefer", words, checked, !checked).clicked() {
            actions.push(PageAction::Prefer(self.tab));
        }
    }

    /// v1's page: five slots, centered, and the parent GPU bottom left.
    fn parsec_tab(&mut self, ui: &mut Ui, actions: &mut Vec<PageAction>) {
        let left = (SIZE.x - ROW_WIDTH) / 2.0;
        for (at, slot) in self.parsec.slots.iter_mut().enumerate() {
            let top = 155.0 + at as f32 * ROW_PITCH;
            slot_row(ui, pos2(left, top), at, slot, "parsec");
        }
        modes_hint(ui, 318.0);
        let label = galley_semibold(ui, &format!("{}:", t("t_parent_gpu")), 14.0);
        let combo = Rect::from_min_size(pos2(111.0, 400.0), vec2(80.0, 25.0));
        let at = pos2(26.0, combo.center().y - label.size().y / 2.0);
        ui.painter().galley(at, label, Color32::WHITE);
        let shown = match self.parsec.parent {
            None => "Auto".to_string(),
            Some(id) => {
                vdd_core::gpu::vendor::name(id).map_or_else(|| format!("{id:04X}"), str::to_string)
            }
        };
        if combo_box(ui, combo, "parent", &shown).clicked() {
            actions.push(PageAction::ParentMenu(combo.left_bottom()));
        }
    }

    /// parsec-idd's: sixteen slots in two columns, the EDID and the
    /// GPU.
    fn idd_tab(&mut self, ui: &mut Ui, actions: &mut Vec<PageAction>) {
        let gap = 40.0;
        let left = (SIZE.x - 2.0 * ROW_WIDTH - gap) / 2.0;
        for (at, slot) in self.idd.slots.iter_mut().enumerate() {
            let (column, row) = (at / 8, at % 8);
            let top = 60.0 + row as f32 * ROW_PITCH;
            let corner = pos2(left + column as f32 * (ROW_WIDTH + gap), top);
            slot_row(ui, corner, at, slot, "idd");
        }
        if let Some(why) = &self.idd.unreadable {
            let words = home::text(ui, why.clone(), 12.0, DIM);
            ui.painter().galley(pos2(25.0, 310.0), words, DIM);
        } else {
            modes_hint(ui, 312.0);
        }

        // The EDID: the driver's own, or a file loaded here.
        let top = 340.0;
        let label = galley_semibold(ui, "EDID:", 14.0);
        let field = Rect::from_min_size(pos2(111.0, top), vec2(260.0, 25.0));
        ui.painter().galley(
            pos2(26.0, field.center().y - label.size().y / 2.0),
            label,
            Color32::WHITE,
        );
        let shown = match (&self.idd.edid, &self.idd.edid_file) {
            (None, _) => t("t_edid_own"),
            (Some(_), Some(file)) => file.clone(),
            (Some(bytes), None) => format!("{} ({} bytes)", t("t_edid_custom"), bytes.len()),
        };
        ui.painter()
            .rect_stroke(field, 0.0, Stroke::new(1.0, BOX), StrokeKind::Inside);
        let words = home::text(ui, shown, 12.0, Color32::WHITE);
        let words_at = pos2(field.left() + 6.0, field.center().y - words.size().y / 2.0);
        ui.painter()
            .with_clip_rect(field.shrink(1.0))
            .galley(words_at, words, Color32::WHITE);
        let load = home::button(
            ui,
            Rect::from_min_size(pos2(field.right() + 8.0, top), vec2(70.0, 25.0)),
            "edid-load",
            true,
        );
        centered(ui, load.rect, t("t_load"), true);
        if load.clicked() {
            actions.push(PageAction::LoadEdid);
        }
        let reset = home::button(
            ui,
            Rect::from_min_size(pos2(load.rect.right() + 8.0, top), vec2(70.0, 25.0)),
            "edid-reset",
            self.idd.edid.is_some(),
        );
        centered(ui, reset.rect, t("t_reset"), self.idd.edid.is_some());
        if reset.clicked() {
            actions.push(PageAction::ResetEdid);
        }

        // The GPU, bottom left as v1's parent GPU.
        let label = galley_semibold(ui, "GPU:", 14.0);
        let gpu = Rect::from_min_size(pos2(111.0, 400.0), vec2(220.0, 25.0));
        ui.painter().galley(
            pos2(26.0, gpu.center().y - label.size().y / 2.0),
            label,
            Color32::WHITE,
        );
        if combo_box(ui, gpu, "gpu", &self.idd.gpu_label()).clicked() {
            actions.push(PageAction::GpuMenu(gpu.left_bottom()));
        }

        // Who may read the displays straight from the driver, beside it.
        let words = home::text(ui, t("t_direct_frames_for_all"), 12.0, LABEL);
        let at = pos2(gpu.right() + 24.0, gpu.center().y);
        if check_box(ui, at, "frames", words, self.idd.frames_for_all, true).clicked() {
            self.idd.frames_for_all = !self.idd.frames_for_all;
        }
    }
}

/// Under the slots, which displays have their modes: Windows asks for a
/// display's modes only as it's plugged in, with either driver.
fn modes_hint(ui: &Ui, top: f32) {
    let words = home::text(ui, t("t_hint_custom_modes"), 12.0, DIM);
    let left = (SIZE.x - words.size().x) / 2.0;
    ui.painter().galley(pos2(left, top), words, DIM);
}

/// A slot's mode, when its three fields are numbers.
fn slot_mode(slot: &Slot) -> Option<Mode> {
    Some(Mode {
        width: slot[0].parse().ok()?,
        height: slot[1].parse().ok()?,
        hz: slot[2].parse().ok()?,
    })
}

/// The modes the slots hold, as v1 read them: a slot whose fields aren't all
/// numbers is skipped, and one out of v1's bounds (up to 8K, no zero) is an
/// error naming the slot, from 1.
fn slot_modes(slots: &[Slot]) -> Result<Vec<Mode>, usize> {
    let mut modes = Vec::new();
    for (at, slot) in slots.iter().enumerate() {
        let Some(mode) = slot_mode(slot) else {
            continue;
        };
        if !(1..=7680).contains(&mode.width) || !(1..=4320).contains(&mode.height) || mode.hz == 0 {
            return Err(at + 1);
        }
        modes.push(mode);
    }
    Ok(modes)
}

/// `vdd custom --parent`'s word for a vendor.
fn parent_word(vendor: Option<u32>) -> &'static str {
    match vendor.and_then(vdd_core::gpu::vendor::name) {
        Some("NVIDIA") => "nvidia",
        Some("AMD") => "amd",
        Some("Intel") => "intel",
        _ => "auto",
    }
}

/// One slot: `Slot #N [width] x [height] @ [rate] Hz`, at v1's spacing.
fn slot_row(ui: &mut Ui, corner: Pos2, at: usize, slot: &mut Slot, salt: &str) {
    let center_y = corner.y + BOX_HEIGHT / 2.0;
    let label = |ui: &Ui, words: &str, left: f32| {
        let galley = home::text(ui, words, 12.0, LABEL);
        let at = pos2(left + 5.0, center_y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, LABEL);
    };
    label(ui, &format!("Slot #{}", at + 1), corner.x);
    let fields = [(50.0, 80.0), (148.0, 80.0), (250.0, 60.0)];
    for (field, ((offset, width), text)) in fields.into_iter().zip(slot.iter_mut()).enumerate() {
        let rect = Rect::from_min_size(pos2(corner.x + offset, corner.y), vec2(width, BOX_HEIGHT));
        text_box(ui, rect, ui.make_persistent_id((salt, at, field)), text);
    }
    label(ui, "x", corner.x + 130.0);
    label(ui, "@", corner.x + 228.0);
    label(ui, "Hz", corner.x + 310.0);
}

/// WPF's text box: a thin border that turns blue under the pointer and with
/// the keyboard, white digits centered, nothing behind.
fn text_box(ui: &mut Ui, rect: Rect, id: egui::Id, text: &mut String) {
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(egui::Frame::NONE)
        .align(Align2::CENTER_CENTER)
        .font(FontId::proportional(12.0))
        .text_color(Color32::WHITE)
        .char_limit(DIGITS)
        .desired_width(rect.width() - 4.0);
    let response = ui.put(rect.shrink2(vec2(2.0, 1.0)), edit);
    text.retain(|c| c.is_ascii_digit());
    let border = if response.has_focus() {
        BOX_FOCUS
    } else if response.hovered() {
        BOX_HOVER
    } else {
        BOX
    };
    ui.painter()
        .rect_stroke(rect, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
}

/// A check box and its words, `middle` the box's left edge and middle height.
/// One that can't be changed takes no click.
fn check_box(
    ui: &Ui,
    middle: Pos2,
    id: &str,
    words: std::sync::Arc<egui::Galley>,
    checked: bool,
    changes: bool,
) -> Response {
    let check = Rect::from_min_size(middle - vec2(0.0, 6.5), vec2(13.0, 13.0));
    let text_at = pos2(check.left() + CHECK_WORDS, middle.y - words.size().y / 2.0);
    let area = Rect::from_min_max(
        pos2(check.left() - 2.0, middle.y - 11.5),
        pos2(text_at.x + words.size().x, middle.y + 10.5),
    );
    let response = ui.interact(
        area,
        ui.make_persistent_id(id),
        if changes {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        },
    );
    let border = if response.hovered() && changes {
        BOX_HOVER
    } else {
        BOX
    };
    let painter = ui.painter();
    painter.rect_stroke(check, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
    if checked {
        let stroke = Stroke::new(1.6, Color32::WHITE);
        let at = |x, y| check.min + vec2(x, y);
        painter.line_segment([at(3.0, 6.5), at(5.5, 9.0)], stroke);
        painter.line_segment([at(5.5, 9.0), at(10.0, 3.5)], stroke);
    }
    painter.galley(text_at, words, LABEL);
    response
}

/// A closed combo box, in the text boxes' style: v1's was WPF's light one,
/// but egui draws dark words on light ground heavy, its glyphs tuned for
/// light words on dark. A click opens its list as a native menu.
fn combo_box(ui: &Ui, rect: Rect, id: &str, shown: &str) -> Response {
    let response = ui
        .interact(
            rect,
            ui.make_persistent_id(("combo", id)),
            Sense::click_and_drag(),
        )
        .on_hover_cursor(CursorIcon::Default);
    let fill = if response.hovered() {
        COMBO_HOVER
    } else {
        COMBO_FILL
    };
    let border = if response.hovered() { BOX_HOVER } else { BOX };
    let painter = ui.painter();
    painter.rect(
        rect,
        0.0,
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let words = home::text(ui, shown, 14.0, Color32::WHITE);
    let at = pos2(rect.left() + 6.0, rect.center().y - words.size().y / 2.0);
    // The words stop short of the chevron.
    painter
        .with_clip_rect(rect.shrink(1.0).with_max_x(rect.right() - 24.0))
        .galley(at, words, Color32::WHITE);
    // The chevron.
    let tip = pos2(rect.right() - 10.0, rect.center().y + 2.0);
    let stroke = Stroke::new(1.0, LABEL);
    painter.line_segment([tip - vec2(3.5, 3.5), tip], stroke);
    painter.line_segment([tip, tip + vec2(3.5, -3.5)], stroke);
    response
}

fn centered(ui: &Ui, rect: Rect, words: String, enabled: bool) {
    let galley = home::text(ui, words, 12.0, opacity(enabled));
    ui.painter().galley(
        rect.center() - galley.size() / 2.0,
        galley,
        opacity(enabled),
    );
}

fn galley_semibold(ui: &Ui, words: &str, size: f32) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_no_wrap(
        words.to_string(),
        FontId::new(size, FontFamily::Name(home::SEMIBOLD.into())),
        Color32::WHITE,
    )
}

fn opacity(enabled: bool) -> Color32 {
    if enabled {
        Color32::WHITE
    } else {
        Color32::WHITE.gamma_multiply(0.5)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(width: &str, height: &str, hz: &str) -> Slot {
        [width.into(), height.into(), hz.into()]
    }

    #[test]
    fn reads_slots_as_v1_did() {
        let slots = [
            slot("2560", "1440", "144"),
            slot("", "", ""),
            slot("1920", "", "60"),
            slot("3440", "1440", "100"),
            slot("", "", ""),
        ];
        let modes = slot_modes(&slots).unwrap();
        assert_eq!(modes.len(), 2);
        assert_eq!(modes[1].width, 3440);
        assert_eq!(slot_modes(&[slot("9000", "1080", "60")]), Err(1));
        assert_eq!(
            slot_modes(&[slot("1920", "1080", "60"), slot("0", "1080", "60")]),
            Err(2)
        );
    }

    #[test]
    fn says_only_what_changed() {
        let mut form = ParsecForm {
            slots: Default::default(),
            parent: None,
            saved_modes: vec![CustomMode {
                width: 1920,
                height: 1080,
                hz: 60,
            }],
            saved_parent: None,
        };
        form.slots[0] = slot("1920", "1080", "60");
        assert_eq!(form.changes(), Ok(None));
        form.parent = Some(0x10de);
        assert_eq!(
            form.changes(),
            Ok(Some(vec![
                "custom".into(),
                "--parent".into(),
                "nvidia".into()
            ]))
        );
        form.parent = None;
        form.slots[0] = slot("", "", "");
        assert_eq!(
            form.changes(),
            Ok(Some(vec!["custom".into(), "clear".into()]))
        );
        form.slots[1] = slot("2560", "1440", "144");
        assert_eq!(
            form.changes(),
            Ok(Some(vec!["custom".into(), "2560x1440@144".into()]))
        );
    }

    /// A mode somebody saved by hand, past what the page takes, holds up
    /// nothing until its slot is changed.
    #[test]
    fn judges_no_slot_that_nobody_changed() {
        let saved = vec![CustomMode {
            width: 10240,
            height: 4320,
            hz: 60,
        }];
        let mut form = ParsecForm {
            slots: ParsecForm::slots_of(&saved),
            parent: None,
            saved_modes: saved,
            saved_parent: None,
        };
        assert_eq!(form.changes(), Ok(None));
        form.slots[1] = slot("2560", "1440", "144");
        assert_eq!(form.changes(), Err(1));
    }
}

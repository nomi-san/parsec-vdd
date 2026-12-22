//! The tray icon and its menu, as v1's:
//!
//! ```text
//! ParsecDisplay v{version}
//! Add display
//! Remove last display
//! Options    > Run on startup, Restore displays | Fallback display, Keep screen on
//! Language   > each language, by its name for itself
//! Check for update
//! Exit
//! ```
//!
//! An item that would do nothing now is greyed out: adding where Parsec VDD
//! has no service to keep the display (the installed app offers to install it
//! instead) or while the driver is being installed, and the two options nothing
//! would act on ([`Standing`]).

use std::cell::Cell;
use tray_icon::menu::{
    CheckMenuItem, IconMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};

use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use vdd_core::settings::Settings;
use winit::event_loop::EventLoopProxy;

use crate::app::{UserEvent, VERSION};
use crate::drivers::{Adding, Standing};
use crate::i18n::{self, t};
use crate::prefs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Title,
    Add,
    RemoveLast,
    Startup,
    Restore,
    Fallback,
    KeepScreenOn,
    /// A language, by its code.
    Language(&'static str),
    Update,
    Exit,
}

const ITEMS: [(&str, Item); 9] = [
    ("title", Item::Title),
    ("add", Item::Add),
    ("remove-last", Item::RemoveLast),
    ("startup", Item::Startup),
    ("restore", Item::Restore),
    ("fallback", Item::Fallback),
    ("keep-screen-on", Item::KeepScreenOn),
    ("update", Item::Update),
    ("exit", Item::Exit),
];

impl Item {
    pub fn from_id(id: &MenuId) -> Option<Self> {
        if let Some(code) = id.as_ref().strip_prefix("lang/") {
            return i18n::languages()
                .into_iter()
                .find(|(known, _)| *known == code)
                .map(|(known, _)| Self::Language(known));
        }
        ITEMS
            .iter()
            .find(|(name, _)| id == *name)
            .map(|(_, item)| *item)
    }
}

pub struct Tray {
    _icon: TrayIcon,
    /// As last told ([`Self::refresh`]).
    standing: Cell<Standing>,
    add: MenuItem,
    remove_last: MenuItem,
    options: Submenu,
    startup: CheckMenuItem,
    restore: CheckMenuItem,
    fallback: CheckMenuItem,
    screen: CheckMenuItem,
    language: Submenu,
    /// Each language's item, with its code.
    languages: Vec<(&'static str, CheckMenuItem)>,
    update: MenuItem,
    exit: MenuItem,
}

impl Tray {
    pub fn new() -> Result<Self, String> {
        let failed = |error: tray_icon::menu::Error| error.to_string();
        let title = format!("ParsecDisplay v{VERSION}");
        let settings = Settings::load();
        let add = MenuItem::with_id("add", t("t_add_display"), true, None);
        let remove_last = MenuItem::with_id("remove-last", t("t_remove_last_display"), true, None);
        let startup = CheckMenuItem::with_id(
            "startup",
            t("t_run_on_startup"),
            true,
            prefs::run_on_startup(),
            None,
        );
        let restore = CheckMenuItem::with_id(
            "restore",
            t("t_restore_displays"),
            true,
            settings.restore,
            None,
        );
        let fallback = CheckMenuItem::with_id(
            "fallback",
            t("t_fallback_display"),
            true,
            settings.fallback,
            None,
        );
        let screen = CheckMenuItem::with_id(
            "keep-screen-on",
            t("t_keep_screen_on"),
            true,
            prefs::keep_screen_on(),
            None,
        );
        let update = MenuItem::with_id("update", t("t_check_for_update"), true, None);
        let exit = MenuItem::with_id("exit", t("t_exit"), true, None);
        let options = Submenu::with_items(
            t("t_options"),
            true,
            &[
                &startup,
                &restore,
                &PredefinedMenuItem::separator(),
                &fallback,
                &screen,
            ],
        )
        .map_err(failed)?;
        let languages: Vec<(&'static str, CheckMenuItem)> = i18n::languages()
            .into_iter()
            .map(|(code, name)| {
                let item = CheckMenuItem::with_id(
                    format!("lang/{code}"),
                    name,
                    true,
                    code == i18n::current(),
                    None,
                );
                (code, item)
            })
            .collect();
        let language = Submenu::new(t("t_language"), true);
        for (_, item) in &languages {
            language.append(item).map_err(failed)?;
        }
        language.set_icon(translate_icon());
        let menu = Menu::with_items(&[
            &IconMenuItem::with_id(
                "title",
                &title,
                true,
                tray_icon::menu::Icon::from_resource(1, Some((16, 16))).ok(),
                None,
            ),
            &PredefinedMenuItem::separator(),
            &add,
            &remove_last,
            &PredefinedMenuItem::separator(),
            &options,
            &language,
            &update,
            &PredefinedMenuItem::separator(),
            &exit,
        ])
        .map_err(failed)?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(&title)
            .with_icon(Icon::from_resource(1, None).map_err(|error| error.to_string())?)
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            _icon: icon,
            standing: Cell::default(),
            add,
            remove_last,
            options,
            startup,
            restore,
            fallback,
            screen,
            language,
            languages,
            update,
            exit,
        })
    }

    /// The checks as the settings now say, and the items as the drivers
    /// stand.
    pub fn refresh(&self, standing: Standing) {
        self.standing.set(standing);
        let settings = Settings::load();
        self.add.set_text(add_text(standing.adding));
        self.add.set_enabled(!matches!(
            standing.adding,
            Adding::NoService | Adding::Installing
        ));
        self.startup.set_checked(prefs::run_on_startup());
        self.restore.set_checked(settings.restore);
        self.restore.set_enabled(standing.restores);
        self.fallback.set_checked(settings.fallback);
        self.fallback.set_enabled(standing.falls_back);
        self.screen.set_checked(prefs::keep_screen_on());
        for (code, item) in &self.languages {
            item.set_checked(*code == i18n::current());
        }
    }

    /// The words in the language now in use.
    pub fn retranslate(&self) {
        self.remove_last.set_text(t("t_remove_last_display"));
        self.options.set_text(t("t_options"));
        self.startup.set_text(t("t_run_on_startup"));
        self.restore.set_text(t("t_restore_displays"));
        self.fallback.set_text(t("t_fallback_display"));
        self.screen.set_text(t("t_keep_screen_on"));
        self.language.set_text(t("t_language"));
        self.update.set_text(t("t_check_for_update"));
        self.exit.set_text(t("t_exit"));
        self.refresh(self.standing.get());
    }

    pub fn set_checking_update(&self, checking: bool) {
        self.update.set_enabled(!checking);
    }
}

/// The add item's words: what it does, or why it can't.
fn add_text(adding: Adding) -> String {
    match adding {
        Adding::Ready => t("t_add_display"),
        Adding::NoService => format!("{} ({})", t("t_add_display"), t("t_parsec_needs_service")),
        Adding::Install => t("t_install_driver"),
        Adding::Update => t("t_update_driver"),
        Adding::Service => t("t_install_service"),
        Adding::Installing => t("t_installing"),
    }
}

/// v1's icon for the language menu.
fn translate_icon() -> Option<tray_icon::menu::Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!(
        "../assets/translate.png"
    )));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    buffer.truncate(info.buffer_size());
    tray_icon::menu::Icon::from_rgba(buffer, info.width, info.height).ok()
}

/// Send the tray's and the menus' events to the event loop.
pub fn forward(proxy: EventLoopProxy<UserEvent>) {
    let tray = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = tray.send_event(UserEvent::Tray(event));
    }));
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        let _ = proxy.send_event(UserEvent::Menu(event.id));
    })));
}

#[cfg(test)]
mod tests {
    use super::Item;
    use tray_icon::menu::MenuId;

    #[test]
    fn reads_its_ids() {
        assert_eq!(Item::from_id(&MenuId::new("exit")), Some(Item::Exit));
        assert_eq!(
            Item::from_id(&MenuId::new("lang/vi")),
            Some(Item::Language("vi"))
        );
        assert_eq!(Item::from_id(&MenuId::new("lang/xx")), None);
        assert_eq!(Item::from_id(&MenuId::new("tile/parsec/0/remove")), None);
    }
}

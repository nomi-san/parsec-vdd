//! The tray icon and its menu, as v1's:
//!
//! ```text
//! ParsecDisplay v{version}
//! Add display
//! Remove last display
//! Options    > Run on startup, Restore displays | Fallback display, Keep screen on
//! Check for update
//! Exit
//! ```

use tray_icon::menu::{
    CheckMenuItem, IconMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use vdd_core::settings::Settings;
use winit::event_loop::EventLoopProxy;

use crate::app::{UserEvent, VERSION};
use crate::i18n::t;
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
        ITEMS
            .iter()
            .find(|(name, _)| id == *name)
            .map(|(_, item)| *item)
    }
}

pub struct Tray {
    _icon: TrayIcon,
    startup: CheckMenuItem,
    restore: CheckMenuItem,
    fallback: CheckMenuItem,
    screen: CheckMenuItem,
    update: MenuItem,
}

impl Tray {
    pub fn new() -> Result<Self, String> {
        let failed = |error: tray_icon::menu::Error| error.to_string();
        let title = format!("ParsecDisplay v{VERSION}");
        let settings = Settings::load();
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
        let menu = Menu::with_items(&[
            &IconMenuItem::with_id(
                "title",
                &title,
                true,
                tray_icon::menu::Icon::from_resource(1, Some((16, 16))).ok(),
                None,
            ),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("add", t("t_add_display"), true, None),
            &MenuItem::with_id("remove-last", t("t_remove_last_display"), true, None),
            &PredefinedMenuItem::separator(),
            &options,
            &update,
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("exit", t("t_exit"), true, None),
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
            startup,
            restore,
            fallback,
            screen,
            update,
        })
    }

    /// The checks as the settings now say.
    pub fn refresh(&self) {
        let settings = Settings::load();
        self.startup.set_checked(prefs::run_on_startup());
        self.restore.set_checked(settings.restore);
        self.fallback.set_checked(settings.fallback);
        self.screen.set_checked(prefs::keep_screen_on());
    }

    pub fn set_checking_update(&self, checking: bool) {
        self.update.set_enabled(!checking);
    }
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

//! The native menus the window opens: a tile's, as v1's, and the add
//! button's, with every installed driver.

use tray_icon::menu::{
    CheckMenuItem, ContextMenu, Icon, IconMenuItem, IsMenuItem, Menu, MenuId, MenuItem,
    PredefinedMenuItem, Submenu,
};
use vdd_core::display::{self, ModeSet};
use vdd_core::mode::Orientation;
use vdd_core::{DriverKind, VirtualDisplay};

use crate::i18n::t;

/// A display, by its driver and index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub driver: DriverKind,
    pub index: u32,
}

/// What a pick in one of these menus asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Size(Target, u32, u32),
    Rate(Target, u32),
    Turn(Target, Orientation),
    Primary(Target),
    Remove(Target),
    Add(DriverKind),
}

impl Pick {
    /// The pick a menu item's id names; none for the tray's items and for
    /// items that only inform.
    pub fn from_id(id: &MenuId) -> Option<Self> {
        let parts: Vec<&str> = id.as_ref().split('/').collect();
        match parts.as_slice() {
            ["add", driver] => Some(Self::Add(DriverKind::parse(driver)?)),
            ["tile", driver, index, verb, rest @ ..] => {
                let target = Target {
                    driver: DriverKind::parse(driver)?,
                    index: index.parse().ok()?,
                };
                match (*verb, rest) {
                    ("size", [size]) => {
                        let (width, height) = size.split_once('x')?;
                        Some(Self::Size(
                            target,
                            width.parse().ok()?,
                            height.parse().ok()?,
                        ))
                    }
                    ("rate", [hz]) => Some(Self::Rate(target, hz.parse().ok()?)),
                    ("turn", [turn]) => Some(Self::Turn(
                        target,
                        Orientation::from_raw(turn.parse().ok()?),
                    )),
                    ("primary", []) => Some(Self::Primary(target)),
                    ("remove", []) => Some(Self::Remove(target)),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The refresh rate a new size gets: the current one where the size has it,
/// else 60 as v1 chose, else the size's highest.
pub fn rate_for(sets: &[ModeSet], (width, height): (u32, u32), current: u32) -> u32 {
    let Some(set) = sets
        .iter()
        .find(|set| set.width == width && set.height == height)
    else {
        return current;
    };
    if set.rates.contains(&current) {
        current
    } else if set.rates.contains(&60) {
        60
    } else {
        set.rates.last().copied().unwrap_or(current)
    }
}

/// A tile's menu: what the display is, its sizes, rates and orientations,
/// then what can be done with it.
pub fn tile(display: &VirtualDisplay) -> Result<Menu, String> {
    let failed = |error: tray_icon::menu::Error| error.to_string();
    let target = format!("tile/{}/{}", display.driver.id(), display.index);
    let id = |verb: String| format!("{target}/{verb}");
    let active = display.active;
    let current = display.mode.unwrap_or_default();

    let menu = Menu::new();
    let number = match display.number {
        0 => "?".to_string(),
        number => number.to_string(),
    };
    menu.append(&MenuItem::with_id(
        id("info".into()),
        format!("Display [{number}]"),
        true,
        None,
    ))
    .map_err(failed)?;
    if !display.device_name.is_empty() {
        menu.append(&MenuItem::with_id(
            id("info".into()),
            &display.device_name,
            true,
            None,
        ))
        .map_err(failed)?;
    }
    menu.append(&IconMenuItem::with_id(
        id("info".into()),
        format!("{} (index {})", display.driver.name(), display.index),
        false,
        Icon::from_resource(1, Some((16, 16))).ok(),
        None,
    ))
    .map_err(failed)?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(failed)?;

    let resolution = Submenu::new(t("t_resolution"), active);
    let rate = Submenu::new(t("t_refresh_rate"), active);
    if active {
        let sets = display::supported(&display.device_name);
        let mut rates = vec![current.hz];
        let mut listed = false;
        for set in &sets {
            let checked = set.width == current.width && set.height == current.height;
            if checked {
                listed = true;
                rates.clone_from(&set.rates);
            }
            resolution
                .append(&CheckMenuItem::with_id(
                    id(format!("size/{}x{}", set.width, set.height)),
                    format!("{} x {}", set.width, set.height),
                    true,
                    checked,
                    None,
                ))
                .map_err(failed)?;
        }
        if !listed {
            // A mode the display no longer lists, such as a removed custom
            // one: shown, not offered.
            resolution
                .append(&CheckMenuItem::with_id(
                    id("info".into()),
                    format!("{} x {} [UnSupported]", current.width, current.height),
                    true,
                    true,
                    None,
                ))
                .map_err(failed)?;
        }
        for hz in rates {
            rate.append(&CheckMenuItem::with_id(
                id(format!("rate/{hz}")),
                format!("{hz} Hz"),
                true,
                hz == current.hz,
                None,
            ))
            .map_err(failed)?;
        }
    }
    let orientation = Submenu::new(t("t_orientation"), active);
    for (turn, key) in [
        "t_landscape",
        "t_portrait",
        "t_landscape_flipped",
        "t_portrait_flipped",
    ]
    .into_iter()
    .enumerate()
    {
        orientation
            .append(&CheckMenuItem::with_id(
                id(format!("turn/{turn}")),
                t(key),
                true,
                display.orientation as usize == turn,
                None,
            ))
            .map_err(failed)?;
    }
    let items: [&dyn IsMenuItem; 9] = [
        &resolution,
        &rate,
        &orientation,
        &PredefinedMenuItem::separator(),
        // Screenshots and mirroring come with desktop duplication.
        &MenuItem::with_id(id("screenshot".into()), t("t_take_screenshot"), false, None),
        &MenuItem::with_id(id("mirror".into()), t("t_mirror_screen"), false, None),
        &MenuItem::with_id(
            id("primary".into()),
            t("t_set_primary"),
            active && !display.primary,
            None,
        ),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(id("remove".into()), t("t_remove"), true, None),
    ];
    menu.append_items(&items).map_err(failed)?;
    Ok(menu)
}

/// The add button's menu: add a display on each installed driver.
pub fn adders(drivers: &[DriverKind]) -> Result<Menu, String> {
    let menu = Menu::new();
    for driver in drivers {
        menu.append(&MenuItem::with_id(
            format!("add/{}", driver.id()),
            format!("{} ({})", t("t_add_display"), driver.name()),
            true,
            None,
        ))
        .map_err(|error| error.to_string())?;
    }
    Ok(menu)
}

/// Show `menu` at the pointer, over `hwnd`, until it closes; a pick comes
/// as a menu event.
pub fn show(menu: &Menu, hwnd: windows_sys::Win32::Foundation::HWND) {
    // SAFETY: the window is alive while its menu shows.
    unsafe { menu.show_context_menu_for_hwnd(hwnd as isize, None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> MenuId {
        MenuId::new(text)
    }

    #[test]
    fn reads_its_ids() {
        let target = Target {
            driver: DriverKind::Lowlat,
            index: 3,
        };
        assert_eq!(
            Pick::from_id(&id("tile/lowlat/3/size/2560x1440")),
            Some(Pick::Size(target, 2560, 1440))
        );
        assert_eq!(
            Pick::from_id(&id("tile/lowlat/3/rate/144")),
            Some(Pick::Rate(target, 144))
        );
        assert_eq!(
            Pick::from_id(&id("tile/lowlat/3/turn/1")),
            Some(Pick::Turn(target, Orientation::Portrait))
        );
        assert_eq!(
            Pick::from_id(&id("tile/lowlat/3/remove")),
            Some(Pick::Remove(target))
        );
        assert_eq!(
            Pick::from_id(&id("add/parsec")),
            Some(Pick::Add(DriverKind::Parsec))
        );
        for inert in [
            "tile/parsec/0/info",
            "tile/parsec/0/mirror",
            "exit",
            "add/nope",
        ] {
            assert_eq!(Pick::from_id(&id(inert)), None, "{inert}");
        }
    }

    #[test]
    fn builds_a_tiles_menu() {
        let mut display = VirtualDisplay {
            driver: DriverKind::Parsec,
            index: 2,
            device_name: String::new(),
            number: 0,
            monitor_id: "PSCCDD0".into(),
            active: false,
            primary: false,
            mode: None,
            orientation: Orientation::Portrait,
        };
        // Offline: what it is, then its settings off, Remove on.
        let menu = tile(&display).unwrap();
        assert_eq!(menu.items().len(), 12);
        // Active on a device that isn't there: its mode shown as unlisted.
        display.active = true;
        display.device_name = r"\\.\DISPLAY99".into();
        assert_eq!(tile(&display).unwrap().items().len(), 13);
        assert_eq!(adders(&DriverKind::ALL).unwrap().items().len(), 2);
    }

    #[test]
    fn keeps_the_rate_where_it_can() {
        let sets = [
            ModeSet {
                width: 1920,
                height: 1080,
                rates: vec![30, 60, 144],
            },
            ModeSet {
                width: 1280,
                height: 720,
                rates: vec![30, 120],
            },
        ];
        assert_eq!(rate_for(&sets, (1920, 1080), 144), 144);
        assert_eq!(rate_for(&sets, (1920, 1080), 75), 60);
        assert_eq!(rate_for(&sets, (1280, 720), 144), 120);
        assert_eq!(rate_for(&sets, (800, 600), 75), 75);
    }
}

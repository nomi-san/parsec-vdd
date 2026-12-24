//! The native menus the window opens: a tile's, as v1's, and the add
//! button's, with every installed driver; and a mirror's.

use parsec_idd::frames::NoFrames;
use parsec_idd::{GpuName, GpuSetting};
use tray_icon::menu::{
    CheckMenuItem, ContextMenu, Icon, IconMenuItem, IsMenuItem, Menu, MenuId, MenuItem,
    PredefinedMenuItem, Submenu,
};
use vdd_core::display::{self, ModeSet};
use vdd_core::mode::Orientation;
use vdd_core::{DriverKind, VirtualDisplay, topology};

use crate::drivers::Adding;
use crate::i18n::{t, t1};
use crate::mirror::Origin;

/// A display, by its driver and index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub driver: DriverKind,
    pub index: u32,
}

/// What a pick in one of these menus asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Turn on a display that's off.
    TurnOn(Target),
    Size(Target, u32, u32),
    Rate(Target, u32),
    Turn(Target, Orientation),
    /// Turn HDR on, or off.
    Hdr(Target, bool),
    Primary(Target),
    /// Open the box that gives the display a name.
    Rename(Target),
    Screenshot(Target),
    Mirror(Target),
    /// The most pictures a second the mirrors draw; none follows the display.
    MirrorFps(Option<u32>),
    /// Have mirrors take their pictures from our driver where it can be, or
    /// never.
    MirrorDirectly(bool),
    Remove(Target),
    Add(DriverKind),
    /// Install our own driver.
    Install,
    /// Install the service, for Parsec VDD.
    InstallService,
    /// The settings page's parent GPU: a vendor, or none for Auto.
    Parent(Option<u32>),
    /// The settings page's GPU for parsec-idd.
    Gpu(GpuSetting),
}

impl Pick {
    /// The pick a menu item's id names; none for the tray's items and for
    /// items that only inform.
    pub fn from_id(id: &MenuId) -> Option<Self> {
        let parts: Vec<&str> = id.as_ref().split('/').collect();
        match parts.as_slice() {
            ["add", driver] => Some(Self::Add(DriverKind::parse(driver)?)),
            ["install"] => Some(Self::Install),
            ["service", "install"] => Some(Self::InstallService),
            ["mirror", "fps", fps] => Some(Self::MirrorFps(
                Some(fps.parse().ok()?).filter(|fps| *fps > 0),
            )),
            ["mirror", "from", "driver"] => Some(Self::MirrorDirectly(true)),
            ["mirror", "from", "duplication"] => Some(Self::MirrorDirectly(false)),
            ["page", "parent", "auto"] => Some(Self::Parent(None)),
            ["page", "parent", vendor] => {
                Some(Self::Parent(Some(u32::from_str_radix(vendor, 16).ok()?)))
            }
            ["page", "gpu", "auto"] => Some(Self::Gpu(GpuSetting::Auto)),
            ["page", "gpu", "igpu"] => Some(Self::Gpu(GpuSetting::PowerSaving)),
            ["page", "gpu", "maker", maker] => Some(Self::Gpu(GpuSetting::Maker(
                u16::from_str_radix(maker, 16).ok()?,
            ))),
            ["page", "gpu", "exact", vendor, device] => Some(Self::Gpu(GpuSetting::Exact {
                vendor: u16::from_str_radix(vendor, 16).ok()?,
                device: u16::from_str_radix(device, 16).ok()?,
            })),
            ["tile", driver, index, verb, rest @ ..] => {
                let target = Target {
                    driver: DriverKind::parse(driver)?,
                    index: index.parse().ok()?,
                };
                match (*verb, rest) {
                    ("on", []) => Some(Self::TurnOn(target)),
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
                    ("hdr", ["on"]) => Some(Self::Hdr(target, true)),
                    ("hdr", ["off"]) => Some(Self::Hdr(target, false)),
                    ("primary", []) => Some(Self::Primary(target)),
                    ("rename", []) => Some(Self::Rename(target)),
                    ("screenshot", []) => Some(Self::Screenshot(target)),
                    ("mirror", []) => Some(Self::Mirror(target)),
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
/// then what can be done with it; for one that's off, turning it on first.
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
    // The name its monitor shows other programs, where the driver says.
    if let Some(name) = &display.monitor_name {
        menu.append(&MenuItem::with_id(
            id("info".into()),
            t1("t_monitor_name", name),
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
    if !active {
        // Another session than the one on the screens may turn none on.
        let here = topology::on_the_screens();
        let words = if here {
            t("t_turn_on")
        } else {
            format!("{} ({})", t("t_turn_on"), t("t_not_from_here"))
        };
        menu.append(&MenuItem::with_id(id("on".into()), words, here, None))
            .map_err(failed)?;
    }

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
    // Greyed with the reason where the driver can't give a name; on this
    // desktop, as the rename puts its place back.
    let names = display.driver.names_displays();
    let rename = MenuItem::with_id(
        id("rename".into()),
        if names {
            t("t_rename")
        } else {
            format!("{} ({})", t("t_rename"), t("t_parsec_cant_rename"))
        },
        names && active,
        None,
    );
    // Where Windows offers HDR on the display, ticked when it's on; a pick
    // asks for the other.
    let hdr = display.hdr.map(|on| {
        CheckMenuItem::with_id(
            id(format!("hdr/{}", if on { "off" } else { "on" })),
            "HDR",
            active,
            on,
            None,
        )
    });
    let settings: [&dyn IsMenuItem; 3] = [&resolution, &rate, &orientation];
    let mut items = settings.to_vec();
    if let Some(hdr) = &hdr {
        items.push(hdr);
    }
    let rest: [&dyn IsMenuItem; 7] = [
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(
            id("screenshot".into()),
            t("t_take_screenshot"),
            active,
            None,
        ),
        &MenuItem::with_id(id("mirror".into()), t("t_mirror_screen"), active, None),
        &MenuItem::with_id(
            id("primary".into()),
            t("t_set_primary"),
            active && !display.primary,
            None,
        ),
        &rename,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(id("remove".into()), t("t_remove"), true, None),
    ];
    items.extend(rest);
    menu.append_items(&items).map_err(failed)?;
    Ok(menu)
}

/// A mirror's menu: how many pictures a second the mirrors draw, `fps` as
/// now, none following the display; and with `origin`, one of our own
/// driver's, where its pictures come from.
pub fn mirror(fps: Option<u32>, origin: Option<&Origin>) -> Result<Menu, String> {
    let failed = |error: tray_icon::menu::Error| error.to_string();
    let menu = Menu::new();
    let rate = Submenu::new(t("t_frame_rate"), true);
    let mut choices = vec![
        (0, t("t_follow_display")),
        (60, "60 FPS".to_string()),
        (30, "30 FPS".to_string()),
    ];
    // Another most, set by hand: shown as it is.
    if let Some(other) = fps.filter(|fps| !matches!(fps, 30 | 60)) {
        choices.push((other, format!("{other} FPS")));
    }
    for (choice, words) in choices {
        rate.append(&CheckMenuItem::with_id(
            format!("mirror/fps/{choice}"),
            words,
            true,
            fps.unwrap_or(0) == choice,
            None,
        ))
        .map_err(failed)?;
    }
    menu.append(&rate).map_err(failed)?;
    if let Some(origin) = origin {
        let from = Submenu::new(t("t_picture_source"), true);
        let driver = match origin.refused.as_ref().map(refusal) {
            Some(why) => format!("{} ({})", t("t_direct_frames"), t(why)),
            None => t("t_direct_frames"),
        };
        for (choice, words, enabled, checked) in [
            ("driver", driver, origin.refused.is_none(), origin.direct),
            (
                "duplication",
                t("t_desktop_duplication"),
                true,
                !origin.direct,
            ),
        ] {
            let id = format!("mirror/from/{choice}");
            from.append(&CheckMenuItem::with_id(id, words, enabled, checked, None))
                .map_err(failed)?;
        }
        menu.append(&from).map_err(failed)?;
    }
    Ok(menu)
}

/// Why a display's pictures can't come from the driver, in a word or two.
fn refusal(why: &NoFrames) -> &'static str {
    match why {
        NoFrames::Denied => "t_not_for_ordinary_programs",
        NoFrames::Older => "t_needs_newer_driver",
        NoFrames::NotShared | NoFrames::OtherGpu => "t_not_on_this_gpu",
        NoFrames::Protected | NoFrames::Failed(_) | NoFrames::Gone => "t_not_available_now",
    }
}

/// The add button's menu: add a display on each installed driver, greyed out
/// with the reason where one would not last, install ours where it's missing,
/// and install the service where Parsec VDD has none and the app may.
pub fn adders(drivers: &[(DriverKind, Adding)]) -> Result<Menu, String> {
    let menu = Menu::new();
    for (driver, adding) in drivers {
        let (id, words, enabled) = match adding {
            Adding::Ready => (
                format!("add/{}", driver.id()),
                format!("{} ({})", t("t_add_display"), driver.name()),
                true,
            ),
            Adding::NoService => (
                format!("add/{}", driver.id()),
                format!("{} ({})", t("t_add_display"), t("t_parsec_needs_service")),
                false,
            ),
            Adding::Service => (
                "service/install".to_string(),
                format!("{} ({})", t("t_install_service"), driver.name()),
                true,
            ),
            Adding::Install => (
                "install".to_string(),
                format!("{} ({})", t("t_install_driver"), driver.name()),
                true,
            ),
            Adding::Update => (
                "install".to_string(),
                format!("{} ({})", t("t_update_driver"), driver.name()),
                true,
            ),
            Adding::Installing => (
                "install".to_string(),
                format!("{} ({})", t("t_installing"), driver.name()),
                false,
            ),
        };
        menu.append(&MenuItem::with_id(id, words, enabled, None))
            .map_err(|error| error.to_string())?;
    }
    Ok(menu)
}

/// The parent GPU's list, as v1's: Auto, then each vendor.
pub fn parent(current: Option<u32>) -> Result<Menu, String> {
    let menu = Menu::new();
    for (word, vendor) in [
        ("auto", None),
        ("10de", Some(0x10de)),
        ("1002", Some(0x1002)),
        ("8086", Some(0x8086)),
    ] {
        let label = vendor
            .and_then(vdd_core::gpu::vendor::name)
            .unwrap_or("Auto");
        menu.append(&CheckMenuItem::with_id(
            format!("page/parent/{word}"),
            label,
            true,
            current == vendor,
            None,
        ))
        .map_err(|error| error.to_string())?;
    }
    Ok(menu)
}

/// parsec-idd's GPU list: the driver's pick, the power-saving GPU, then each
/// GPU; a vendor saved by another tool shows too.
pub fn idd_gpu(current: GpuSetting, gpus: &[GpuName]) -> Result<Menu, String> {
    let failed = |error: tray_icon::menu::Error| error.to_string();
    let menu = Menu::new();
    let add = |id: String, label: String, setting: GpuSetting| {
        menu.append(&CheckMenuItem::with_id(
            id,
            label,
            true,
            current == setting,
            None,
        ))
    };
    add("page/gpu/auto".into(), t("t_gpu_auto"), GpuSetting::Auto).map_err(failed)?;
    add(
        "page/gpu/igpu".into(),
        t("t_gpu_power_saving"),
        GpuSetting::PowerSaving,
    )
    .map_err(failed)?;
    if let GpuSetting::Maker(maker) = current {
        let name = vdd_core::gpu::vendor::name(u32::from(maker))
            .map_or_else(|| format!("{maker:04X}"), str::to_string);
        add(format!("page/gpu/maker/{maker:04x}"), name, current).map_err(failed)?;
    }
    menu.append(&PredefinedMenuItem::separator())
        .map_err(failed)?;
    for gpu in gpus {
        let setting = GpuSetting::Exact {
            vendor: gpu.vendor,
            device: gpu.device,
        };
        add(
            format!("page/gpu/exact/{:04x}/{:04x}", gpu.vendor, gpu.device),
            gpu.name.clone(),
            setting,
        )
        .map_err(failed)?;
    }
    Ok(menu)
}

/// Show `menu` over `hwnd` until it closes, at `at` in the window's points,
/// else at the pointer; a pick comes as a menu event.
pub fn show(menu: &Menu, hwnd: windows_sys::Win32::Foundation::HWND, at: Option<egui::Pos2>) {
    let at = at.map(|at| {
        tray_icon::menu::dpi::Position::Logical(tray_icon::menu::dpi::LogicalPosition::new(
            f64::from(at.x),
            f64::from(at.y),
        ))
    });
    // A paint due while the menu is up would have the app spin, as under a
    // message box.
    let _quiet = crate::dialog::Quiet::new();
    // SAFETY: the window is alive while its menu shows.
    unsafe { menu.show_context_menu_for_hwnd(hwnd as isize, at) };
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
            driver: DriverKind::Idd,
            index: 3,
        };
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/on")),
            Some(Pick::TurnOn(target))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/size/2560x1440")),
            Some(Pick::Size(target, 2560, 1440))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/rate/144")),
            Some(Pick::Rate(target, 144))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/turn/1")),
            Some(Pick::Turn(target, Orientation::Portrait))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/remove")),
            Some(Pick::Remove(target))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/mirror")),
            Some(Pick::Mirror(target))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/screenshot")),
            Some(Pick::Screenshot(target))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/rename")),
            Some(Pick::Rename(target))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/hdr/on")),
            Some(Pick::Hdr(target, true))
        );
        assert_eq!(
            Pick::from_id(&id("tile/idd/3/hdr/off")),
            Some(Pick::Hdr(target, false))
        );
        assert_eq!(
            Pick::from_id(&id("mirror/fps/30")),
            Some(Pick::MirrorFps(Some(30)))
        );
        // Following the display.
        assert_eq!(
            Pick::from_id(&id("mirror/fps/0")),
            Some(Pick::MirrorFps(None))
        );
        assert_eq!(Pick::from_id(&id("mirror/fps/many")), None);
        assert_eq!(
            ["driver", "duplication", "elsewhere"]
                .map(|from| Pick::from_id(&id(&format!("mirror/from/{from}")))),
            [
                Some(Pick::MirrorDirectly(true)),
                Some(Pick::MirrorDirectly(false)),
                None
            ]
        );
        assert_eq!(
            Pick::from_id(&id("add/parsec")),
            Some(Pick::Add(DriverKind::Parsec))
        );
        assert_eq!(Pick::from_id(&id("install")), Some(Pick::Install));
        assert_eq!(
            Pick::from_id(&id("service/install")),
            Some(Pick::InstallService)
        );
        assert_eq!(
            Pick::from_id(&id("page/parent/10de")),
            Some(Pick::Parent(Some(0x10de)))
        );
        assert_eq!(
            Pick::from_id(&id("page/parent/auto")),
            Some(Pick::Parent(None))
        );
        assert_eq!(
            Pick::from_id(&id("page/gpu/exact/1002/7590")),
            Some(Pick::Gpu(GpuSetting::Exact {
                vendor: 0x1002,
                device: 0x7590
            }))
        );
        assert_eq!(
            Pick::from_id(&id("page/gpu/igpu")),
            Some(Pick::Gpu(GpuSetting::PowerSaving))
        );
        for inert in [
            "tile/parsec/0/info",
            "tile/parsec/0/mirror/1",
            "tile/parsec/0/on/now",
            "tile/idd/0/hdr",
            "tile/idd/0/hdr/maybe",
            "exit",
            "add/nope",
            "install/idd",
            "service",
            "service/remove",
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
            hdr: None,
            restore: None,
            monitor_name: None,
        };
        // Offline: what it is, turning it on, then its settings off, Remove on.
        let menu = tile(&display).unwrap();
        assert_eq!(menu.items().len(), 14);
        let turns_on = |menu: &Menu| {
            menu.items()
                .iter()
                .any(|item| item.id().as_ref() == "tile/parsec/2/on")
        };
        assert!(turns_on(&menu));
        // Active on a device that isn't there: its mode shown as unlisted.
        display.active = true;
        display.device_name = r"\\.\DISPLAY99".into();
        let menu = tile(&display).unwrap();
        assert_eq!(menu.items().len(), 14);
        assert!(!turns_on(&menu), "on already");
        // Parsec VDD's can't be renamed: greyed, with the reason.
        let enabled = |menu: &Menu, id: &str| {
            menu.items()
                .iter()
                .filter_map(|item| item.as_menuitem())
                .find(|item| item.id().as_ref() == id)
                .map(MenuItem::is_enabled)
        };
        let menu = tile(&display).unwrap();
        assert_eq!(enabled(&menu, "tile/parsec/2/rename"), Some(false));
        // Ours can, and its name is shown first.
        display.driver = DriverKind::Idd;
        display.monitor_name = Some("Living room".into());
        let menu = tile(&display).unwrap();
        assert_eq!(menu.items().len(), 15, "the name's line");
        assert_eq!(enabled(&menu, "tile/idd/2/rename"), Some(true));
        display.active = false;
        let menu = tile(&display).unwrap();
        assert_eq!(
            enabled(&menu, "tile/idd/2/rename"),
            Some(false),
            "off this desktop"
        );
        // Where Windows offers HDR: one more item, ticked when it's on, and
        // a pick asks for the other.
        let check = |menu: &Menu, id: &str| {
            menu.items()
                .iter()
                .filter_map(|item| item.as_check_menuitem())
                .find(|item| item.id().as_ref() == id)
                .map(|item| (item.is_enabled(), item.is_checked()))
        };
        display.active = true;
        display.hdr = Some(false);
        let menu = tile(&display).unwrap();
        assert_eq!(menu.items().len(), 16, "the HDR item");
        assert_eq!(check(&menu, "tile/idd/2/hdr/on"), Some((true, false)));
        display.hdr = Some(true);
        let menu = tile(&display).unwrap();
        assert_eq!(check(&menu, "tile/idd/2/hdr/off"), Some((true, true)));
        display.hdr = None;
        assert_eq!(tile(&display).unwrap().items().len(), 15, "none offered");
        // Each driver its line, whatever adding on it comes to.
        let both = [
            (DriverKind::Idd, Adding::Install),
            (DriverKind::Parsec, Adding::NoService),
        ];
        let menu = adders(&both).unwrap();
        assert_eq!(menu.items().len(), 2);
        let enabled = |menu: &Menu| -> Vec<bool> {
            menu.items()
                .iter()
                .filter_map(|item| item.as_menuitem().map(MenuItem::is_enabled))
                .collect()
        };
        assert_eq!(
            enabled(&menu),
            [true, false],
            "install on, a display that won't last off"
        );
        let both = [
            (DriverKind::Idd, Adding::Installing),
            (DriverKind::Parsec, Adding::Ready),
        ];
        assert_eq!(
            enabled(&adders(&both).unwrap()),
            [false, true],
            "only the one being installed waits"
        );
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

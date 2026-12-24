//! What a display's menu and the tray's hold.

use std::cmp::Reverse;

use vdd_core::{DriverKind, Mode, Orientation, VirtualDisplay};
use vdd_desktop::{Offer, Scale};
use vdd_session::menu::Entry;

use crate::i18n::{self, t};

/// The most sizes a display's menu lists: as many as the window has room for,
/// beside [`Pick::Custom`].
const MOST_SIZES: usize = 16;

/// What a pick in a display's menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Size(u32, u32),
    /// Open the box that takes any mode.
    Custom,
    Rate(u32),
    Turn(Orientation),
    Scale(Scale),
    Screenshot,
    Primary,
    /// Open the box that gives the display a name.
    Rename,
    Remove,
}

pub fn display(display: &VirtualDisplay, offer: &Offer) -> Vec<Entry<Pick>> {
    let on = display.active;
    let now = display.mode.unwrap_or_default();
    let name = display.monitor_name.as_deref().unwrap_or_default();
    let mut resolution: Vec<_> = sizes(&offer.modes, now)
        .into_iter()
        .map(|(width, height)| {
            Entry::pick(format!("{width} x {height}"), Pick::Size(width, height))
                .ticked((width, height) == (now.width, now.height))
        })
        .collect();
    resolution.extend([Entry::Line, Entry::pick(t("t_custom"), Pick::Custom)]);
    let rates = rates(&offer.modes, now)
        .into_iter()
        .map(|hz| Entry::pick(format!("{hz} Hz"), Pick::Rate(hz)).ticked(hz == now.hz))
        .collect();
    let turns = [
        (Orientation::Landscape, "t_landscape"),
        (Orientation::Portrait, "t_portrait"),
        (Orientation::LandscapeFlipped, "t_landscape_flipped"),
        (Orientation::PortraitFlipped, "t_portrait_flipped"),
    ];
    let turns = turns
        .into_iter()
        .map(|(to, key)| Entry::pick(t(key), Pick::Turn(to)).ticked(to == display.orientation))
        .collect();
    let mut menu = vec![Entry::title(name)];
    // On Hyprland it has no other name.
    if name != display.device_name {
        menu.push(Entry::title(&display.device_name));
    }
    menu.extend([
        Entry::Line,
        Entry::below(t("t_resolution"), resolution).enabled(on),
        Entry::below(t("t_refresh_rate"), rates).enabled(on),
        Entry::below(t("t_orientation"), turns).enabled(on),
    ]);
    // Where the desktop has no settings of its own for it.
    if let Some(scales) = &offer.scales {
        let entry = |scale: &Scale| {
            Entry::pick(scale.to_string(), Pick::Scale(*scale)).ticked(*scale == scales.now)
        };
        let scales = scales.offered.iter().map(entry).collect();
        menu.push(Entry::below(t("t_scale"), scales).enabled(on));
    }
    menu.extend([
        Entry::Line,
        Entry::pick(t("t_take_screenshot"), Pick::Screenshot).enabled(on),
    ]);
    // Hyprland has no primary monitor.
    if display.driver != DriverKind::Hyprland {
        let primary = Entry::pick(t("t_set_primary"), Pick::Primary);
        menu.push(primary.enabled(on && !display.primary));
    }
    if display.driver.names_displays() {
        menu.push(Entry::pick(t("t_rename"), Pick::Rename));
    }
    menu.extend([Entry::Line, Entry::pick(t("t_remove"), Pick::Remove)]);
    menu
}

/// The sizes to list, the largest first, the one it's at among them.
fn sizes(modes: &[Mode], now: Mode) -> Vec<(u32, u32)> {
    let now = (now.width, now.height);
    let mut sizes: Vec<_> = modes.iter().map(|mode| (mode.width, mode.height)).collect();
    sizes.push(now);
    sizes.sort_unstable_by_key(|size| Reverse(*size));
    sizes.dedup();
    while sizes.len() > MOST_SIZES {
        // The smallest go first, but for the one it's at.
        let last = sizes.iter().rposition(|size| *size != now).unwrap_or(0);
        sizes.remove(last);
    }
    sizes
}

/// The rates the display lists at its size, the fastest first, the one it's
/// at among them; every rate it has where the size is one of its own.
fn rates(modes: &[Mode], now: Mode) -> Vec<u32> {
    let mut rates: Vec<_> = modes
        .iter()
        .filter(|mode| (mode.width, mode.height) == (now.width, now.height))
        .map(|mode| mode.hz)
        .collect();
    if rates.len() < 2 {
        rates.extend(modes.iter().map(|mode| mode.hz));
    }
    rates.push(now.hz);
    rates.sort_unstable_by_key(|hz| Reverse(*hz));
    rates.dedup();
    rates
}

/// What a pick in the tray's menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayPick {
    Title,
    Add,
    RemoveLast,
    Startup,
    Restore,
    Fallback,
    KeepScreenOn,
    /// By its code.
    Language(&'static str),
    Update,
    Exit,
}

/// How what the tray's menu shows stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Standing {
    /// KWin is there to add displays.
    pub adds: bool,
    /// There is a display to remove.
    pub any: bool,
    /// None where the desktop starts only what its own configuration names.
    pub startup: Option<bool>,
    pub restore: bool,
    pub fallback: bool,
    pub keep_screen_on: bool,
    /// GitHub is being asked for a newer version.
    pub checking: bool,
}

pub fn tray(standing: Standing) -> Vec<Entry<TrayPick>> {
    let startup = |on| Entry::pick(t("t_run_on_startup"), TrayPick::Startup).ticked(on);
    let mut options = Vec::from_iter(standing.startup.map(startup));
    options.extend([
        Entry::pick(t("t_restore_displays"), TrayPick::Restore).ticked(standing.restore),
        Entry::Line,
        Entry::pick(t("t_fallback_display"), TrayPick::Fallback).ticked(standing.fallback),
        Entry::pick(t("t_keep_screen_on"), TrayPick::KeepScreenOn).ticked(standing.keep_screen_on),
    ]);
    let languages = i18n::languages()
        .into_iter()
        .map(|(code, name)| {
            Entry::pick(name, TrayPick::Language(code)).ticked(code == i18n::current())
        })
        .collect();
    vec![
        Entry::pick(super::TITLE, TrayPick::Title),
        Entry::Line,
        Entry::pick(t("t_add_display"), TrayPick::Add).enabled(standing.adds),
        Entry::pick(t("t_remove_last_display"), TrayPick::RemoveLast).enabled(standing.any),
        Entry::Line,
        Entry::below(t("t_options"), options),
        Entry::below(t("t_language"), languages),
        Entry::pick(t("t_check_for_update"), TrayPick::Update).enabled(!standing.checking),
        Entry::Line,
        Entry::pick(t("t_exit"), TrayPick::Exit),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use vdd_desktop::Scales;

    const fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz }
    }

    #[test]
    fn lists_each_size_once_with_the_one_in_use() {
        let modes = [
            mode(1920, 1080, 144),
            mode(1920, 1080, 60),
            mode(3840, 2160, 60),
        ];
        let phone = mode(1284, 2778, 120);
        assert_eq!(
            sizes(&modes, phone),
            [(3840, 2160), (1920, 1080), (1284, 2778)]
        );
        let many: Vec<Mode> = (0..40).map(|n| mode(1000 + n, 800, 60)).collect();
        let small = mode(640, 480, 60);
        let listed = sizes(&many, small);
        assert_eq!(listed.len(), MOST_SIZES);
        assert_eq!((listed[0], listed[15]), ((1039, 800), (640, 480)));
    }

    #[test]
    fn lists_the_rates_of_the_size_in_use() {
        let modes = [
            mode(1920, 1080, 60),
            mode(1920, 1080, 144),
            mode(3840, 2160, 30),
        ];
        assert_eq!(rates(&modes, mode(1920, 1080, 60)), [144, 60]);
        assert_eq!(rates(&modes, mode(1920, 1080, 75)), [144, 75, 60]);
        // A size of its own has the rates the others have.
        assert_eq!(rates(&modes, mode(1284, 2778, 120)), [144, 120, 60, 30]);
    }

    #[test]
    fn greys_out_what_cannot_be() {
        let offer = Offer {
            modes: vec![mode(1920, 1080, 60)],
            only_rate: None,
            scales: None,
        };
        let mut one = VirtualDisplay {
            driver: DriverKind::Kwin,
            index: 1,
            device_name: "Virtual-ParsecDisplay-1".into(),
            number: 1,
            monitor_id: String::new(),
            active: true,
            primary: true,
            mode: Some(mode(1920, 1080, 60)),
            orientation: Orientation::Landscape,
            hdr: None,
            restore: None,
            monitor_name: Some("Desk".into()),
        };
        let enabled = |entries: &[Entry<Pick>], wanted: Pick| {
            entries.iter().any(
                |entry| matches!(entry, Entry::Pick { pick, enabled: true, .. } if *pick == wanted),
            )
        };
        let menu = display(&one, &offer);
        assert_eq!(menu[0], Entry::title("Desk"));
        assert!(!enabled(&menu, Pick::Primary), "it is already");
        assert!(enabled(&menu, Pick::Screenshot));
        // Turned off, it can still be renamed and removed.
        one.active = false;
        one.primary = false;
        let menu = display(&one, &offer);
        assert!(!enabled(&menu, Pick::Primary) && !enabled(&menu, Pick::Screenshot));
        assert!(enabled(&menu, Pick::Rename) && enabled(&menu, Pick::Remove));
        assert!(matches!(menu[3], Entry::Below { enabled: false, .. }));
        // GNOME has no names for them.
        one.driver = DriverKind::Mutter;
        let menu = display(&one, &offer);
        assert!(!enabled(&menu, Pick::Rename) && enabled(&menu, Pick::Remove));
        // Hyprland neither, nor a primary monitor, nor settings for the scale.
        one.driver = DriverKind::Hyprland;
        one.device_name = "ParsecDisplay-1".into();
        one.monitor_name = Some(one.device_name.clone());
        one.active = true;
        let scales = Scales {
            now: Scale::DOUBLE,
            offered: vec![Scale::PLAIN, Scale::DOUBLE],
        };
        let offer = Offer {
            scales: Some(scales),
            ..offer
        };
        let menu = display(&one, &offer);
        assert!(!enabled(&menu, Pick::Primary) && !enabled(&menu, Pick::Rename));
        assert_eq!(menu[..2], [Entry::title("ParsecDisplay-1"), Entry::Line]);
        let Entry::Below { entries, .. } = &menu[5] else {
            panic!("the scales come after the orientation");
        };
        let ticked = |entry: &Entry<Pick>| {
            matches!(
                entry,
                Entry::Pick {
                    ticked: Some(true),
                    ..
                }
            )
        };
        assert!(!ticked(&entries[0]) && ticked(&entries[1]));
    }

    #[test]
    fn offers_to_run_on_startup_where_that_works() {
        let first = |startup| {
            let menu = tray(Standing {
                startup,
                ..Standing::default()
            });
            let below = menu.into_iter().find_map(|entry| match entry {
                Entry::Below { words, entries, .. } if words == t("t_options") => Some(entries),
                _ => None,
            });
            below.unwrap().swap_remove(0)
        };
        let startup = |on| Entry::pick(t("t_run_on_startup"), TrayPick::Startup).ticked(on);
        assert_eq!(first(Some(true)), startup(true));
        assert_eq!(first(Some(false)), startup(false));
        assert!(matches!(
            first(None),
            Entry::Pick {
                pick: TrayPick::Restore,
                ..
            }
        ));
    }
}

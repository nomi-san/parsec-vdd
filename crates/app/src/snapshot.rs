//! Debug builds only: the window drawn into a picture file with no window at
//! all, to check its look without touching the desktop:
//!
//! `ParsecDisplay --snapshot FILE [--page parsec|idd] [--lang CODE] [--scale S]
//! [--driver parsec|idd] [--installing] [--rename TEXT] [--tiles] [--for-all]
//! [--elsewhere]`
//!
//! `--driver` draws it as with new displays going on that driver, whatever the
//! settings say: the add button greyed out, or offering to install, and with
//! `--installing` as while the app installs what that driver needs. `--rename`
//! draws the rename box over it, for display 2, with TEXT typed. `--tiles`
//! draws sample displays in place of the real ones (`sample_tiles`),
//! `--for-all` ticks the settings page's box for direct frames, and
//! `--elsewhere` draws it as over Remote Desktop.

use egui::{Pos2, Rect, ViewportId};
use egui_directx11::Renderer;
use vdd_core::{DriverKind, Mode, Orientation, VirtualDisplay};

use crate::assets::Textures;
use crate::gfx::Offscreen;
use crate::home::{self, SIZE};
use crate::menus::Target;
use crate::page::Page;
use crate::rename::Rename;
use crate::{drivers, prefs};

pub fn run(args: &[String]) -> i32 {
    match snapshot(args) {
        Ok(file) => {
            println!("Saved {file}");
            0
        }
        Err(error) => {
            println!("Error: {error}");
            1
        }
    }
}

fn snapshot(args: &[String]) -> Result<String, String> {
    let mut file = None;
    let mut tab = None;
    let mut lang = None;
    let mut chosen = None;
    let mut scale = 1.0f32;
    let mut renaming = None;
    let mut tiles = false;
    let mut installing = false;
    let mut for_all = false;
    let mut elsewhere = false;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let mut value = || {
            words
                .next()
                .cloned()
                .ok_or(format!("Missing a value after {word}"))
        };
        match word.as_str() {
            "--page" => tab = Some(DriverKind::parse(&value()?).ok_or("Unknown page")?),
            "--tiles" => tiles = true,
            "--installing" => installing = true,
            "--for-all" => for_all = true,
            "--elsewhere" => elsewhere = true,
            "--lang" => lang = Some(value()?),
            "--driver" => chosen = Some(DriverKind::parse(&value()?).ok_or("Unknown driver")?),
            "--scale" => scale = value()?.parse().map_err(|_| "Bad scale")?,
            "--rename" => {
                let mut rename = Rename::new(
                    Target {
                        driver: DriverKind::Idd,
                        index: 0,
                    },
                    2,
                    "OpenParsecVDA",
                );
                rename.ask.text = value()?;
                renaming = Some(rename);
            }
            other => file = Some(other.to_string()),
        }
    }
    let file = file.ok_or("Missing the file to save")?;
    crate::i18n::set(lang.as_deref().unwrap_or(prefs::language()));

    let width = (SIZE.x * scale).round() as u32;
    let height = (SIZE.y * scale).round() as u32;
    let gfx = Offscreen::new(width, height)?;
    let mut renderer = Renderer::new(&gfx.device).map_err(|error| error.to_string())?;
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::view::system_fonts());
    let textures = Textures::load(&ctx);
    let installing = installing.then(|| chosen.unwrap_or_else(drivers::preferred));
    let mut model = crate::app::model_for(chosen, installing);
    if tiles {
        model.displays = sample_tiles();
        model.scales = vec![100, 100, 150, 100];
    }
    if elsewhere {
        model.elsewhere = true;
        for display in &mut model.displays {
            display.active = false;
            display.primary = false;
        }
    }
    let mut page = tab.map(|tab| {
        let mut page = Page::new(model.installed(), drivers::preferred());
        page.tab = tab;
        page.idd.frames_for_all |= for_all;
        page
    });
    // Twice: the first frame brings the fonts' atlas.
    for _ in 0..2 {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZE)),
            ..Default::default()
        };
        if let Some(info) = input.viewports.get_mut(&ViewportId::ROOT) {
            info.native_pixels_per_point = Some(scale);
        }
        let (mut actions, mut page_actions, mut rename_actions) =
            (Vec::new(), Vec::new(), Vec::new());
        let output = ctx.run_ui(input, |ui| {
            let covered = page.is_some() || renaming.is_some();
            home::show(ui, &textures, &model, covered, &mut actions);
            if let Some(page) = page.as_mut() {
                page.show(ui, &textures, &mut page_actions);
            }
            if let Some(rename) = renaming.as_mut() {
                rename.show(ui, &mut rename_actions);
            }
            home::close(ui, &mut actions);
        });
        let (output, _, _) = egui_directx11::split_output(output);
        gfx.clear([0.0, 0.0, 0.0, 1.0]);
        renderer
            .render(&gfx.context, &gfx.target, &ctx, output)
            .map_err(|error| error.to_string())?;
    }

    crate::screenshot::save(file.as_ref(), width, height, &gfx.read()?)?;
    Ok(file)
}

/// One of Parsec VDD's displays, then three of ours: both drivers' tiles, so
/// each names its driver, the third with the most a tile's top line holds, as
/// the primary display with HDR on, turned 270 degrees, and the last one off.
fn sample_tiles() -> Vec<VirtualDisplay> {
    let display = |driver, index, number: u32, primary, hdr, orientation| VirtualDisplay {
        driver,
        index,
        device_name: format!(r"\\.\DISPLAY{}", number + 8),
        number,
        monitor_id: String::new(),
        active: true,
        primary,
        mode: Some(Mode {
            width: 1920,
            height: 1080,
            hz: 60,
        }),
        orientation,
        hdr,
        restore: None,
        monitor_name: None,
    };
    let mut off = display(DriverKind::Idd, 2, 5, false, None, Orientation::Landscape);
    off.active = false;
    vec![
        display(
            DriverKind::Parsec,
            0,
            2,
            false,
            None,
            Orientation::Landscape,
        ),
        display(
            DriverKind::Idd,
            0,
            3,
            false,
            Some(false),
            Orientation::Landscape,
        ),
        display(
            DriverKind::Idd,
            1,
            4,
            true,
            Some(true),
            Orientation::PortraitFlipped,
        ),
        off,
    ]
}

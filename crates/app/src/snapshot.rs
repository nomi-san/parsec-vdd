//! Debug builds only: the window drawn into a picture file with no window at
//! all, to check its look without touching the desktop:
//!
//! `ParsecDisplay --snapshot FILE [--page parsec|lowlat] [--lang CODE] [--scale S]`

use egui::{Pos2, Rect, ViewportId};
use egui_directx11::Renderer;
use vdd_core::DriverKind;

use crate::assets::Textures;
use crate::gfx::Offscreen;
use crate::home::{self, SIZE};
use crate::page::Page;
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
    let mut scale = 1.0f32;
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
            "--lang" => lang = Some(value()?),
            "--scale" => scale = value()?.parse().map_err(|_| "Bad scale")?,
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
    let model = crate::app::model();
    let mut page = tab.map(|tab| {
        let tabs = DriverKind::ALL
            .into_iter()
            .filter(|kind| model.adders.contains(kind))
            .collect();
        let mut page = Page::new(tabs, drivers::preferred());
        page.tab = tab;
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
        let (mut actions, mut page_actions) = (Vec::new(), Vec::new());
        let output = ctx.run_ui(input, |ui| {
            home::show(ui, &textures, &model, page.is_some(), &mut actions);
            if let Some(page) = page.as_mut() {
                page.show(ui, &textures, &mut page_actions);
            }
            home::close(ui, &mut actions);
        });
        let (output, _, _) = egui_directx11::split_output(output);
        gfx.clear([0.0, 0.0, 0.0, 1.0]);
        renderer
            .render(&gfx.context, &gfx.target, &ctx, output)
            .map_err(|error| error.to_string())?;
    }

    let rgba = gfx.read()?;
    let out = std::fs::File::create(&file).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(out), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&rgba))
        .map_err(|error| error.to_string())?;
    Ok(file)
}

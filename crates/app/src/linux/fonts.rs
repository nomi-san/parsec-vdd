//! The desktop's own font, as fontconfig finds it. egui brings none, and
//! this one has the letters of the person's language.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

use crate::home::SEMIBOLD;
use crate::i18n;

/// The fonts for the language in use; an error where there is none at all.
pub fn system() -> Result<FontDefinitions, String> {
    let mut fonts = FontDefinitions::empty();
    let mut load = |name: &str, wanted: &str| -> Option<String> {
        let (path, face) = find(wanted)?;
        let mut data = FontData::from_owned(std::fs::read(path).ok()?);
        data.index = face;
        fonts.font_data.insert(name.into(), Arc::new(data));
        Some(name.to_string())
    };
    let regular = load("regular", "sans-serif");
    let bold = load("semibold", "sans-serif:semibold");
    // The desktop's font seldom has these.
    let chinese = (i18n::current() == "zh")
        .then(|| load("chinese", "Noto Sans CJK SC,sans-serif:lang=zh-cn"))
        .flatten();
    let family = |first: [&Option<String>; 2]| -> Vec<String> {
        let names = first.into_iter().chain([&chinese]);
        names.flatten().cloned().collect()
    };
    let (regular, semibold) = (family([&regular, &None]), family([&bold, &regular]));
    if regular.is_empty() {
        return Err("fontconfig finds no font.".into());
    }
    for all in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(all, regular.clone());
    }
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), semibold);
    Ok(fonts)
}

/// The file of the font fontconfig has for a pattern, and which of its faces.
fn find(pattern: &str) -> Option<(String, u32)> {
    let format = ["-f", "%{file}\n%{index}", pattern];
    let found = Command::new("fc-match").args(format).output().ok()?;
    parse(&String::from_utf8(found.stdout).ok()?)
}

fn parse(found: &str) -> Option<(String, u32)> {
    let (path, face) = found.trim().split_once('\n')?;
    // Above the face is which variation of it, which egui has no word for.
    let face = face.trim().parse::<u32>().ok()? & 0xffff;
    let known = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    let known = ["ttf", "otf", "ttc", "otc"].contains(&known.as_str());
    known.then(|| (path.to_string(), face))
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn reads_what_fontconfig_found() {
        let one = |path: &str, face| Some((path.to_string(), face));
        assert_eq!(parse("/a/Noto Sans.ttf\n0"), one("/a/Noto Sans.ttf", 0));
        assert_eq!(parse("/a/CJK.ttc\n2\n"), one("/a/CJK.ttc", 2));
        assert_eq!(parse("/a/Var.ttf\n262144"), one("/a/Var.ttf", 0));
        assert_eq!(parse("/a/old.pfb\n0"), None, "no kind egui reads");
        assert_eq!(parse(""), None);
    }
}

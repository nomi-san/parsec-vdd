//! A person's choices: the app's own beside `vdd`'s in the settings file, and
//! starting with the session through the desktop's autostart folder.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use log::{info, warn};
use vdd_core::settings::{self, Settings, write_aside};
use vdd_desktop::service;
use vdd_session::{entry, folders};

use super::APP;
use crate::i18n;

const LANGUAGE: &str = "language";
const KEEP_SCREEN_ON: &str = "keep-screen-on";
/// `vdd`'s unit, which `vdd service install` turns on.
const UNIT: &str = "parsec-display.service";

/// The language chosen, else the session's where there is a file for it, else
/// English.
pub fn language() -> &'static str {
    let session = || {
        // As the system reads them: the first that is set counts.
        let names = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter();
        let set = names.filter_map(|name| std::env::var(name).ok());
        set.into_iter().find(|value| !value.is_empty())
    };
    settings::get(LANGUAGE)
        .and_then(|code| known(&code))
        .or_else(|| known(&session()?))
        .unwrap_or("en")
}

/// The language a code or a locale names, such as `vi_VN.UTF-8`.
fn known(locale: &str) -> Option<&'static str> {
    let code = locale.split(['_', '.', '@']).next()?;
    let mut languages = i18n::languages().into_iter();
    languages.find_map(|(known, _)| (known == code).then_some(known))
}

pub fn set_language(code: &str) {
    save(LANGUAGE, code);
}

pub fn keep_screen_on() -> bool {
    settings::get(KEEP_SCREEN_ON).as_deref() == Some(settings::on_off(true))
}

pub fn set_keep_screen_on(on: bool) {
    save(KEEP_SCREEN_ON, settings::on_off(on));
}

/// Turn one of `vdd`'s settings on or off.
pub fn set(key: &str, on: bool) {
    save(key, settings::on_off(on));
}

fn save(key: &str, value: &str) {
    match settings::set(key, value) {
        Ok(()) => info!("Set {key} to {value}"),
        Err(error) => warn!("Can't save {key}: {error}"),
    }
}

fn autostart() -> Option<PathBuf> {
    folders::config().map(|root| root.join("autostart").join(format!("{APP}.desktop")))
}

pub fn run_on_startup() -> bool {
    autostart().is_some_and(|path| path.is_file())
}

pub fn set_run_on_startup(on: bool) {
    let done = match autostart() {
        None => Err(io::Error::other("this user has no home folder")),
        Some(path) if on => start_from(&path),
        Some(path) => std::fs::remove_file(path),
    };
    match done {
        Ok(()) => info!("Run on startup: {}", settings::on_off(on)),
        Err(error) => warn!("Can't change what runs on startup: {error}"),
    }
}

/// Have the session start this very program, where one is started and the app
/// was moved since.
pub fn refresh_run_on_startup() {
    if let Some(path) = autostart().filter(|path| path.is_file())
        && let Err(error) = start_from(&path)
    {
        warn!("Can't bring what runs on startup up to date: {error}");
    }
}

fn start_from(path: &Path) -> io::Result<()> {
    let program = std::env::current_exe()?;
    let text = startup(&program)
        .ok_or_else(|| io::Error::other(format!("{} has odd letters in it", program.display())))?;
    if std::fs::read_to_string(path).is_ok_and(|now| now == text) {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(folder)?;
    write_aside(folder, path, &text)
}

fn startup(program: &Path) -> Option<String> {
    let exec = entry::exec(program)?;
    Some(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ParsecDisplay\n\
         Exec={exec} -silent\n\
         Icon={APP}\n"
    ))
}

/// Have `vdd` start at each sign-in, where a setting wants it to and it
/// doesn't yet: to bring back displays, and for the fallback one, which it
/// sees to from now on.
pub fn serve() {
    let settings = Settings::load();
    if !settings.restore && !settings.fallback {
        return;
    }
    let quiet = |program: &Path, args: &[&str]| {
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::null());
        command.output()
    };
    let systemctl = ["--user", "is-enabled", "--quiet", UNIT];
    let there = quiet(Path::new("systemctl"), &systemctl);
    let there = there.is_ok_and(|output| output.status.success());
    // One that had nothing to keep has ended since the sign-in: installing it
    // starts it again.
    if there && (!settings.fallback || service::runs()) {
        return;
    }
    let installed = std::env::current_exe()
        .map(|program| program.with_file_name("vdd"))
        .and_then(|vdd| quiet(&vdd, &["service", "install"]));
    match installed {
        Ok(output) if output.status.success() => info!("vdd starts at sign-in from now on"),
        Ok(output) => {
            let why = String::from_utf8_lossy(&output.stderr);
            warn!("vdd won't start at sign-in: {}", why.trim());
        }
        Err(error) => warn!("Can't run vdd to have it start at sign-in: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_language_from_a_code_or_a_locale() {
        assert_eq!(known("vi"), Some("vi"));
        assert_eq!(known("vi_VN.UTF-8"), Some("vi"));
        assert_eq!(known("zh_CN"), Some("zh"));
        assert_eq!(known("C.UTF-8"), None);
        assert_eq!(known(""), None);
    }

    #[test]
    fn starts_silent_with_the_session() {
        let text = startup(Path::new("/opt/My apps/ParsecDisplay")).unwrap();
        assert!(text.contains("\nExec=\"/opt/My apps/ParsecDisplay\" -silent\n"));
        assert_eq!(startup(Path::new("/a%b/ParsecDisplay")), None);
    }
}

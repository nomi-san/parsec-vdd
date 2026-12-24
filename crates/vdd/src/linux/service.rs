//! `vdd service`: the `vdd` in the background that has the displays, started
//! by the first command that needs it, and with `vdd service install` at each
//! sign-in too, by systemd.

use std::path::Path;
use std::process::{Command, Stdio};

use vdd_core::settings;
use vdd_core::settings::{Settings, write_aside};
use vdd_desktop::{About, Desktop, service, unit};
use vdd_session::{entry, folders, logfile};

const LOG: &str = "vdd.log";
/// How many of the log's last lines the status shows.
const LINES: usize = 10;

const USAGE: &str = "\
vdd service install  - Start vdd at each sign-in, to bring back the displays there
                        were at the last sign-out and to run the fallback display
            remove   - Stop it, its displays with it, and start it no more
            status   - Show whether it runs, and its latest log lines
            run      - Be the vdd in the background, as systemd starts it; with
                        --restore, bring back the last displays first";

pub fn main(args: &[String]) -> Result<(), String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["install"] => install(),
        ["remove" | "uninstall"] => remove(),
        ["status"] => status(),
        ["run"] => run(false),
        ["run", "--restore"] => run(true),
        [] => {
            say!("{USAGE}");
            Ok(())
        }
        _ => Err(format!(
            "Invalid service command '{}'.\n{USAGE}",
            args.join(" ")
        )),
    }
}

fn run(restore: bool) -> Result<(), String> {
    // Whatever becomes of the terminal it was started from.
    vdd_session::detach();
    logfile::install(LOG);
    log::info!("vdd {} begins", env!("CARGO_PKG_VERSION"));
    let ended = service::run(restore);
    match &ended {
        Ok(()) => log::info!("vdd ends"),
        Err(why) => log::error!("vdd ends: {why}"),
    }
    ended
}

fn install() -> Result<(), String> {
    turn_on()?;
    // Until the next sign-in there is only the fallback display to run.
    if Settings::load().fallback && !service::runs() {
        systemctl(&["start", unit::NAME])?;
    }
    let Some(desktop) = silent() else {
        say!("From the next sign-in on, vdd starts by itself and brings back your displays.");
        return Ok(());
    };
    let program = vdd_session::program().map_err(|error| error.to_string())?;
    let program = entry::exec(&program).unwrap_or_else(|| program.display().to_string());
    let in_lua = |config: &Path| config.join("hypr/hyprland.lua").exists();
    // From 0.55 on that is the one it reads, whatever else is there.
    let version = desktop.version.as_deref().unwrap_or_default();
    let lua = !version.starts_with("0.53")
        && !version.starts_with("0.54")
        && folders::config().is_some_and(|config| in_lua(&config));
    let (file, line) = at_sign_in(&program, lua);
    say!("{desktop} does not tell systemd when you sign in, so systemd can't start vdd then.");
    say!("To have your displays back, add this line to ~/.config/hypr/{file}:");
    say!("  {line}");
    Ok(())
}

/// What has Hyprland itself start the `vdd` at `program`: a file of its
/// configuration, and a line for it.
fn at_sign_in(program: &str, lua: bool) -> (&'static str, String) {
    let command = format!("{program} service run --restore");
    if lua {
        let line = format!("hl.on(\"hyprland.start\", function() hl.exec_cmd('{command}') end)");
        ("hyprland.lua", line)
    } else {
        ("hyprland.conf", format!("exec-once = {command}"))
    }
}

/// The desktop that runs, where it doesn't tell systemd of its sessions, as
/// Hyprland doesn't before 0.57: nothing starts `vdd` then.
fn silent() -> Option<About> {
    let about = Desktop.about().ok()?;
    let told = systemctl(&["is-active", "--quiet", "graphical-session.target"]);
    told.is_err().then_some(about)
}

/// Have systemd start `vdd` at each sign-in: a package's, else this very one.
fn turn_on() -> Result<(), String> {
    let own = unit::own().ok_or("This user has no home folder.")?;
    // It would hide a package's, which is as good and is updated with it.
    delete(&own)?;
    systemctl(&["daemon-reload"])?;
    if !known() {
        let program = vdd_session::program().map_err(|error| error.to_string())?;
        let unit = unit::text(&program).ok_or_else(|| {
            format!(
                "{} is no path systemd can be given: move vdd to a folder with a plain name.",
                program.display()
            )
        })?;
        write(&own, &unit)?;
        systemctl(&["daemon-reload"])?;
    }
    // Anew, as it may be turned on for one that was elsewhere.
    systemctl(&["reenable", unit::NAME])
}

/// Have each sign-in start this very `vdd`, where it starts one that was moved
/// since, or gave way to a package.
pub fn refresh() {
    let another = vdd_session::program().is_ok_and(|program| unit::starts_another(&program));
    if another
        && enabled()
        && let Err(why) = turn_on()
    {
        eprintln!("The next sign-in would start another vdd: {why}");
    }
}

fn remove() -> Result<(), String> {
    systemctl(&["disable", "--now", unit::NAME])?;
    // Hyprland's outlive the vdd that had them.
    Desktop.remove_left().map_err(|error| error.to_string())?;
    if let Some(own) = unit::own() {
        delete(&own)?;
    }
    systemctl(&["daemon-reload"])?;
    say!("vdd no longer starts at sign-in.");
    Ok(())
}

fn status() -> Result<(), String> {
    let yes = |yes: bool| if yes { "yes" } else { "no" };
    let enabled = enabled();
    match silent().filter(|_| enabled) {
        Some(desktop) => say!("Starts at sign-in: not by systemd on {desktop}"),
        None => say!("Starts at sign-in: {}", yes(enabled)),
    }
    say!("Runs now: {}", yes(service::runs()));
    if let Ok(displays) = Desktop.displays() {
        say!("Displays: {}", displays.len());
    }
    let settings = Settings::load();
    say!("Restore displays: {}", settings::on_off(settings.restore));
    say!("Fallback display: {}", settings::on_off(settings.fallback));
    if let Some(file) = settings::file() {
        say!("Settings: {}", file.display());
    }
    let Some(path) = logfile::path(LOG) else {
        return Ok(());
    };
    say!("Log: {}", path.display());
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    for line in &lines[lines.len().saturating_sub(LINES)..] {
        say!("  {line}");
    }
    Ok(())
}

fn enabled() -> bool {
    systemctl(&["is-enabled", "--quiet", unit::NAME]).is_ok()
}

/// Whether systemd has a unit for it from anywhere.
fn known() -> bool {
    let shown = Command::new("systemctl")
        .args(["--user", "show", "--property=FragmentPath", "--value"])
        .arg(unit::NAME)
        .envs(folders::runtime().map(|folder| ("XDG_RUNTIME_DIR", folder)))
        .output();
    shown.is_ok_and(|shown| !shown.stdout.trim_ascii().is_empty())
}

fn delete(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("Can't remove {}: {error}.", path.display()))
        }
        _ => Ok(()),
    }
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    let written = path.parent().map(|folder| {
        std::fs::create_dir_all(folder)?;
        write_aside(folder, path, text)
    });
    match written {
        Some(Err(error)) => Err(format!("Can't write {}: {error}.", path.display())),
        _ => Ok(()),
    }
}

/// Have systemd do something for this user, and say what it says when it
/// doesn't.
fn systemctl(args: &[&str]) -> Result<(), String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        // A shell over SSH may lack it.
        .envs(folders::runtime().map(|folder| ("XDG_RUNTIME_DIR", folder)))
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let why = String::from_utf8_lossy(&output.stderr);
            Err(format!("systemctl {}: {}", args.join(" "), why.trim()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(
            "This system has no systemd. Have your desktop run 'vdd service run --restore' at \
             sign-in instead."
                .into(),
        ),
        Err(error) => Err(format!("Can't run systemctl: {error}.")),
    }
}

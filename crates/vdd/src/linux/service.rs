//! `vdd service`: the `vdd` in the background that has the displays, started
//! by the first command that needs it, and with `vdd service install` at each
//! sign-in too, by systemd.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use vdd_core::settings;
use vdd_core::settings::{Settings, write_aside};
use vdd_desktop::Desktop;
use vdd_desktop::service::{self, SERVICE};
use vdd_session::bus::{self, Bus, Out};
use vdd_session::{folders, logfile};

const UNIT: &str = "parsec-display.service";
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

/// The files of one person's own service, where no package brought one.
struct Files {
    /// What systemd starts.
    unit: PathBuf,
    /// What has the bus start it, through systemd, for a command that comes
    /// when it isn't running.
    activation: PathBuf,
}

impl Files {
    fn of_this_user() -> Result<Self, String> {
        let (Some(config), Some(data)) = (folders::config(), folders::data()) else {
            return Err("This user has no home folder.".into());
        };
        Ok(Self {
            unit: config.join("systemd/user").join(UNIT),
            activation: data
                .join("dbus-1/services")
                .join(format!("{}.service", SERVICE.name)),
        })
    }
}

fn install() -> Result<(), String> {
    let files = Files::of_this_user()?;
    // A package's own is as good, and is updated with it.
    if !known_elsewhere(&files.unit) {
        let program = std::env::current_exe().map_err(|error| error.to_string())?;
        let program = quoted(&program).ok_or_else(|| {
            format!(
                "{} is no path systemd can be given: move vdd to a folder with a plain name.",
                program.display()
            )
        })?;
        write(&files.unit, &unit(&program))?;
        write(&files.activation, &activation(&program))?;
        systemctl(&["daemon-reload"])?;
        // So that the bus knows it now. It reads the folder at its next start.
        if let Ok(mut bus) = Bus::open() {
            let _ = bus.call(
                bus::DAEMON,
                "ReloadConfig",
                &Out::default(),
                std::time::Duration::from_secs(5),
            );
        }
    }
    systemctl(&["enable", UNIT])?;
    // Until the next sign-in there is only the fallback display to run.
    if Settings::load().fallback && !service::runs() {
        systemctl(&["start", UNIT])?;
    }
    say!("From the next sign-in on, vdd starts by itself and brings back your displays.");
    Ok(())
}

fn remove() -> Result<(), String> {
    let files = Files::of_this_user()?;
    systemctl(&["disable", "--now", UNIT])?;
    for path in [&files.unit, &files.activation] {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("Can't remove {}: {error}.", path.display()));
            }
            _ => {}
        }
    }
    systemctl(&["daemon-reload"])?;
    say!("vdd no longer starts at sign-in.");
    Ok(())
}

fn status() -> Result<(), String> {
    let enabled = systemctl(&["is-enabled", "--quiet", UNIT]).is_ok();
    let yes = |yes: bool| if yes { "yes" } else { "no" };
    say!("Starts at sign-in: {}", yes(enabled));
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

/// Whether systemd has the unit from another place than this person's folder,
/// as from a package.
fn known_elsewhere(own: &Path) -> bool {
    let shown = Command::new("systemctl")
        .args(["--user", "show", "--property=FragmentPath", "--value", UNIT])
        .envs(folders::runtime().map(|folder| ("XDG_RUNTIME_DIR", folder)))
        .output();
    let Ok(shown) = shown else {
        return false;
    };
    let path = String::from_utf8_lossy(&shown.stdout);
    let path = path.trim();
    !path.is_empty() && Path::new(path) != own
}

fn unit(program: &str) -> String {
    format!(
        "[Unit]\n\
         Description=ParsecDisplay's virtual displays\n\
         PartOf=graphical-session.target\n\
         After=graphical-session.target\n\
         \n\
         [Service]\n\
         ExecStart={program} service run --restore\n\
         Restart=on-failure\n\
         RestartSec=1\n\
         \n\
         [Install]\n\
         WantedBy=graphical-session.target\n"
    )
}

fn activation(program: &str) -> String {
    format!(
        "[D-BUS Service]\n\
         Name={}\n\
         Exec={program} service run --restore\n\
         SystemdService={UNIT}\n",
        SERVICE.name
    )
}

/// A path as both kinds of file take it, in quotes where it has spaces: none
/// where it holds what either reads as something else.
fn quoted(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    let read_otherwise = ['"', '\'', '\\', '$', '%', ';'];
    if path.contains(read_otherwise) || path.contains(char::is_control) {
        return None;
    }
    Some(if path.contains(' ') {
        format!("\"{path}\"")
    } else {
        path.to_string()
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_paths_as_systemd_and_the_bus_read_them() {
        let quoted = |path: &str| quoted(Path::new(path));
        assert_eq!(quoted("/usr/bin/vdd").as_deref(), Some("/usr/bin/vdd"));
        assert_eq!(quoted("/a b/vdd").as_deref(), Some("\"/a b/vdd\""));
        for odd in ["/a%h/vdd", "/a$b/vdd", "/a'b/vdd", "/a\"b/vdd", "/a\nb/vdd"] {
            assert_eq!(quoted(odd), None, "{odd:?}");
        }
        let unit = unit("\"/a b/vdd\"");
        assert!(unit.contains("\nExecStart=\"/a b/vdd\" service run --restore\n"));
        assert!(activation("/usr/bin/vdd").contains("\nSystemdService=parsec-display.service\n"));
    }

    #[test]
    fn writes_what_a_package_brings() {
        let packaged = include_str!("../../../../setup/linux/parsec-display.service");
        assert_eq!(unit("/usr/bin/vdd"), packaged);
    }
}

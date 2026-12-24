//! This session's desktop, for whoever shows its virtual displays: they are
//! listed from the desktop itself, and added, changed and removed by the
//! `vdd` in the background ([`crate::service`]), which is started when there
//! is none.

use std::fmt;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vdd_core::{DriverKind, Error, Mode, ModeChange, Orientation, VirtualDisplay};
use vdd_hyprland::Scale;
use vdd_session::bus::{self, Bus, In, Out};
use vdd_session::{Fault, Picture, folders};

use crate::compositor::{Compositor, ELSEWHERE, connect};
use crate::keeper::Pace;
use crate::modes;
use crate::service::{
    self, ADD, EVERY, LIST, MAKE_PRIMARY, REMOVE, RENAME, SERVICE, SET_MODE, SET_SCALE, TURN,
};

/// How long a request may take: a first one also waits for the desktop to let
/// `vdd` in.
const WITHIN: Duration = Duration::from_secs(30);
/// How long a `vdd` just started may take to be on the bus.
const START_WITHIN: Duration = Duration::from_secs(10);

/// The desktop of this session, whichever it is.
#[derive(Debug, Clone, Copy)]
pub struct Desktop;

/// What makes the displays, and its version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub driver: DriverKind,
    pub version: Option<String>,
}

impl fmt::Display for About {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.driver.name())?;
        match &self.version {
            Some(version) => write!(f, " {version}"),
            None => Ok(()),
        }
    }
}

/// The modes to pick from for a display. [`Desktop::set_mode`] takes others
/// too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The largest first, and each once.
    pub modes: Vec<Mode>,
    /// The one rate it has, where the desktop gives it no other.
    pub only_rate: Option<u32>,
    /// None where the desktop has them in its own settings.
    pub scales: Option<Scales>,
}

/// The scales to pick from for a display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scales {
    pub now: Scale,
    /// The smallest first, and each once.
    pub offered: Vec<Scale>,
}

impl Scales {
    /// What other desktops offer, as near as a display at this mode gets, and
    /// the one it has.
    pub(crate) fn new(now: Scale, mode: Mode) -> Self {
        let usual = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0].into_iter();
        let usual = usual.filter_map(Scale::new);
        let mut offered: Vec<_> = usual.map(|scale| scale.fitting(mode)).collect();
        offered.push(now);
        offered.sort_unstable();
        offered.dedup();
        Self { now, offered }
    }
}

impl Offer {
    pub(crate) fn new(mut modes: Vec<Mode>, only_rate: Option<u32>) -> Self {
        modes.sort_by_key(|mode| std::cmp::Reverse((mode.width, mode.height, mode.hz)));
        modes.dedup();
        Self {
            modes,
            only_rate,
            scales: None,
        }
    }
}

impl Desktop {
    /// Which one this is, or why it has no virtual displays for us.
    pub fn about(&self) -> Result<About, Error> {
        let desktop = self.connect()?;
        Ok(About {
            driver: desktop.driver(),
            version: desktop.version(),
        })
    }

    /// Its virtual displays, by number.
    pub fn displays(&self) -> Result<Vec<VirtualDisplay>, Error> {
        let mut desktop = self.connect()?;
        if let Some(displays) = desktop.displays().map_err(failed)? {
            return Ok(displays);
        }
        // One that nobody runs keeps none, and isn't started for that.
        if !service::runs() {
            return Ok(Vec::new());
        }
        match ask(LIST, &Out::default(), 0, false) {
            Ok(answer) => service::displays(&answer, desktop.driver())
                .ok_or_else(|| Error::Failed("vdd answered with something else.".into())),
            // It ended just then.
            Err(Error::NotFound(_)) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn offer(&self, display: &VirtualDisplay) -> Result<Offer, Error> {
        let offer = self.connect()?.offer(&display.device_name);
        offer.ok_or(Error::NotFound(display.index))
    }

    /// A picture of what a display shows, without the pointer.
    pub fn capture(&self, display: &VirtualDisplay) -> Result<Picture, Error> {
        let mut desktop = self.connect()?;
        desktop.capture(&display.device_name).map_err(failed)
    }

    /// Add a display, showing `name` where one is given: its number.
    pub fn add(&self, name: Option<&str>) -> Result<u32, Error> {
        // What the desktop can't needs no program in the background to say so.
        let desktop = self.connect()?;
        if name.is_some() && !desktop.driver().names_displays() {
            return Err(Error::Unnamed);
        }
        let mut body = Out::default();
        body.string(name.unwrap_or_default());
        let answer = ask(ADD, &body, 0, true)?;
        In::new(&answer)
            .u32()
            .ok_or_else(|| Error::Failed("vdd answered with no number.".into()))
    }

    pub fn remove(&self, number: u32) -> Result<(), Error> {
        // Windows has a display 0, and here that is no word for all of them.
        if number == EVERY {
            return Err(Error::NotFound(number));
        }
        let left = self.is_left(number);
        ask(REMOVE, Out::default().u32(number), number, left).map(drop)
    }

    /// Remove every display, with those that wait to come back.
    pub fn remove_all(&self) -> Result<(), Error> {
        let left = self.is_left(EVERY);
        match ask(REMOVE, Out::default().u32(EVERY), EVERY, left) {
            // Nobody keeps any.
            Err(Error::NotFound(_)) => Ok(()),
            removed => removed.map(drop),
        }
    }

    /// Remove the displays that a `vdd` left behind as it ended.
    pub fn remove_left(&self) -> Result<(), Error> {
        let Ok(mut desktop) = self.connect() else {
            return Ok(());
        };
        let left = desktop.lasting();
        if service::runs() || left.is_empty() {
            return Ok(());
        }
        desktop.remove_all(&left).map_err(failed)
    }

    /// Whether this display is there, be it that no `vdd` keeps it: Hyprland
    /// has them outlive one. The `vdd` that is started to be asked about it
    /// takes it over.
    fn is_left(self, number: u32) -> bool {
        self.connect().is_ok_and(|desktop| {
            let left = desktop.lasting();
            left.contains(&number) || (number == EVERY && !left.is_empty())
        })
    }

    pub fn set_mode(&self, display: &VirtualDisplay, change: ModeChange) -> Result<(), Error> {
        let mode = change.apply(display.mode.unwrap_or(modes::FIRST));
        let mut body = Out::default();
        body.u32(display.index)
            .u32(mode.width)
            .u32(mode.height)
            .u32(mode.hz);
        let left = self.is_left(display.index);
        ask(SET_MODE, &body, display.index, left).map(drop)
    }

    /// Set a display to a scale, or the nearest that its mode allows: the one
    /// it has then.
    pub fn set_scale(&self, display: &VirtualDisplay, to: Scale) -> Result<Scale, Error> {
        if display.driver != DriverKind::Hyprland {
            return Err(Error::Failed(ELSEWHERE.into()));
        }
        let mut body = Out::default();
        body.u32(display.index).u32(to.steps());
        let left = self.is_left(display.index);
        let answer = ask(SET_SCALE, &body, display.index, left)?;
        let set = In::new(&answer).u32().and_then(Scale::of_steps);
        set.ok_or_else(|| Error::Failed("vdd answered with no scale.".into()))
    }

    pub fn turn(&self, display: &VirtualDisplay, to: Orientation) -> Result<(), Error> {
        let mut body = Out::default();
        body.u32(display.index).u32(to as u32);
        let left = self.is_left(display.index);
        ask(TURN, &body, display.index, left).map(drop)
    }

    pub fn make_primary(&self, display: &VirtualDisplay) -> Result<(), Error> {
        let number = display.index;
        ask(MAKE_PRIMARY, Out::default().u32(number), number, false).map(drop)
    }

    /// Give a display a name the desktop shows, or its own again with none.
    pub fn rename(&self, display: &VirtualDisplay, name: Option<&str>) -> Result<(), Error> {
        if !display.driver.names_displays() {
            return Err(Error::Unnamed);
        }
        let mut body = Out::default();
        body.u32(display.index).string(name.unwrap_or_default());
        ask(RENAME, &body, display.index, false).map(drop)
    }

    fn connect(self) -> Result<Box<dyn Compositor>, Error> {
        let desktop = connect(Pace::USUAL).map_err(failed)?;
        desktop.ok_or(Error::NotInstalled)
    }
}

/// Follows the desktop's displays as they come, go and change.
#[derive(Debug)]
pub struct Watch(Box<dyn Compositor>);

impl Watch {
    pub fn open() -> Result<Self, Error> {
        Desktop.connect().map(Self)
    }

    /// Read what came, once [`vdd_session::wait`] says there is something.
    pub fn read(&mut self) -> Result<(), Fault> {
        self.0.read()
    }

    /// Whether anything changed since this was last asked.
    pub fn changed(&mut self) -> Result<bool, Fault> {
        self.0.catch_up()?;
        Ok(!self.0.take_events().is_empty())
    }
}

impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

fn failed(fault: Fault) -> Error {
    Error::Failed(fault.to_string())
}

/// Ask the `vdd` in the background for something about display `number`;
/// where there is none, `start` one, else there is no such display.
fn ask(member: &str, body: &Out, number: u32, start: bool) -> Result<Vec<u8>, Error> {
    let lost = |fault: bus::Fault| Error::Failed(format!("Can't ask vdd: {fault}."));
    let mut bus = Bus::open().map_err(lost)?;
    let mut started = false;
    loop {
        match bus.call(SERVICE, member, body, WITHIN) {
            Ok(answer) => return Ok(answer),
            Err(bus::Fault::Refused { name, .. }) if name == bus::UNKNOWN_SERVICE => {
                if !start {
                    return Err(Error::NotFound(number));
                }
                if started {
                    return Err(Error::Failed(
                        "The vdd in the background ended at once: see 'vdd service status'.".into(),
                    ));
                }
                launch(&mut bus)?;
                started = true;
            }
            Err(bus::Fault::Refused { name, text }) => {
                return Err(service::error(&name, text, number));
            }
            Err(fault) => return Err(lost(fault)),
        }
    }
}

/// Start `vdd` in the background, where the bus knows none to start itself,
/// and wait until it's there.
fn launch(bus: &mut Bus) -> Result<(), Error> {
    let program = program().map_err(|error| Error::Failed(format!("Can't find vdd: {error}.")))?;
    if !launch_with_session(&program) {
        quiet(&mut Command::new(&program))
            .args(RUN)
            .spawn()
            .map_err(|error| {
                Error::Failed(format!("Can't start {}: {error}.", program.display()))
            })?;
    }
    let deadline = Instant::now() + START_WITHIN;
    while Instant::now() < deadline {
        match bus.owned(SERVICE.name) {
            Ok(true) => return Ok(()),
            Ok(false) => std::thread::sleep(Duration::from_millis(20)),
            Err(fault) => return Err(Error::Failed(format!("Can't ask vdd: {fault}."))),
        }
    }
    Err(Error::Failed(
        "The vdd in the background didn't start: see 'vdd service status'.".into(),
    ))
}

/// What `vdd` is told to stay in the background.
const RUN: [&str; 2] = ["service", "run"];

/// Have systemd start `vdd` as a part of the desktop's session, which it ends
/// before the desktop itself. GNOME Shell may crash over a display that is
/// still there as it shuts down. False where systemd can't.
fn launch_with_session(program: &Path) -> bool {
    // What it finds the desktop, its bus and its own files by.
    const KNOWS: [&str; 7] = [
        "DBUS_SESSION_BUS_ADDRESS",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
    ];
    let known = KNOWS
        .iter()
        .filter(|name| std::env::var_os(name).is_some())
        .map(|name| format!("--setenv={name}"));
    let started = quiet(&mut Command::new("systemd-run"))
        .args(["--user", "--quiet", "--collect"])
        .arg("--description=ParsecDisplay's virtual displays")
        .arg("--property=PartOf=graphical-session.target")
        .arg("--property=After=graphical-session.target")
        .args(known)
        // A shell over SSH may lack it.
        .envs(folders::runtime().map(|folder| ("XDG_RUNTIME_DIR", folder)))
        .arg("--")
        .arg(program)
        .args(RUN)
        .status();
    started.is_ok_and(|status| status.success())
}

/// Have a program say and ask nothing.
fn quiet(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

/// The `vdd` to start: this program, or the one beside it.
fn program() -> std::io::Result<PathBuf> {
    let this = vdd_session::program()?;
    if this.file_name().is_some_and(|name| name == "vdd") {
        return Ok(this);
    }
    let beside = this.with_file_name("vdd");
    if beside.is_file() {
        Ok(beside)
    } else {
        Err(std::io::Error::other(format!(
            "there is none beside {}",
            this.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_the_scales_that_fit() {
        let offered = |now: f64, width, height| {
            let hz = 60;
            let scales = Scales::new(Scale::new(now).unwrap(), Mode { width, height, hz });
            let words = scales.offered.iter().map(Scale::to_string);
            words.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(
            offered(1.0, 1920, 1080),
            "100% 125% 150% 167% 200% 250% 300%"
        );
        assert_eq!(
            offered(1.0, 2560, 1440),
            "100% 125% 160% 167% 200% 250% 320%"
        );
        assert_eq!(offered(1.0, 1284, 2778), "100% 120% 150% 200% 300%");
        assert_eq!(offered(1.0, 1366, 768), "100% 200%");
        // One that a rule of the person's has set is among them.
        assert_eq!(offered(4.0, 1366, 768), "100% 200% 400%");
    }
}

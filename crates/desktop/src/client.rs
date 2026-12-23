//! KWin's virtual displays as a [`Driver`]: listed from KWin itself, and
//! added, changed and removed by the `vdd` in the background
//! ([`crate::service`]), which is started when there is none.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use vdd_core::{
    DeviceState, Driver, DriverKind, DriverStatus, Error, Gpu, GpuApplied, GpuTarget, Mode,
    ModeChange, Orientation, VirtualDisplay,
};
use vdd_kwin::{KWin, ONLY_RATE, Output};
use vdd_session::Fault;
use vdd_session::bus::{self, Bus, In, Out, Peer};
use vdd_session::folders;

use crate::kde::number_of;
use crate::record::Entry;
use crate::service::{self, ADD, REMOVE, RENAME, SERVICE, SET_MODE};
use crate::{MOST, modes, record, shown_name};

/// How long a request may take: a first one also waits for KWin to let `vdd`
/// in.
const WITHIN: Duration = Duration::from_secs(30);
/// How long a `vdd` just started may take to be on the bus.
const START_WITHIN: Duration = Duration::from_secs(10);

/// KWin.
#[derive(Debug, Clone, Copy)]
pub struct Kwin;

/// The modes to pick from for a display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub modes: Vec<Mode>,
    /// The one rate it has, where KWin gives it no other.
    pub only_rate: Option<u32>,
}

/// What needs no `vdd` in the background: any program may change an output.
impl Kwin {
    /// The modes to pick from for a display. [`Driver::set_mode`] takes others
    /// too.
    pub fn offer(&self, display: &VirtualDisplay) -> Result<Offer, Error> {
        let kwin = KWin::connect().map_err(failed)?;
        let output = kwin
            .output(&display.device_name)
            .ok_or(Error::NotFound(display.index))?;
        let takes_modes = output.takes_modes();
        let mut modes: Vec<Mode> = if takes_modes {
            output.modes().collect()
        } else {
            modes::offered(output.mode())
                .into_iter()
                .filter(|mode| mode.hz == ONLY_RATE)
                .collect()
        };
        // The largest first, and each once.
        modes.sort_by_key(|mode| std::cmp::Reverse((mode.width, mode.height, mode.hz)));
        modes.dedup();
        Ok(Offer {
            modes,
            only_rate: (!takes_modes).then_some(ONLY_RATE),
        })
    }

    pub fn turn(&self, display: &VirtualDisplay, to: Orientation) -> Result<(), Error> {
        let mut kwin = KWin::connect().map_err(failed)?;
        kwin.turn(&display.device_name, to).map_err(failed)
    }

    pub fn make_primary(&self, display: &VirtualDisplay) -> Result<(), Error> {
        let mut kwin = KWin::connect().map_err(failed)?;
        kwin.make_primary(&display.device_name).map_err(failed)
    }
}

impl Driver for Kwin {
    fn kind(&self) -> DriverKind {
        DriverKind::Kwin
    }

    fn adapter_name(&self) -> &str {
        "KWin"
    }

    fn monitor_id(&self) -> &str {
        "Virtual-ParsecDisplay"
    }

    fn status(&self) -> DriverStatus {
        let state = match KWin::connect() {
            Ok(_) => DeviceState::Ok,
            Err(_) => DeviceState::NotInstalled,
        };
        DriverStatus {
            state,
            version: version(),
        }
    }

    fn max_displays(&self) -> usize {
        MOST as usize
    }

    fn displays(&self) -> Result<Vec<VirtualDisplay>, Error> {
        let kwin = KWin::connect().map_err(failed)?;
        let recorded = folders::state().map(|folder| record::read(&folder));
        let recorded = recorded.unwrap_or_default();
        let mut displays: Vec<_> = kwin
            .outputs()
            .filter_map(|output| {
                let number = number_of(&output.name)?;
                let primary = kwin.primary() == Some(&output.name);
                let name = name_of(number, &output.shown, &recorded);
                Some(display(number, output, primary, name))
            })
            .collect();
        displays.sort_by_key(|display| display.index);
        Ok(displays)
    }

    fn add(&self, name: Option<&str>) -> Result<u32, Error> {
        // What there is no desktop for needs no program in the background to
        // say so.
        KWin::connect().map_err(failed)?;
        let mut body = Out::default();
        body.string(name.unwrap_or_default());
        let answer = ask(ADD, &body, 0, true)?;
        In::new(&answer)
            .u32()
            .ok_or_else(|| Error::Failed("vdd answered with no number.".into()))
    }

    fn remove(&self, index: u32) -> Result<(), Error> {
        let mut body = Out::default();
        body.u32(index);
        ask(REMOVE, &body, index, false).map(drop)
    }

    fn set_mode(&self, display: &VirtualDisplay, change: ModeChange) -> Result<(), Error> {
        let mode = change.apply(display.mode.unwrap_or(modes::FIRST));
        let mut body = Out::default();
        body.u32(display.index)
            .u32(mode.width)
            .u32(mode.height)
            .u32(mode.hz);
        ask(SET_MODE, &body, display.index, false).map(drop)
    }

    fn rename(&self, display: &VirtualDisplay, name: Option<&str>) -> Result<(), Error> {
        let mut body = Out::default();
        body.u32(display.index).string(name.unwrap_or_default());
        ask(RENAME, &body, display.index, false).map(drop)
    }

    fn saved_gpu(&self) -> String {
        "KWin draws the virtual displays on its own GPU.".into()
    }

    fn set_gpu(&self, _: &GpuTarget, _: &[Gpu]) -> Result<GpuApplied, Error> {
        Err(Error::Failed(
            "KWin draws the virtual displays on its own GPU.".into(),
        ))
    }
}

/// The name display `number` shows: KWin's word, or what is recorded where it
/// has none, as without a screen and from Plasma 6.9.
fn name_of(number: u32, shown: &str, recorded: &[Entry]) -> String {
    if !shown.is_empty() {
        return shown.to_string();
    }
    let entry = recorded.iter().find(|entry| entry.number == number);
    let given = entry.and_then(|entry| entry.name.clone());
    given.unwrap_or_else(|| shown_name(number))
}

fn display(number: u32, output: &Output, primary: bool, name: String) -> VirtualDisplay {
    VirtualDisplay {
        driver: DriverKind::Kwin,
        index: number,
        device_name: output.name.clone(),
        number,
        monitor_id: output.name.clone(),
        active: output.enabled,
        primary,
        mode: output.mode(),
        orientation: output.orientation,
        hdr: None,
        restore: None,
        monitor_name: Some(name),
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
    Command::new(&program)
        .args(["service", "run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| Error::Failed(format!("Can't start {}: {error}.", program.display())))?;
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

/// The `vdd` to start: this program, or the one beside it.
fn program() -> std::io::Result<PathBuf> {
    let this = std::env::current_exe()?;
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

/// KWin's version, as it says on the bus.
fn version() -> Option<String> {
    const KWIN: Peer<'static> = Peer {
        name: "org.kde.KWin",
        path: "/KWin",
        interface: "org.kde.KWin",
    };
    let mut bus = Bus::open().ok()?;
    let about = bus
        .call(KWIN, "supportInformation", &Out::default(), WITHIN)
        .ok()?;
    let about = In::new(&about).string()?;
    let line = |line: &str| line.strip_prefix("KWin version: ").map(str::to_string);
    about.lines().find_map(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_display_kwin_has_no_name_for() {
        let named = |number, name: Option<&str>| Entry {
            number,
            mode: modes::FIRST,
            name: name.map(str::to_string),
        };
        let recorded = [named(1, Some("Living room")), named(2, None)];
        assert_eq!(name_of(1, "Desk", &recorded), "Desk");
        assert_eq!(name_of(1, "", &recorded), "Living room");
        assert_eq!(name_of(2, "", &recorded), "ParsecDisplay 2");
        assert_eq!(name_of(3, "", &recorded), "ParsecDisplay 3");
    }
}

//! `vdd` in the background: a program's virtual displays go as soon as the
//! program ends, so one program has them all, and the command line and the app
//! ask it over the session's message bus.
//!
//! **What is said on the bus is private**: `vdd` and the app of one version
//! speak it to each other. Other programs run `vdd`.

use std::os::fd::AsFd;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use log::{info, warn};
use vdd_core::settings::{self, Settings};
use vdd_core::{DriverKind, Error, Mode, Orientation, VirtualDisplay};
use vdd_hyprland::Scale;
use vdd_kwin::permission::{self, Grant};
use vdd_session::bus::{self, Bus, In, Message, Out, Peer};
use vdd_session::{Fault, folders};

use crate::compositor::{Compositor, connect};
use crate::keeper::{Keeper, Pace};
use crate::record::{self, Entry};
use crate::{MOST, shown_name};

/// The service on the bus. The interface's number changes with what is said,
/// so that a `vdd` of another version is told apart.
pub const SERVICE: Peer<'static> = Peer {
    name: "io.github.nomi_san.ParsecDisplay.Displays",
    path: "/io/github/nomi_san/ParsecDisplay/Displays",
    interface: "io.github.nomi_san.ParsecDisplay.Displays1",
};

// Its methods, and what each is given and answers.
/// A name, empty for none; the new display's number.
pub(crate) const ADD: &str = "Add";
/// A number, or [`EVERY`].
pub(crate) const REMOVE: &str = "Remove";
/// A number, and a name, empty for the display's own.
pub(crate) const RENAME: &str = "Rename";
/// A number, a width, a height and a rate.
pub(crate) const SET_MODE: &str = "SetMode";
/// A number, and a scale in its steps; the one it has then.
pub(crate) const SET_SCALE: &str = "SetScale";
/// A number, and how many quarters it's to be turned.
pub(crate) const TURN: &str = "Turn";
/// A number.
pub(crate) const MAKE_PRIMARY: &str = "MakePrimary";

/// Nothing; [`displays`] reads the answer.
pub(crate) const LIST: &str = "List";
/// The number that stands for every display.
pub(crate) const EVERY: u32 = 0;

// And the errors, beside the bus' own.
const FULL: &str = "io.github.nomi_san.ParsecDisplay.Error.Full";
const NOT_FOUND: &str = "io.github.nomi_san.ParsecDisplay.Error.NotFound";
const MODE_REFUSED: &str = "io.github.nomi_san.ParsecDisplay.Error.ModeRefused";
const FAILED: &str = "io.github.nomi_san.ParsecDisplay.Error.Failed";

/// Whether some `vdd` keeps this session's displays.
pub fn runs() -> bool {
    Bus::open().is_ok_and(|mut bus| bus.owned(SERVICE.name) == Ok(true))
}

/// How often to try while the desktop isn't there, or doesn't let us in.
const TRY_EVERY: Duration = Duration::from_millis(250);
/// How long to go on saying why, when nothing can be kept: whoever started us
/// is about to ask.
const EXPLAIN: Duration = Duration::from_secs(3);

/// Keep displays until there are none and no fallback display is wanted.
/// `restore`: bring back the last session's, where the settings say so.
pub fn run(restore: bool) -> Result<(), String> {
    run_at(Pace::USUAL, restore)
}

fn run_at(pace: Pace, restore: bool) -> Result<(), String> {
    let mut bus = Bus::open().map_err(|fault| fault.to_string())?;
    let owned = bus.own(SERVICE.name).map_err(|fault| fault.to_string())?;
    if !owned {
        info!("Another vdd keeps this session's displays");
        return Ok(());
    }
    let keeper = match admitted(pace) {
        Ok(desktop) => Keeper::new(desktop, pace),
        Err(fault) => {
            explain(&mut bus, &fault);
            return Err(fault.to_string());
        }
    };
    let mut service = Service {
        bus,
        keeper,
        folder: folders::state(),
        recorded: None,
        settings: Settings::load(),
        changed: settings::modified(),
        idle_since: None,
        pace,
    };
    let recorded = service.folder.as_deref().map(record::read);
    let recorded = recorded.unwrap_or_default();
    if restore && service.settings.restore {
        service.keeper.restore(&recorded);
    }
    let fallback = service.settings.fallback;
    service.keeper.take_over(&recorded, fallback);
    service.keep().map_err(|fault| fault.to_string())
}

/// Connect to a desktop that lets us add displays, seeing to the permission
/// KWin wants for that before Plasma 6.8. One that lets us not in the end says
/// so when it's asked to add one.
fn admitted(pace: Pace) -> Result<Box<dyn Compositor>, Fault> {
    let deadline = Instant::now() + pace.start;
    let mut asked = false;
    loop {
        let answer = connect(pace);
        let late = Instant::now() >= deadline;
        match answer {
            Ok(Some(desktop)) if desktop.may_add() || late => return Ok(desktop),
            Ok(None) if late => return Err(Fault::Refused(Error::NotInstalled.to_string())),
            Err(fault) if late => return Err(fault),
            Ok(Some(_)) if !asked => {
                asked = true;
                match permission::grant(Grant::Displays) {
                    Ok(path) => info!("Wrote {}: KWin wants it to let vdd in", path.display()),
                    Err(error) => {
                        return Err(Fault::Refused(format!(
                            "KWin lets no program add displays that no .desktop file grants \
                             that, and vdd can't write one: {error}."
                        )));
                    }
                }
            }
            _ => {}
        }
        std::thread::sleep(TRY_EVERY);
    }
}

/// Refuse what is asked for a moment, saying why.
fn explain(bus: &mut Bus, why: &Fault) {
    let until = Instant::now() + EXPLAIN;
    loop {
        while let Ok(Some(call)) = bus.take() {
            if call.is_call() {
                let _ = bus.refuse(&call, FAILED, &why.to_string());
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || vdd_session::wait([bus.as_fd()], Some(left)).is_err() {
            return;
        }
        if bus.read().is_err() {
            return;
        }
    }
}

struct Service {
    bus: Bus,
    keeper: Keeper,
    /// Where the displays are recorded; nowhere without a home folder.
    folder: Option<PathBuf>,
    /// As they were last recorded.
    recorded: Option<Vec<Entry>>,
    settings: Settings,
    /// When their file last changed.
    changed: Option<SystemTime>,
    idle_since: Option<Instant>,
    pace: Pace,
}

impl Service {
    fn keep(&mut self) -> Result<(), bus::Fault> {
        loop {
            self.keeper.catch_up();
            if self.keeper.is_lost() && !self.reconnect() {
                info!("The desktop is gone, and the session with it");
                return Ok(());
            }
            while let Some(message) = self.bus.take()? {
                if message.is_call() {
                    self.answer(&message)?;
                }
            }
            self.look();
            self.record();
            if self.keeper.is_lost() {
                continue;
            }
            let idle = self.idle();
            if idle.is_some_and(|left| left.is_zero()) && self.leave()? {
                return Ok(());
            }
            // No wait tells of what came with the answers to all that.
            if self.keeper.catch_up() {
                continue;
            }
            let fds = [self.keeper.as_fd(), self.bus.as_fd()];
            let look = self.pace.look;
            let mut within = idle.map_or(look, |left| left.min(look));
            if let Some(due) = self.keeper.due() {
                within = within.min(due.saturating_duration_since(Instant::now()));
            }
            let ready = vdd_session::wait(fds, Some(within))
                .map_err(|error| bus::Fault::Lost(error.to_string()))?;
            if ready[0] {
                self.keeper.read();
            }
            if ready[1] {
                self.bus.read()?;
            }
        }
    }

    /// A desktop may restart by itself after a crash, and its displays are
    /// gone. False when it doesn't: the person signed out.
    fn reconnect(&mut self) -> bool {
        let deadline = Instant::now() + self.pace.start;
        while Instant::now() < deadline {
            std::thread::sleep(TRY_EVERY);
            match connect(self.pace) {
                Ok(Some(desktop)) if desktop.may_add() => {
                    info!("The desktop is back: adding the displays again");
                    self.keeper.reconnected(desktop);
                    if !self.keeper.is_lost() {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Look at what no event tells: the settings, and how long there has been
    /// no monitor.
    fn look(&mut self) {
        let changed = settings::modified();
        if changed != self.changed {
            self.changed = changed;
            self.settings = Settings::load();
        }
        // KWin may see only later that a file lets us in.
        if !self.keeper.may_add()
            && let Ok(Some(desktop)) = connect(self.pace)
            && desktop.may_add()
        {
            info!("The desktop lets vdd add displays now");
            self.keeper.reconnected(desktop);
        }
        self.keeper
            .tend(self.settings.fallback, Instant::now(), SystemTime::now());
    }

    fn record(&mut self) {
        let entries = self.keeper.entries();
        if self.recorded.as_ref() == Some(&entries) {
            return;
        }
        if let Some(folder) = &self.folder
            && let Err(error) = record::write(folder, &entries)
        {
            warn!("Can't record the displays: {error}");
        }
        self.recorded = Some(entries);
    }

    /// How long to stay yet with nothing to keep: none while there is.
    fn idle(&mut self) -> Option<Duration> {
        if !self.keeper.is_empty() || self.settings.fallback {
            self.idle_since = None;
            return None;
        }
        let since = *self.idle_since.get_or_insert_with(Instant::now);
        Some(self.pace.idle.saturating_sub(since.elapsed()))
    }

    /// Leave the bus: false when somebody asked for something just then.
    fn leave(&mut self) -> Result<bool, bus::Fault> {
        self.bus.give_up(SERVICE.name)?;
        while let Some(message) = self.bus.take()? {
            // The bus tells us that the name is gone, too.
            if !message.is_call() {
                continue;
            }
            if self.bus.own(SERVICE.name)? {
                self.idle_since = None;
                self.answer(&message)?;
                return Ok(false);
            }
            // Another vdd has it already, and is the one to ask.
            self.bus
                .refuse(&message, bus::UNKNOWN_SERVICE, "Ask again.")?;
        }
        info!("There is nothing to keep");
        Ok(true)
    }

    fn answer(&mut self, call: &Message) -> Result<(), bus::Fault> {
        let mut args = In::new(&call.body);
        let mut answer = Out::default();
        let done = if call.is(SERVICE.interface, ADD) {
            let Some(name) = args.string() else {
                return self.bus.refuse(call, bus::INVALID_ARGS, "A name is due.");
            };
            let name = Some(name).filter(|name| !name.is_empty());
            self.keeper.add(name).map(|number| {
                info!("Added display {number}");
                answer.u32(number);
            })
        } else if call.is(SERVICE.interface, REMOVE) {
            let Some(number) = args.u32() else {
                return self.bus.refuse(call, bus::INVALID_ARGS, "A number is due.");
            };
            if number == EVERY {
                let removed = self.keeper.remove_all();
                removed.inspect(|()| info!("Removed every display"))
            } else {
                let removed = self.keeper.remove(number);
                removed.inspect(|()| info!("Removed display {number}"))
            }
        } else if call.is(SERVICE.interface, RENAME) {
            let (Some(number), Some(name)) = (args.u32(), args.string()) else {
                let due = "A number and a name are due.";
                return self.bus.refuse(call, bus::INVALID_ARGS, due);
            };
            let name = Some(name).filter(|name| !name.is_empty());
            let renamed = self.keeper.rename(number, name);
            renamed.inspect(|()| info!("Renamed display {number}"))
        } else if call.is(SERVICE.interface, SET_MODE) {
            let mut next = || args.u32();
            let (Some(number), Some(width), Some(height), Some(hz)) =
                (next(), next(), next(), next())
            else {
                let due = "A number, a width, a height and a rate are due.";
                return self.bus.refuse(call, bus::INVALID_ARGS, due);
            };
            let mode = Mode { width, height, hz };
            let set = self.keeper.set_mode(number, mode);
            set.inspect(|()| info!("Set display {number} to {mode}"))
        } else if call.is(SERVICE.interface, SET_SCALE) {
            let (Some(number), Some(scale)) = (args.u32(), args.u32().and_then(Scale::of_steps))
            else {
                let due = "A number and a scale are due.";
                return self.bus.refuse(call, bus::INVALID_ARGS, due);
            };
            self.keeper.set_scale(number, scale).map(|scale| {
                info!("Set display {number} to a scale of {scale}");
                answer.u32(scale.steps());
            })
        } else if call.is(SERVICE.interface, TURN) {
            let (Some(number), Some(quarters)) = (args.u32(), args.u32()) else {
                let due = "A number and a turn are due.";
                return self.bus.refuse(call, bus::INVALID_ARGS, due);
            };
            let to = Orientation::from_raw(quarters);
            let turned = self.keeper.turn(number, to);
            turned.inspect(|()| info!("Turned display {number} to {}", to.name()))
        } else if call.is(SERVICE.interface, MAKE_PRIMARY) {
            let Some(number) = args.u32() else {
                return self.bus.refuse(call, bus::INVALID_ARGS, "A number is due.");
            };
            let made = self.keeper.make_primary(number);
            made.inspect(|()| info!("Made display {number} the primary one"))
        } else if call.is(SERVICE.interface, LIST) {
            self.keeper.displays().map(|displays| {
                answer.array(DISPLAY, |out| {
                    for display in &displays {
                        list(out, display);
                    }
                });
            })
        } else {
            let why = "This vdd has no such method.";
            return self.bus.refuse(call, bus::UNKNOWN_METHOD, why);
        };
        // Who asked may look at the record next.
        self.record();
        match done {
            Ok(()) => self.bus.answer(call, &answer),
            Err(error) => {
                let name = match error {
                    Error::Full(_) => FULL,
                    Error::NotFound(_) => NOT_FOUND,
                    Error::ModeRefused => MODE_REFUSED,
                    _ => FAILED,
                };
                self.bus.refuse(call, name, &error.to_string())
            }
        }
    }
}

/// How a display is listed: its number, its output, whether it's on, whether
/// it's the primary one, its mode, and how many quarters it's turned.
const DISPLAY: &str = "(usbbuuuu)";

fn list(out: &mut Out, display: &VirtualDisplay) {
    let mode = display.mode.unwrap_or(Mode {
        width: 0,
        height: 0,
        hz: 0,
    });
    out.structure(|out| {
        out.u32(display.index).string(&display.device_name);
        out.bool(display.active).bool(display.primary);
        out.u32(mode.width).u32(mode.height).u32(mode.hz);
        out.u32(display.orientation as u32);
    });
}

/// The displays the service listed, which this driver makes.
pub(crate) fn displays(body: &[u8], driver: DriverKind) -> Option<Vec<VirtualDisplay>> {
    In::new(body).array(DISPLAY, |read| {
        let index = read.structure().u32()?;
        let output = read.string()?;
        let (active, primary) = (read.bool()?, read.bool()?);
        let mode = Mode {
            width: read.u32()?,
            height: read.u32()?,
            hz: read.u32()?,
        };
        Some(VirtualDisplay {
            driver,
            index,
            device_name: output.into(),
            number: index,
            monitor_id: output.into(),
            active,
            primary,
            mode: (mode.width > 0).then_some(mode),
            orientation: Orientation::from_raw(read.u32()?),
            hdr: None,
            restore: None,
            monitor_name: Some(shown_name(index)),
        })
    })
}

/// The error the service answered with, about the display it was asked for.
pub(crate) fn error(name: &str, text: String, number: u32) -> Error {
    match name {
        FULL => Error::Full(MOST as usize),
        NOT_FOUND => Error::NotFound(number),
        MODE_REFUSED => Error::ModeRefused,
        bus::UNKNOWN_METHOD => Error::Failed(
            "The vdd in the background is of another version. Sign out and in again, or \
             remove its displays, and it makes way."
                .into(),
        ),
        _ => Error::Failed(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Desktop;
    use crate::kde::Kde;
    use vdd_core::ModeChange;
    use vdd_kwin::fake::{Fake, Plasma, mode};

    /// The usual pauses, a tenth as long.
    const QUICK: Pace = Pace {
        look: Duration::from_millis(500),
        alone: Duration::from_millis(500),
        seen: Duration::from_millis(100),
        calm: Duration::from_millis(100),
        idle: Duration::from_secs(1),
        start: Duration::from_secs(1),
    };
    const WITHIN: Duration = Duration::from_secs(10);

    /// Wait for something that has `within` seconds to come true.
    fn soon(what: &str, within: u64, is: impl Fn() -> bool) {
        let late = Instant::now() + Duration::from_secs(within);
        while !is() {
            assert!(Instant::now() < late, "{what}: not within {within} s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `scripts/test-linux.sh` gives the tests here a bus and folders of their
    /// own, and runs one at a time.
    fn in_a_session_of_its_own() {
        assert!(
            std::env::var_os("VDD_TEST_SESSION").is_some(),
            "this would be your own session: run scripts/test-linux.sh"
        );
    }

    /// The service and those who ask it, on a real bus, over a made-up KWin.
    #[test]
    #[ignore = "needs a session bus and folders of its own: scripts/test-linux.sh"]
    fn keeps_displays_for_those_who_ask() {
        in_a_session_of_its_own();
        let fake = Fake::new(Plasma::V6_3);
        fake.state().permitted = false;
        fake.listen(&folders::runtime().unwrap().join("wayland-0"));
        let missing = Desktop.remove(1);
        assert_eq!(missing, Err(Error::NotFound(1)), "nobody runs yet");

        // KWin lets it in once the file is there that grants it.
        let service = std::thread::spawn(|| run_at(QUICK, true));
        let granted = folders::data().unwrap().join("applications");
        soon("the permission", 5, || {
            granted
                .read_dir()
                .is_ok_and(|mut files| files.next().is_some())
        });
        fake.state().permitted = true;

        // One adds, changes and removes displays by asking it.
        assert_eq!(Desktop.add(None), Ok(1));
        assert_eq!(Desktop.add(Some("Living room")), Ok(2));
        let displays = Desktop.displays().unwrap();
        let names: Vec<_> = displays.iter().map(|d| d.monitor_name.as_deref()).collect();
        assert_eq!(names, [Some("ParsecDisplay 1"), Some("Living room")]);
        assert_eq!(displays[1].device_name, "Virtual-ParsecDisplay-2");
        assert!(!displays[1].primary);
        let size = ModeChange::parse("1280x800").unwrap();
        Desktop.set_mode(&displays[1], size).unwrap();
        Desktop.rename(&displays[1], Some("Desk")).unwrap();
        let display = Desktop.displays().unwrap().remove(1);
        assert_eq!(display.monitor_name.as_deref(), Some("Desk"));
        assert_eq!(display.mode, Some(mode(1280, 800, 60)));

        Desktop.turn(&display, Orientation::Portrait).unwrap();
        Desktop.make_primary(&display).unwrap();
        let display = Desktop.displays().unwrap().remove(1);
        assert_eq!(display.orientation, Orientation::Portrait);
        assert!(display.primary);

        // What it can't, it says as the errors those have here.
        let fast = Desktop.set_mode(&display, ModeChange::parse("@144").unwrap());
        assert!(matches!(&fast, Err(Error::Failed(why)) if why.contains("60 Hz")));
        let tiny = Desktop.set_mode(&display, ModeChange::parse("10x10").unwrap());
        assert_eq!(tiny, Err(Error::ModeRefused));
        for number in [0, 7] {
            assert_eq!(Desktop.remove(number), Err(Error::NotFound(number)));
        }
        let mut bus = Bus::open().unwrap();
        let odd = bus.call(SERVICE, "Dance", &Out::default(), WITHIN);
        assert!(
            matches!(&odd, Err(bus::Fault::Refused { name, .. }) if name == bus::UNKNOWN_METHOD)
        );
        let empty = bus.call(SERVICE, REMOVE, &Out::default(), WITHIN);
        assert!(
            matches!(&empty, Err(bus::Fault::Refused { name, .. }) if name == bus::INVALID_ARGS)
        );

        // A second one leaves the first alone.
        assert_eq!(run(true), Ok(()));

        // Both are recorded for the next sign-in.
        let folder = folders::state().unwrap();
        let recorded = record::read(&folder);
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[1].name.as_deref(), Some("Desk"));

        // KWin crashes and restarts: they come back.
        fake.hang_up();
        soon("the displays again", 5, || {
            Desktop.displays().is_ok_and(|displays| displays.len() == 2)
        });

        Desktop.remove(1).unwrap();
        Desktop.remove(2).unwrap();
        assert!(record::read(&folder).is_empty(), "it was left out");

        // The fallback display, once the settings have it on and the monitor
        // goes, until it's back.
        settings::set("fallback", "on").unwrap();
        fake.unplug("DP-1");
        soon("the fallback display", 3, || {
            Desktop.displays().is_ok_and(|displays| displays.len() == 1)
        });
        assert!(record::read(&folder).is_empty(), "it isn't to be restored");
        fake.plug("DP-1");
        soon("no fallback display", 4, || {
            Desktop.displays().is_ok_and(|displays| displays.is_empty())
        });

        // With nothing to keep it ends by itself.
        settings::set("fallback", "off").unwrap();
        soon("its end", 5, || service.is_finished());
        assert_eq!(service.join().unwrap(), Ok(()));
        assert!(!bus.owned(SERVICE.name).unwrap());
    }

    /// KWin may take longer than we wait to see that a `.desktop` file lets
    /// us in: what was recorded is still brought back then.
    #[test]
    #[ignore = "needs a session bus and folders of its own: scripts/test-linux.sh"]
    fn keeps_what_kwin_does_not_let_it_bring_back_yet() {
        in_a_session_of_its_own();
        let fake = Fake::new(Plasma::V6_3);
        fake.state().permitted = false;
        fake.listen(&folders::runtime().unwrap().join("wayland-0"));
        let folder = folders::state().unwrap();
        let entries = vec![Entry {
            number: 2,
            mode: mode(1280, 720, 60),
            name: Some("Desk".into()),
        }];
        record::write(&folder, &entries).unwrap();
        let service = std::thread::spawn(|| run_at(QUICK, true));
        std::thread::sleep(2 * QUICK.start);
        assert_eq!(record::read(&folder), entries, "for the next sign-in");
        assert_eq!(Desktop.remove(1), Err(Error::NotFound(1)));

        fake.state().permitted = true;
        soon("the display", 3, || {
            Desktop.displays().is_ok_and(|displays| displays.len() == 1)
        });
        assert_eq!(record::read(&folder), entries);
        assert_eq!(Desktop.remove_all(), Ok(()));
        assert!(record::read(&folder).is_empty());
        soon("its end", 5, || service.is_finished());
        assert_eq!(service.join().unwrap(), Ok(()));
        assert_eq!(Desktop.remove_all(), Ok(()), "there is nothing left");
    }

    /// Hyprland's displays outlive a `vdd`: the next one has them.
    #[test]
    #[ignore = "needs a session bus and folders of its own: scripts/test-linux.sh"]
    fn keeps_what_another_left_on_hyprland() {
        in_a_session_of_its_own();
        let runtime = folders::runtime().unwrap();
        // The other tests' KWin.
        let _ = std::fs::remove_file(runtime.join("wayland-0"));
        let fake = vdd_hyprland::fake::Fake::new(vdd_hyprland::fake::V0_57);
        fake.listen(&runtime);
        let about = Desktop.about().unwrap();
        assert_eq!(about.to_string(), "Hyprland 0.57.2");
        assert_eq!(Desktop.displays(), Ok(Vec::new()));
        let mut left = fake.connect();
        left.add("ParsecDisplay-2").unwrap();
        assert_eq!(
            Desktop.displays().unwrap().len(),
            1,
            "with nobody to keep it"
        );

        let service = std::thread::spawn(|| run_at(QUICK, false));
        let mut bus = Bus::open().unwrap();
        soon("the service", 5, runs);
        assert_eq!(Desktop.add(None), Ok(1));
        let displays = Desktop.displays().unwrap();
        let names: Vec<_> = displays.iter().map(|d| d.monitor_name.as_deref()).collect();
        assert_eq!(names, [Some("ParsecDisplay-1"), Some("ParsecDisplay-2")]);
        let size = ModeChange::parse("1280x800").unwrap();
        Desktop.set_mode(&displays[1], size).unwrap();
        Desktop.turn(&displays[1], Orientation::Portrait).unwrap();
        let display = Desktop.displays().unwrap().remove(1);
        assert_eq!(display.mode, Some(mode(1280, 800, 60)));
        assert_eq!(display.orientation, Orientation::Portrait);
        // The nearest that fits.
        let scale = |factor| Scale::new(factor).unwrap();
        let set = Desktop.set_scale(&display, scale(1.3));
        assert_eq!(set, Ok(scale(4.0 / 3.0)));
        let scales = Desktop.offer(&display).unwrap().scales.unwrap();
        assert_eq!(scales.now, scale(4.0 / 3.0));
        assert_eq!(Desktop.rename(&display, Some("Desk")), Err(Error::Unnamed));
        assert_eq!(Desktop.add(Some("Desk")), Err(Error::Unnamed));

        // Not while there is one that keeps them.
        Desktop.remove_left().unwrap();
        assert_eq!(Desktop.displays().unwrap().len(), 2);
        assert_eq!(Desktop.remove_all(), Ok(()));
        soon("its end", 5, || service.is_finished());
        assert_eq!(service.join().unwrap(), Ok(()));
        assert!(!bus.owned(SERVICE.name).unwrap());
        left.refresh().unwrap();
        left.add("ParsecDisplay-3").unwrap();
        Desktop.remove_left().unwrap();
        assert_eq!(Desktop.displays(), Ok(Vec::new()));
        // The other tests have no Hyprland.
        std::fs::remove_dir_all(runtime.join("hypr")).unwrap();
        std::fs::remove_file(runtime.join("wayland-1")).unwrap();
    }

    #[test]
    #[ignore = "needs a session bus of its own: scripts/test-linux.sh"]
    fn stays_for_one_who_asks_as_it_leaves() {
        in_a_session_of_its_own();
        let kde = Kde::over(Fake::new(Plasma::V6_3).connect(), QUICK.seen);
        let mut service = Service {
            bus: Bus::open().unwrap(),
            keeper: Keeper::new(Box::new(kde), QUICK),
            folder: None,
            recorded: None,
            settings: Settings::default(),
            changed: None,
            idle_since: None,
            pace: QUICK,
        };
        assert_eq!(service.bus.own(SERVICE.name), Ok(true));
        let asking = std::thread::spawn(|| {
            let mut name = Out::default();
            name.string("");
            Bus::open().unwrap().call(SERVICE, ADD, &name, WITHIN)
        });
        // The bus has the request by then, and nobody has read it.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(service.leave(), Ok(false));
        let answer = asking.join().unwrap().unwrap();
        assert_eq!(In::new(&answer).u32(), Some(1));
        assert_eq!(service.bus.owned(SERVICE.name), Ok(true));

        // Nobody asks.
        assert_eq!(service.leave(), Ok(true));
        assert_eq!(service.bus.owned(SERVICE.name), Ok(false));
    }
}

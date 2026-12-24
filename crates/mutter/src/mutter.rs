//! Mutter as a program of its session asks it, over the session's bus: how
//! the monitors are and are to be, and virtual ones.
//!
//! A virtual monitor is there for a recording of it, which nobody has to
//! watch. It goes with the connection that asked for it.

use std::os::fd::{AsFd, BorrowedFd};
use std::path::Path;
use std::time::{Duration, Instant};

use vdd_core::{Mode, Orientation};
use vdd_session::Fault;
use vdd_session::bus::{self, Bus, DAEMON, In, Message, Out, Peer, Value};

use crate::state::{Area, State};

/// The first GNOME whose virtual monitors are given their modes. Before that,
/// one is there only while its pictures are taken, in the size of who takes
/// them.
const OLDEST: u32 = 50;
/// The graphics drivers of virtual machines that tell where their monitors
/// want to be: VMware's, which VirtualBox has too, and QEMU's QXL. Whenever a
/// monitor comes, Mutter then turns on none but those that tell. It crashes
/// over a virtual one that it left off, which no other program can prevent:
/// so do 50.0 to 51.2, and what is to come after them as of December 2026.
const TELLING: [&str; 2] = ["vmwgfx", "qxl"];
/// Where the kernel lists connectors, as `card0-DP-1`, each with its driver.
const CONNECTORS: &str = "/sys/class/drm";

const CONFIG: Peer<'static> = Peer {
    name: "org.gnome.Mutter.DisplayConfig",
    path: "/org/gnome/Mutter/DisplayConfig",
    interface: "org.gnome.Mutter.DisplayConfig",
};
const CAST: Peer<'static> = Peer {
    name: "org.gnome.Mutter.ScreenCast",
    path: "/org/gnome/Mutter/ScreenCast",
    interface: "org.gnome.Mutter.ScreenCast",
};
/// One of its sessions' interface.
const SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";
const SHELL: Peer<'static> = Peer {
    name: "org.gnome.Shell",
    path: "/org/gnome/Shell",
    interface: "org.freedesktop.DBus.Properties",
};
/// What a session records.
const STREAM: &str = "org.gnome.Mutter.ScreenCast.Stream";
/// The lock screen.
const LOCK: &str = "org.gnome.ScreenSaver";

/// How long Mutter may take to answer: the first virtual monitor of a session
/// takes it half a second.
const ANSWER: Duration = Duration::from_secs(10);
/// How often to look for what a signal should have told.
const LOOK: Duration = Duration::from_millis(50);
/// How often to try a change that somebody else's comes before.
const TRIES: usize = 3;

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A monitor came, went or changed.
    Changed,
    /// This session ended, and its virtual monitor went with it. The person
    /// stopped it, or the screen was locked ([`Mutter::lets_in`]).
    Closed(String),
    /// The lock screen went.
    Unlocked,
}

/// A virtual monitor of ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// The session that is there for it.
    pub session: String,
    pub connector: String,
    /// The next one may have the same connector, but not this too.
    pub(crate) serial: String,
}

/// A recording of a monitor.
#[derive(Debug)]
pub struct Recording {
    session: String,
    /// The PipeWire node that shows it.
    pub node: u32,
}

#[derive(Debug)]
pub struct Mutter {
    bus: Bus,
    version: String,
    events: Vec<Event>,
    /// A session that was begun and isn't used yet.
    spare: Option<String>,
    /// Our virtual monitors.
    ours: Vec<Lease>,
    /// Those that ended, while Mutter may still list them.
    ended: Vec<Lease>,
    /// The primary monitor, and those that said they were it, when the state
    /// was last read.
    primary: Option<String>,
    claimed: Vec<String>,
    /// The nodes of streams that began, each by its stream.
    nodes: Vec<(String, u32)>,
    /// How long to wait for an answer.
    pub(crate) patience: Duration,
}

impl Mutter {
    /// Connect to the GNOME of this session. None where the desktop is
    /// another, or older than has virtual monitors for us.
    pub fn connect() -> Result<Option<Self>, Fault> {
        Self::over(Bus::open().map_err(|fault| Fault::Lost(fault.to_string()))?)
    }

    /// The same over a connection to its bus.
    pub(crate) fn over(bus: Bus) -> Result<Option<Self>, Fault> {
        let mut mutter = Self {
            bus,
            version: String::new(),
            events: Vec::new(),
            spare: None,
            ours: Vec::new(),
            ended: Vec::new(),
            primary: None,
            claimed: Vec::new(),
            nodes: Vec::new(),
            patience: ANSWER,
        };
        // Asked of the bus alone: a call to GNOME might start one.
        let there = mutter.bus.owned(CONFIG.name).map_err(lost)?;
        let version = if there { mutter.ask_version()? } else { None };
        let Some(version) = version else {
            return Ok(None);
        };
        let major = version.split('.').next().and_then(|text| text.parse().ok());
        if major.is_none_or(|major: u32| major < OLDEST) {
            return Ok(None);
        }
        mutter.version = version;
        let from = |name: &str, member: &str| {
            format!("type='signal',sender='{name}',interface='{name}',member='{member}'")
        };
        let gone = from(DAEMON.name, "NameOwnerChanged");
        for rule in [
            from(CONFIG.name, "MonitorsChanged"),
            format!("type='signal',interface='{LOCK}',member='ActiveChanged'"),
            format!(
                "type='signal',sender='{}',interface='{SESSION}',member='Closed'",
                CAST.name
            ),
            format!("{gone},arg0='{}'", CONFIG.name),
        ] {
            mutter.bus.listen(&rule).map_err(lost)?;
        }
        let state = mutter.listed()?;
        let mut monitors = state.monitors.iter();
        let telling = monitors.find_map(|one| telling(Path::new(CONNECTORS), &one.connector));
        if let Some(driver) = telling {
            return Err(Fault::Refused(format!(
                "GNOME has a fault that ends your session when a display is added on a virtual \
                 machine with {driver} graphics, so none is added here."
            )));
        }
        Ok(Some(mutter))
    }

    fn ask_version(&mut self) -> Result<Option<String>, Fault> {
        let mut body = Out::default();
        body.string(SHELL.name).string("ShellVersion");
        match self.bus.call(SHELL, "Get", &body, self.patience) {
            Ok(answer) => Ok(match In::new(&answer).value() {
                Some(Value::Text(version)) => Some(version.to_string()),
                _ => None,
            }),
            // Another desktop's on the same compositor.
            Err(bus::Fault::Refused { .. }) => Ok(None),
            Err(fault) => Err(lost(fault)),
        }
    }

    /// GNOME's version, such as `50.1`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// The monitors there are, and how they are arranged. This waits for those
    /// of ours that ended to be gone from it.
    pub fn state(&mut self) -> Result<State, Fault> {
        let deadline = Instant::now() + self.patience;
        let mut state = loop {
            let state = self.listed()?;
            // What ended before Mutter answered, it said before that.
            self.catch_up()?;
            self.ended.retain(|lease| state.has(lease));
            if self.ended.is_empty() {
                break state;
            }
            if Instant::now() >= deadline {
                return Err(no_answer());
            }
            self.wait(deadline)?;
        };
        let claim = state.areas.iter().filter(|area| area.primary);
        let claim: Vec<_> = claim.filter_map(Area::first).map(str::to_string).collect();
        if claim.len() > 1 {
            self.primary = Some(self.primary(&claim)?);
            for area in &mut state.areas {
                area.primary = area.first() == self.primary.as_deref();
            }
        } else {
            self.primary = claim.first().cloned();
        }
        self.claimed = claim;
        Ok(state)
    }

    /// The monitors as Mutter lists them. A virtual one that ended is freed at
    /// once, and stays on the list until Mutter has nothing else to do.
    fn listed(&mut self) -> Result<State, Fault> {
        let answer = self.call(CONFIG, "GetCurrentState", &Out::default())?;
        State::read(&answer).ok_or_else(|| {
            let version = &self.version;
            Fault::Refused(format!(
                "GNOME {version} says something else of its monitors."
            ))
        })
    }

    /// Which of these monitors is the primary one. Mutter 50 goes on saying it
    /// of one that was for as long as its area stays the same.
    fn primary(&mut self, claim: &[String]) -> Result<String, Fault> {
        // Of real ones, their outputs say what is so.
        let real = self.outputs()?;
        if let Some((name, _)) = real.iter().find(|(_, primary)| *primary) {
            return Ok(name.clone());
        }
        let is_real = |name: &&String| real.iter().any(|(other, _)| other == *name);
        let virtual_ones: Vec<_> = claim.iter().filter(|name| !is_real(name)).collect();
        // Of virtual ones, it's the one that didn't say so before.
        let mut them = virtual_ones.iter().copied();
        let new = them.find(|name| !self.claimed.contains(name));
        let last = self
            .primary
            .as_ref()
            .filter(|name| virtual_ones.contains(name));
        let one = new.or(last).or(virtual_ones.first().copied());
        Ok(one.unwrap_or(&claim[0]).clone())
    }

    /// The connectors of the real monitors, and which is the primary one.
    fn outputs(&mut self) -> Result<Vec<(String, bool)>, Fault> {
        let answer = self.call(CONFIG, "GetResources", &Out::default())?;
        let mut read = In::new(&answer);
        let mut outputs = || {
            read.u32()?;
            read.pass_over("a(uxiiiiiuaua{sv})")?;
            read.array("(", |read| {
                read.structure();
                for kind in ["u", "x", "i", "au"] {
                    read.pass_over(kind)?;
                }
                let name = read.string()?.to_string();
                read.pass_over("au")?;
                read.pass_over("au")?;
                let primary = ("primary", Value::Bool(true));
                Some((name, read.dictionary().contains(&primary)))
            })
        };
        Ok(outputs().unwrap_or_default())
    }

    /// Arrange the monitors as `areas` say. A monitor that none of them has is
    /// off. It lasts until the next change, be it that a monitor comes.
    pub fn apply(&mut self, state: &State, areas: &[Area]) -> Result<(), Fault> {
        // Told to show a virtual monitor that ended, Mutter crashes, and the
        // person's session is over.
        self.read()?;
        self.catch_up()?;
        if self.ended.iter().any(|lease| state.has(lease)) {
            return Err(Fault::Refused("The monitors changed just now.".into()));
        }
        self.call(CONFIG, "ApplyMonitorsConfig", &state.write(areas))
            .map(drop)
    }

    /// Set a monitor to a mode: false where it has no such.
    pub fn set_mode(&mut self, connector: &str, mode: Mode) -> Result<bool, Fault> {
        let mut has = true;
        self.change(connector, |state| {
            let modes = &state.monitor(connector)?.modes;
            let Some(timing) = modes.iter().find(|timing| timing.mode() == mode) else {
                has = false;
                return Some(state.areas.clone());
            };
            state.changed(connector, |area| {
                for shown in &mut area.monitors {
                    shown.mode.clone_from(&timing.id);
                }
            })
        })?;
        Ok(has)
    }

    pub fn turn(&mut self, connector: &str, to: Orientation) -> Result<(), Fault> {
        self.change(connector, |state| {
            state.changed(connector, |area| area.transform = to as u32)
        })
    }

    pub fn make_primary(&mut self, connector: &str) -> Result<(), Fault> {
        self.change(connector, |state| {
            state.area(connector)?;
            let mut areas = state.areas.clone();
            for area in &mut areas {
                area.primary = area.shows(connector);
            }
            Some(areas)
        })
    }

    /// Have the monitors as `to` makes them of how they are: none where it
    /// can't, as `connector` is gone or off.
    fn change(
        &mut self,
        connector: &str,
        mut to: impl FnMut(&State) -> Option<Vec<Area>>,
    ) -> Result<(), Fault> {
        let mut tries = 0;
        loop {
            let state = self.state()?;
            let areas = to(&state)
                .ok_or_else(|| Fault::Refused(format!("GNOME does not show {connector} now.")))?;
            if state.is_arranged(&areas) {
                return Ok(());
            }
            tries += 1;
            match self.apply(&state, &areas) {
                // Mutter takes nothing that is based on what was before
                // somebody else's change.
                Err(Fault::Refused(_)) if tries < TRIES && self.state()?.serial != state.serial => {
                }
                applied => return applied,
            }
        }
    }

    /// Add a virtual monitor that has `modes`, and shows the first of them.
    pub fn add(&mut self, modes: &[Mode]) -> Result<Lease, Fault> {
        let added = self.exchange(&[], &[modes.to_vec()])?;
        added.into_iter().next().ok_or_else(no_answer)
    }

    /// Remove a virtual monitor of ours.
    pub fn remove(&mut self, lease: &Lease) -> Result<(), Fault> {
        self.exchange(std::slice::from_ref(lease), &[]).map(drop)
    }

    /// Remove virtual monitors of ours and add others, each with modes of its
    /// own, all in one go: with as many as before, whatever follows the
    /// monitors sees none go. One that ended by itself is no matter.
    pub fn exchange(&mut self, gone: &[Lease], new: &[Vec<Mode>]) -> Result<Vec<Lease>, Fault> {
        let before = self.state()?;
        let sessions = new.iter().map(|modes| self.prepare(modes));
        let sessions: Vec<String> = sessions.collect::<Result<_, _>>()?;
        let of = |path| Peer {
            name: CAST.name,
            path,
            interface: SESSION,
        };
        let gone: Vec<_> = gone.iter().filter(|lease| self.holds(lease)).collect();
        let stops = gone.iter().map(|lease| (of(&lease.session), "Stop"));
        let starts = sessions.iter().map(|session| (of(session), "Start"));
        let calls: Vec<_> = stops.chain(starts).collect();
        let answers = self.bus.call_at_once(&calls, self.patience).map_err(lost)?;
        let mut failed = None;
        for (at, answer) in answers.into_iter().enumerate() {
            match (answer, gone.get(at)) {
                (Ok(_), Some(lease)) => self.end(&lease.session),
                (Ok(_), None) => {}
                (Err(fault), _) => failed = failed.or(Some(said(fault))),
            }
        }
        // Mutter doesn't say which they are, but numbers them as they come.
        let came = |state: &State| {
            let came = state.monitors.iter().filter(|one| {
                let was_there = before.monitors.iter().any(|was| was.is(one));
                one.vendor == VENDOR && !was_there
            });
            let mut came: Vec<_> = came.cloned().collect();
            came.sort_by(|a, b| a.serial.cmp(&b.serial));
            came
        };
        let added = match failed {
            Some(fault) => Err(fault),
            None => self.until(|state| Some(came(state)).filter(|all| all.len() >= sessions.len())),
        };
        match added {
            Ok(monitors) => {
                let leases = sessions.into_iter().zip(monitors);
                let leases = leases.map(|(session, one)| Lease {
                    session,
                    connector: one.connector,
                    serial: one.serial,
                });
                let leases: Vec<_> = leases.collect();
                self.ours.extend(leases.iter().cloned());
                Ok(leases)
            }
            Err(fault) => {
                for session in &sessions {
                    let _ = self.call(of(session), "Stop", &Out::default());
                }
                // One that was there for a moment is listed for another
                // ([`Self::apply`]).
                let _ = self.until(|state| came(state).is_empty().then_some(()));
                Err(fault)
            }
        }
    }

    /// Whether a virtual monitor of ours is there still.
    pub fn holds(&self, lease: &Lease) -> bool {
        self.ours.contains(lease)
    }

    /// Begin a session that needs only to be started to have a virtual monitor
    /// with these modes.
    fn prepare(&mut self, modes: &[Mode]) -> Result<String, Fault> {
        // It may have been closed since.
        self.catch_up()?;
        let session = match self.spare.take() {
            Some(session) => session,
            None => self.create_session()?,
        };
        let mut options = Out::default();
        options.array("{sv}", |out| {
            // Whoever takes pictures of it asks for a recording of its own.
            out.entry(|out| {
                out.string("cursor-mode").value(Value::U32(HIDDEN));
            });
            // No recording to a person, but a monitor.
            out.entry(|out| {
                out.string("is-platform").value(Value::Bool(true));
            });
            out.entry(|out| {
                out.string("modes").variant("aa{sv}", |out| {
                    out.array("a{sv}", |out| {
                        for (at, mode) in modes.iter().enumerate() {
                            described(out, *mode, at == 0);
                        }
                    });
                });
            });
        });
        let of = Peer {
            name: CAST.name,
            path: &session,
            interface: SESSION,
        };
        self.call(of, "RecordVirtual", &options)?;
        Ok(session)
    }

    /// A session ended, and with it what it was there for.
    fn end(&mut self, session: &str) {
        let ended = self.ours.extract_if(.., |lease| lease.session == session);
        self.ended.extend(ended);
    }

    /// Have what a monitor shows recorded, without the pointer, until
    /// [`Self::stop`]. GNOME shows its sign for that meanwhile.
    pub fn record(&mut self, connector: &str) -> Result<Recording, Fault> {
        let from = CAST.name;
        let rule = format!("type='signal',sender='{from}',interface='{STREAM}'");
        self.bus.listen(&rule).map_err(lost)?;
        let session = self.create_session()?;
        let of = Peer {
            name: CAST.name,
            path: &session,
            interface: SESSION,
        };
        let mut options = Out::default();
        options.string(connector).array("{sv}", |out| {
            out.entry(|out| {
                out.string("cursor-mode").value(Value::U32(HIDDEN));
            });
            out.entry(|out| {
                out.string("is-recording").value(Value::Bool(true));
            });
        });
        let answer = self.call(of, "RecordMonitor", &options)?;
        let stream = In::new(&answer).string().unwrap_or_default().to_string();
        self.call(of, "Start", &Out::default())?;
        let deadline = Instant::now() + self.patience;
        loop {
            self.catch_up()?;
            let node = self.nodes.iter().find(|(path, _)| *path == stream);
            if let Some((_, node)) = node {
                let node = *node;
                return Ok(Recording { session, node });
            }
            if Instant::now() >= deadline {
                let _ = self.call(of, "Stop", &Out::default());
                return Err(no_answer());
            }
            self.wait(deadline)?;
        }
    }

    pub fn stop(&mut self, recording: Recording) -> Result<(), Fault> {
        let of = Peer {
            name: CAST.name,
            path: &recording.session,
            interface: SESSION,
        };
        self.call(of, "Stop", &Out::default()).map(drop)
    }

    /// Whether GNOME lets a program add monitors now: not while the screen is
    /// locked.
    pub fn lets_in(&mut self) -> Result<bool, Fault> {
        match self.create_session() {
            Ok(session) => {
                self.spare = Some(session);
                Ok(true)
            }
            Err(Fault::Refused(_)) => {
                self.spare = None;
                Ok(false)
            }
            Err(fault) => Err(fault),
        }
    }

    fn create_session(&mut self) -> Result<String, Fault> {
        let mut none = Out::default();
        none.array("{sv}", |_| {});
        let answer = self.call(CAST, "CreateSession", &none)?;
        let path = In::new(&answer).string().map(str::to_string);
        path.ok_or_else(|| Fault::Refused("GNOME began no session.".into()))
    }

    /// Wait until the monitors have what `find` looks for.
    fn until<T>(&mut self, find: impl Fn(&State) -> Option<T>) -> Result<T, Fault> {
        let deadline = Instant::now() + self.patience;
        loop {
            if let Some(found) = find(&self.state()?) {
                return Ok(found);
            }
            if Instant::now() >= deadline {
                return Err(no_answer());
            }
            self.wait(deadline)?;
        }
    }

    /// Wait for something to be said, but not for long: a signal may have come
    /// with an answer.
    fn wait(&mut self, deadline: Instant) -> Result<(), Fault> {
        let left = deadline.saturating_duration_since(Instant::now());
        vdd_session::wait([self.bus.as_fd()], Some(left.min(LOOK)))
            .map_err(|error| Fault::Lost(format!("GNOME is gone ({error})")))?;
        self.read()
    }

    fn call(&mut self, to: Peer<'_>, member: &str, body: &Out) -> Result<Vec<u8>, Fault> {
        let answer = self.bus.call(to, member, body, self.patience);
        answer.map_err(said)
    }

    /// Read what it has to say, once [`vdd_session::wait`] says there is
    /// something.
    pub fn read(&mut self) -> Result<(), Fault> {
        self.bus.read().map_err(lost)
    }

    /// Take in what came beside its answers.
    pub fn catch_up(&mut self) -> Result<(), Fault> {
        while let Some(message) = self.bus.take().map_err(lost)? {
            self.hear(&message)?;
        }
        Ok(())
    }

    /// What happened since this was last asked, in its order.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn hear(&mut self, message: &Message) -> Result<(), Fault> {
        let mut args = In::new(&message.body);
        if message.is_call() {
            let why = "vdd answers nothing here.";
            return self
                .bus
                .refuse(message, bus::UNKNOWN_METHOD, why)
                .map_err(lost);
        }
        if message.is(CONFIG.interface, "MonitorsChanged") {
            self.events.push(Event::Changed);
        } else if message.is(SESSION, "Closed") {
            if message.path == self.spare {
                self.spare = None;
            } else if let Some(session) = message.path.clone() {
                self.end(&session);
                self.events.push(Event::Closed(session));
            }
        } else if message.is(STREAM, "PipeWireStreamAdded") {
            let stream = message.path.clone();
            self.nodes.extend(stream.zip(args.u32()));
        } else if message.is(LOCK, "ActiveChanged") && args.bool() == Some(false) {
            self.events.push(Event::Unlocked);
        } else if message.is(DAEMON.interface, "NameOwnerChanged") {
            let (_name, _was, now) = (args.string(), args.string(), args.string());
            if now == Some("") {
                return Err(Fault::Lost("GNOME is gone.".into()));
            }
        }
        Ok(())
    }
}

impl AsFd for Mutter {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.bus.as_fd()
    }
}

/// What Mutter says when the screen is locked.
const LOCKED: &str = "Session creation inhibited";
/// The maker of virtual monitors.
pub(crate) const VENDOR: &str = "MetaVendor";
/// The pointer is no part of the pictures.
const HIDDEN: u32 = 0;

/// Write a mode as Mutter takes it for a virtual monitor.
fn described(out: &mut Out, mode: Mode, first: bool) {
    out.array("{sv}", |out| {
        out.entry(|out| {
            out.string("size").variant("(uu)", |out| {
                out.structure(|out| {
                    out.u32(mode.width).u32(mode.height);
                });
            });
        });
        out.entry(|out| {
            out.string("refresh-rate").value(Value::F64(mode.hz.into()));
        });
        if first {
            out.entry(|out| {
                out.string("is-preferred").value(Value::Bool(true));
            });
        }
    });
}

/// Why Mutter didn't do as it was told.
fn said(fault: bus::Fault) -> Fault {
    match fault {
        bus::Fault::Refused { name, .. } if name == bus::NO_REPLY => no_answer(),
        bus::Fault::Refused { name, .. } if name == bus::UNKNOWN_SERVICE => {
            Fault::Lost("GNOME is gone.".into())
        }
        bus::Fault::Refused { text, .. } if text == LOCKED => {
            Fault::Refused("GNOME adds no displays while the screen is locked.".into())
        }
        bus::Fault::Refused { text, .. } => Fault::Refused(format!("GNOME said no: {text}.")),
        fault => lost(fault),
    }
}

/// The driver of this connector's graphics card, where it's one of
/// [`TELLING`]. Mutter calls the connectors of those as the kernel does.
fn telling(connectors: &Path, name: &str) -> Option<&'static str> {
    let entries = std::fs::read_dir(connectors).ok()?;
    entries.flatten().find_map(|entry| {
        let file = entry.file_name();
        let (_, connector) = file.to_str()?.split_once('-')?;
        if connector != name {
            return None;
        }
        let driver = std::fs::read_link(entry.path().join("device/device/driver")).ok()?;
        let driver = driver.file_name()?.to_str()?;
        TELLING.into_iter().find(|one| *one == driver)
    })
}

fn no_answer() -> Fault {
    Fault::Refused("GNOME gave no answer.".into())
}

fn lost(fault: bus::Fault) -> Fault {
    Fault::Lost(fault.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::thread;

    use super::*;
    use crate::fake::{Fake, mode};

    fn signal(mutter: &mut Mutter) -> Vec<Event> {
        let late = Instant::now() + Duration::from_secs(5);
        loop {
            mutter.read().unwrap();
            mutter.catch_up().unwrap();
            let events = mutter.take_events();
            if !events.is_empty() {
                return events;
            }
            assert!(Instant::now() < late, "nothing was said");
        }
    }

    /// GNOME looks the maker of a monitor up as an ACPI one.
    #[test]
    fn has_its_maker_named_by_a_package() {
        let packaged = include_str!("../../../setup/linux/60-parsec-display.hwdb");
        let entry: Vec<_> = packaged.lines().filter(|l| !l.starts_with('#')).collect();
        let maker = format!("acpi:{VENDOR}:");
        assert_eq!(entry, [&maker, " ID_VENDOR_FROM_DATABASE=Virtual display"]);
    }

    #[test]
    fn tells_a_gnome_that_can_from_one_that_cannot() {
        let fake = Fake::new();
        assert_eq!(fake.connect().version(), "50.1");
        for (version, works) in [("51.alpha", true), ("49.5", false), ("48.7", false)] {
            fake.state().version = version.into();
            let answer = fake.try_connect().unwrap();
            assert_eq!(answer.is_some(), works, "{version}");
        }
    }

    #[test]
    fn knows_the_graphics_that_gnome_crashes_over() {
        let root = std::env::temp_dir().join(format!("pd-connectors-{}", std::process::id()));
        for (connector, driver) in [("card0-Virtual-1", "vmwgfx"), ("card1-DP-1", "i915")] {
            let card = root.join(connector).join("device/device");
            std::fs::create_dir_all(&card).unwrap();
            symlink(
                format!("../../../bus/pci/drivers/{driver}"),
                card.join("driver"),
            )
            .unwrap();
        }
        // The card itself is listed too, and other things.
        std::fs::create_dir(root.join("card0")).unwrap();
        std::fs::write(root.join("version"), "").unwrap();
        assert_eq!(telling(&root, "Virtual-1"), Some("vmwgfx"));
        assert_eq!(telling(&root, "DP-1"), None);
        assert_eq!(telling(&root, "Meta-0"), None, "it's Mutter's own");
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(telling(&root, "Virtual-1"), None);
    }

    #[test]
    fn adds_a_monitor_with_the_modes_it_is_given() {
        let fake = Fake::new();
        let mut mutter = fake.connect();
        let modes = [
            mode(1284, 2778, 120),
            mode(1920, 1080, 60),
            mode(640, 480, 60),
        ];
        let lease = mutter.add(&modes).unwrap();
        assert_eq!(lease.connector, "Meta-0");
        let state = mutter.state().unwrap();
        let modes = &state.monitor("Meta-0").unwrap().modes;
        let modes: Vec<_> = modes.iter().map(crate::Timing::mode).collect();
        assert_eq!(modes, [mode(1284, 2778, 120), mode(1920, 1080, 60)]);
        assert_eq!(fake.monitor("Meta-0").unwrap().mode, mode(1284, 2778, 120));
        // It goes with its lease alone, or with the connection.
        let other = mutter.add(&[mode(800, 600, 60)]).unwrap();
        assert_eq!(other.connector, "Meta-1");
        mutter.remove(&lease).unwrap();
        assert_eq!(fake.monitor("Meta-0"), None);
        assert!(fake.monitor("Meta-1").is_some());
        drop(mutter);
        let late = Instant::now() + Duration::from_secs(5);
        while fake.monitor("Meta-1").is_some() {
            assert!(Instant::now() < late, "it outlived us");
        }
    }

    #[test]
    fn changes_one_monitor_and_nothing_else() {
        let fake = Fake::new();
        let mut mutter = fake.connect();
        fake.change("DP-1", |one| {
            one.mode = mode(2560, 1440, 144);
            one.color = 1;
        });
        mutter
            .add(&[mode(1920, 1080, 60), mode(1280, 720, 60)])
            .unwrap();
        fake.change("DP-1", |one| {
            one.mode = mode(2560, 1440, 144);
            one.color = 1;
        });
        let before = fake.monitor("DP-1").unwrap();
        assert_eq!(mutter.set_mode("Meta-0", mode(1280, 720, 60)), Ok(true));
        assert_eq!(fake.monitor("Meta-0").unwrap().mode, mode(1280, 720, 60));
        assert_eq!(mutter.set_mode("Meta-0", mode(1280, 720, 75)), Ok(false));
        mutter.turn("Meta-0", Orientation::Portrait).unwrap();
        assert_eq!(fake.monitor("Meta-0").unwrap().transform, 1);
        assert_eq!(fake.monitor("DP-1").unwrap(), before, "HDR and all");
        mutter.make_primary("Meta-0").unwrap();
        assert!(fake.monitor("Meta-0").unwrap().primary);
        assert!(!fake.monitor("DP-1").unwrap().primary);
        // What is so already is no change.
        let applied = fake.state().applied;
        mutter.make_primary("Meta-0").unwrap();
        assert_eq!(fake.state().applied, applied);
        let gone = mutter.turn("Meta-7", Orientation::Portrait);
        assert!(matches!(gone, Err(Fault::Refused(_))), "{gone:?}");
        // It says why it takes none.
        fake.state().stubborn = true;
        let refused = mutter.turn("Meta-0", Orientation::Landscape);
        assert!(matches!(&refused, Err(Fault::Refused(why)) if why.contains("its taste")));
    }

    /// Mutter lists one that ended for a while, and crashes when it's told to
    /// show it.
    #[test]
    fn shows_nothing_that_ended() {
        let fake = Fake::new();
        let mut mutter = fake.connect();
        for _ in 0..2 {
            mutter.add(&[mode(1920, 1080, 60)]).unwrap();
        }
        let before = mutter.state().unwrap();
        assert_eq!(before.monitors.len(), 3);
        // Whether we heard of it by then or not.
        for wait in [Duration::from_millis(20), Duration::ZERO] {
            fake.stop_sharing();
            thread::sleep(wait);
            assert_eq!(fake.state().monitors.len(), 3, "they are listed still");
            assert_eq!(mutter.state().unwrap().monitors.len(), 1);
            for _ in 0..2 {
                mutter.add(&[mode(1920, 1080, 60)]).unwrap();
            }
            mutter.catch_up().unwrap();
            mutter.take_events();
        }
        // By a list from before.
        let known = mutter.state().unwrap();
        fake.stop_sharing();
        assert!(matches!(signal(&mut mutter)[0], Event::Closed(_)));
        assert_eq!(fake.state().monitors.len(), 3);
        let applied = fake.state().applied;
        let refused = mutter.apply(&known, &known.areas);
        assert!(matches!(refused, Err(Fault::Refused(_))), "{refused:?}");
        assert_eq!(fake.state().applied, applied, "GNOME wasn't even asked");
        let turned = mutter.turn("Meta-1", Orientation::Portrait);
        assert!(matches!(turned, Err(Fault::Refused(_))), "{turned:?}");
        mutter.make_primary("DP-1").unwrap();
    }

    /// What follows the monitors sees one change, not each of its steps.
    #[test]
    fn changes_several_in_one_go() {
        let fake = Fake::new();
        let mut mutter = fake.connect();
        let (phone, tablet) = (mode(1284, 2778, 120), mode(2048, 1536, 60));
        let added = mutter.exchange(&[], &[vec![phone], vec![tablet]]);
        let [first, second] = &added.unwrap()[..] else {
            panic!("two were asked for");
        };
        assert_eq!(fake.monitor(&first.connector).unwrap().mode, phone);
        assert_eq!(fake.monitor(&second.connector).unwrap().mode, tablet);
        assert!(mutter.holds(first) && mutter.holds(second));

        assert_eq!(fake.numbers(), [1, 2, 3]);
        let new = mutter.exchange(std::slice::from_ref(first), &[vec![tablet]]);
        let new = new.unwrap().remove(0);
        assert_eq!(fake.numbers(), [], "never two, and never four");
        assert!(!mutter.holds(first) && mutter.holds(&new));
        assert_eq!(new.connector, first.connector, "the lowest free one");
        assert_eq!(fake.monitor(&new.connector).unwrap().mode, tablet);
        mutter.exchange(&[second.clone(), new], &[]).unwrap();
        assert_eq!(fake.numbers(), [1], "never two");

        // Nothing is touched where the new one can't be.
        let lease = mutter.add(&[phone]).unwrap();
        fake.numbers();
        let refused = mutter.exchange(std::slice::from_ref(&lease), &[vec![]]);
        assert!(matches!(refused, Err(Fault::Refused(_))), "{refused:?}");
        assert!(mutter.holds(&lease));
        assert_eq!(fake.monitor(&lease.connector).unwrap().mode, phone);
        assert_eq!(fake.numbers(), []);

        // Where one of them fails, the other goes too, for good.
        fake.state().fails = 1;
        let refused = mutter.exchange(&[], &[vec![phone], vec![tablet]]);
        assert!(matches!(&refused, Err(Fault::Refused(why)) if why.contains("no more")));
        assert_eq!(mutter.state().unwrap().monitors.len(), 2);
        assert_eq!(fake.state().monitors.len(), 2);
        // What the lock screen ended is gone, however it's asked for.
        fake.lock();
        assert_eq!(mutter.remove(&lease), Ok(()));
        assert_eq!(fake.state().monitors.len(), 1);
    }

    /// Another program's may have had the same connector just before.
    #[test]
    fn tells_its_own_monitor_from_the_one_before() {
        let fake = Fake::new();
        let mut other = fake.connect();
        other.add(&[mode(800, 600, 60)]).unwrap();
        let mut mutter = fake.connect();
        fake.state().busy = Duration::from_secs(60);
        drop(other);
        let late = Instant::now() + Duration::from_secs(5);
        while !matches!(signal(&mut mutter)[0], Event::Closed(_)) {
            assert!(Instant::now() < late, "it went on");
        }
        assert_eq!(fake.monitor("Meta-0").unwrap().mode, mode(800, 600, 60));
        let lease = mutter.add(&[mode(1920, 1080, 60)]).unwrap();
        assert_eq!(lease.connector, "Meta-0");
        assert_eq!(fake.monitor("Meta-0").unwrap().mode, mode(1920, 1080, 60));
    }

    /// One that was the primary one goes on saying so.
    #[test]
    fn tells_which_monitor_is_the_primary_one() {
        let fake = Fake::new();
        let mut mutter = fake.connect();
        for _ in 0..2 {
            mutter.add(&[mode(1920, 1080, 60)]).unwrap();
        }
        let now = |mutter: &mut Mutter| {
            let areas = mutter.state().unwrap().areas;
            let mut primary = areas.iter().filter(|area| area.primary);
            let one = primary.next().and_then(Area::first).unwrap().to_string();
            assert!(primary.next().is_none(), "there is one");
            one
        };
        assert_eq!(now(&mut mutter), "DP-1");
        // As a person makes one it, in Settings: that leaves what it said of
        // the one before.
        for name in ["Meta-0", "DP-1", "Meta-1", "DP-1"] {
            fake.make_primary(name);
            assert_eq!(now(&mut mutter), name);
        }
        assert_eq!(fake.claims(), ["DP-1", "Meta-0", "Meta-1"]);
        // As we do, nothing is left.
        mutter.make_primary("Meta-0").unwrap();
        assert_eq!(fake.claims(), ["Meta-0"]);
        assert_eq!(now(&mut mutter), "Meta-0");
        fake.make_primary("Meta-1");
        assert_eq!(fake.claims(), ["Meta-0", "Meta-1"]);
        assert_eq!(now(&mut mutter), "Meta-1", "it did not say so before");
    }

    #[test]
    fn hears_what_happens() {
        let fake = Fake::new();
        let mut mutter = fake.connect();
        fake.plug("DP-2");
        assert_eq!(signal(&mut mutter), [Event::Changed]);
        let lease = mutter.add(&[mode(1920, 1080, 60)]).unwrap();
        mutter.catch_up().unwrap();
        mutter.take_events();
        assert_eq!(mutter.lets_in(), Ok(true));

        fake.lock();
        let events = signal(&mut mutter);
        assert_eq!(events[0], Event::Closed(lease.session));
        assert_eq!(mutter.lets_in(), Ok(false));
        let locked = mutter.add(&[mode(1920, 1080, 60)]);
        assert!(matches!(&locked, Err(Fault::Refused(why)) if why.contains("locked")));
        mutter.catch_up().unwrap();
        mutter.take_events();
        fake.unlock();
        assert_eq!(signal(&mut mutter), [Event::Unlocked]);
        // The session that was begun to see was closed by the lock.
        mutter.add(&[mode(1920, 1080, 60)]).unwrap();
        assert!(fake.monitor("Meta-0").is_some());
    }
}

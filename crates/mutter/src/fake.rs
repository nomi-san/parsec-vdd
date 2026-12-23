//! A made-up GNOME for the tests, at the other end of a connection or on a
//! bus. It answers as Mutter's source does, and lays its monitors out anew
//! whenever one comes or goes that it has no layout for.

use std::collections::BTreeMap;
use std::os::fd::AsFd;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use vdd_core::Mode;
use vdd_session::Fault;
use vdd_session::bus::{Bus, DAEMON, In, Message, Out, Value};

use crate::mutter::{Mutter, VENDOR};

/// The names it has on a bus.
const NAMES: [&str; 4] = [
    "org.gnome.Shell",
    "org.gnome.Mutter.DisplayConfig",
    "org.gnome.Mutter.ScreenCast",
    "org.gnome.ScreenSaver",
];
const CONFIG: &str = "org.gnome.Mutter.DisplayConfig";
const CAST: &str = "org.gnome.Mutter.ScreenCast";
const SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";
const DENIED: &str = "org.freedesktop.DBus.Error.AccessDenied";
const INVALID: &str = "org.freedesktop.DBus.Error.InvalidArgs";
const FAILED: &str = "org.freedesktop.DBus.Error.Failed";

pub const fn mode(width: u32, height: u32, hz: u32) -> Mode {
    Mode { width, height, hz }
}

/// A monitor, and how it's shown while it's on.
#[derive(Debug, Clone, PartialEq)]
pub struct FakeMonitor {
    pub connector: String,
    vendor: String,
    serial: String,
    modes: Vec<Mode>,
    pub on: bool,
    pub mode: Mode,
    pub place: (i32, i32),
    pub scale: f64,
    pub transform: u32,
    pub primary: bool,
    /// Its area says that it's the primary one. It goes on saying so while it
    /// stays the same, its number among the areas too.
    claims: bool,
    number: usize,
    /// 1 is HDR.
    pub color: u32,
    /// Its session ended, and it with it: it's only listed still.
    ended: bool,
}

#[derive(Debug)]
struct Session {
    /// The connection it goes with.
    owner: String,
    /// The modes of its monitor, once it's asked for.
    modes: Vec<Mode>,
    /// The monitor, once it's started.
    connector: Option<String>,
}

#[derive(Debug)]
pub struct State {
    pub version: String,
    pub monitors: Vec<FakeMonitor>,
    /// How it was asked to have its monitors, as often as it did.
    pub applied: usize,
    /// Why it takes no arrangement, if it doesn't.
    pub stubborn: bool,
    /// How many virtual monitors it adds before it fails to, where it's to
    /// fail.
    pub fails: usize,
    /// How long it takes until it has nothing else to do: only then does it
    /// look which of its virtual monitors ended.
    pub busy: Duration,
    /// When it does.
    due: Option<Instant>,
    /// How many monitors were on, and since when: each time that was another
    /// number.
    pub numbers: Vec<(Instant, usize)>,
    number: usize,
    locked: bool,
    serial: u32,
    sessions: BTreeMap<String, Session>,
    /// What a person had it store, by the set of monitors.
    stored: BTreeMap<Vec<(String, String)>, Vec<FakeMonitor>>,
    counted: u32,
    connections: u32,
    /// Every signal there was.
    said: Vec<Signal>,
}

/// The made-up GNOME; clones are the same one.
#[derive(Debug, Clone)]
pub struct Fake(Arc<Mutex<State>>);

impl Fake {
    /// One with a monitor, `DP-1` at 2560 x 1440, 144 Hz.
    pub fn new() -> Self {
        let fake = Self(Arc::new(Mutex::new(State {
            version: "50.1".into(),
            monitors: Vec::new(),
            applied: 0,
            stubborn: false,
            fails: usize::MAX,
            busy: Duration::from_millis(40),
            due: None,
            numbers: Vec::new(),
            number: 0,
            locked: false,
            serial: 1,
            sessions: BTreeMap::new(),
            stored: BTreeMap::new(),
            counted: 0,
            connections: 0,
            said: Vec::new(),
        })));
        fake.plug("DP-1");
        fake
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Plug a monitor in, or take it out.
    pub fn plug(&self, connector: &str) {
        let modes = vec![
            mode(2560, 1440, 60),
            mode(2560, 1440, 144),
            mode(1920, 1080, 60),
        ];
        self.state()
            .add(connector, "DEL", &format!("S-{connector}"), modes);
    }

    pub fn unplug(&self, connector: &str) {
        let mut state = self.state();
        state.monitors.retain(|one| one.connector != connector);
        state.lay_out();
    }

    pub fn monitor(&self, connector: &str) -> Option<FakeMonitor> {
        let state = self.state();
        let mut monitors = state.monitors.iter();
        monitors.find(|one| one.connector == connector).cloned()
    }

    /// Change a monitor as a person does in Settings, and keep it.
    pub fn change(&self, connector: &str, change: impl FnOnce(&mut FakeMonitor)) {
        let mut next = self.state().monitors.clone();
        let mut monitors = next.iter_mut();
        change(monitors.find(|one| one.connector == connector).unwrap());
        self.keep(next);
    }

    /// Change every monitor, likewise.
    pub fn arrange(&self, change: impl FnMut(&mut FakeMonitor)) {
        let mut next = self.state().monitors.clone();
        next.iter_mut().for_each(change);
        self.keep(next);
    }

    pub fn make_primary(&self, connector: &str) {
        self.arrange(|one| one.primary = one.connector == connector);
    }

    fn keep(&self, next: Vec<FakeMonitor>) {
        verify(&next).unwrap();
        let mut state = self.state();
        let set = state.set();
        state.stored.insert(set, next.clone());
        state.show(next);
    }

    /// The numbers of monitors there were since this was last asked.
    pub fn numbers(&self) -> Vec<usize> {
        let numbers = std::mem::take(&mut self.state().numbers);
        numbers.into_iter().map(|(_, number)| number).collect()
    }

    /// The monitors whose areas say that they are the primary one.
    pub fn claims(&self) -> Vec<String> {
        let state = self.state();
        let claims = state.monitors.iter().filter(|one| one.on && one.claims);
        claims.map(|one| one.connector.clone()).collect()
    }

    /// Lock the screen: every session ends, and none is begun.
    pub fn lock(&self) {
        let mut state = self.state();
        state.locked = true;
        state.close(|_| true);
        state.say("/org/gnome/ScreenSaver", NAMES[3], "ActiveChanged", |out| {
            out.bool(true);
        });
    }

    pub fn unlock(&self) {
        let mut state = self.state();
        state.locked = false;
        state.say("/org/gnome/ScreenSaver", NAMES[3], "ActiveChanged", |out| {
            out.bool(false);
        });
    }

    /// Press the button that stops sharing the screen.
    pub fn stop_sharing(&self) {
        self.state().close(|_| true);
    }

    pub fn connect(&self) -> Mutter {
        self.try_connect().unwrap().unwrap()
    }

    pub fn try_connect(&self) -> Result<Option<Mutter>, Fault> {
        let (near, far) = Bus::pair().unwrap();
        self.serve(far, false);
        Mutter::over(near)
    }

    /// Be the GNOME of this session's bus, for as long as the test runs.
    pub fn take_the_bus(&self) {
        let mut bus = Bus::open().unwrap();
        for name in NAMES {
            assert!(bus.own(name).unwrap(), "{name} is there already");
        }
        let gone = format!(
            "type='signal',sender='{0}',interface='{0}',member='NameOwnerChanged'",
            DAEMON.name
        );
        bus.listen(&gone).unwrap();
        self.serve(bus, true);
    }

    fn serve(&self, mut bus: Bus, shared: bool) {
        let state = Arc::clone(&self.0);
        let (own, mut heard) = {
            let mut state = state.lock().unwrap();
            state.connections += 1;
            (format!("p{}", state.connections), state.said.len())
        };
        thread::spawn(move || {
            // Until the other end is gone.
            while turn(&mut bus, &state, shared, &own, &mut heard).is_some() {}
            let busy = {
                let mut state = state.lock().unwrap();
                state.close(|session| session.owner == own);
                state.busy
            };
            thread::sleep(busy);
            state.lock().unwrap().tidy_up();
        });
    }
}

impl Default for Fake {
    fn default() -> Self {
        Self::new()
    }
}

/// Answer what was asked, and say what happened: none once it's over.
fn turn(
    bus: &mut Bus,
    state: &Mutex<State>,
    shared: bool,
    own: &str,
    heard: &mut usize,
) -> Option<()> {
    while let Some(message) = bus.take().ok()? {
        let mut state = state.lock().unwrap();
        // What happened before it's asked is said before the answer.
        tell(bus, state.news(heard))?;
        if !message.is_call() {
            let mut args = In::new(&message.body);
            let (name, _was, now) = (args.string(), args.string(), args.string());
            if let (Some(name), Some("")) = (name, now) {
                state.close(|session| session.owner == name);
            }
            continue;
        }
        let owner = message.sender().filter(|_| shared).unwrap_or(own);
        match state.answer(owner, &message) {
            Ok(body) => bus.answer(&message, &body).ok()?,
            Err((name, text)) => bus.refuse(&message, name, &text).ok()?,
        }
    }
    let news = {
        let mut state = state.lock().unwrap();
        state.tidy_up();
        state.news(heard)
    };
    tell(bus, news)?;
    vdd_session::wait([bus.as_fd()], Some(Duration::from_millis(2))).ok()?;
    bus.read().ok()
}

fn tell(bus: &mut Bus, news: Vec<Signal>) -> Option<()> {
    for (path, interface, member, body) in news {
        bus.signal(&path, interface, member, &body).ok()?;
    }
    Some(())
}

/// Its object, interface, name and body.
type Signal = (String, &'static str, &'static str, Out);
type Answer = Result<Out, (&'static str, String)>;

impl State {
    fn say(
        &mut self,
        path: &str,
        interface: &'static str,
        member: &'static str,
        write: impl FnOnce(&mut Out),
    ) {
        let mut body = Out::default();
        write(&mut body);
        self.said.push((path.into(), interface, member, body));
    }

    /// What was said since the first `heard`.
    fn news(&self, heard: &mut usize) -> Vec<Signal> {
        let news = self.said[*heard..].to_vec();
        *heard = self.said.len();
        news
    }

    fn changed(&mut self) {
        let number = self.monitors.iter().filter(|one| one.on).count();
        if number != self.number {
            self.number = number;
            self.numbers.push((Instant::now(), number));
        }
        self.serial += 1;
        self.say(
            "/org/gnome/Mutter/DisplayConfig",
            CONFIG,
            "MonitorsChanged",
            |_| {},
        );
    }

    fn set(&self) -> Vec<(String, String)> {
        let one = |one: &FakeMonitor| (one.connector.clone(), one.serial.clone());
        let mut set: Vec<_> = self.monitors.iter().map(one).collect();
        set.sort();
        set
    }

    fn add(&mut self, connector: &str, vendor: &str, serial: &str, modes: Vec<Mode>) {
        let first = modes[0];
        self.monitors.push(FakeMonitor {
            connector: connector.into(),
            vendor: vendor.into(),
            serial: serial.into(),
            modes,
            on: true,
            mode: first,
            place: (0, 0),
            scale: 1.0,
            transform: 0,
            primary: false,
            claims: false,
            number: 0,
            color: 0,
            ended: false,
        });
        self.lay_out();
    }

    /// The set of monitors is another: as it was stored for that, else side by
    /// side, each as it comes from its maker.
    fn lay_out(&mut self) {
        self.monitors.retain(|one| !one.ended);
        self.due = None;
        if let Some(stored) = self.stored.get(&self.set()) {
            return self.show(stored.clone());
        }
        let pixels = |one: &FakeMonitor| one.mode.width * one.mode.height;
        let was = self.monitors.iter().position(|one| one.primary);
        let mut x = 0;
        let mut next = self.monitors.clone();
        for (number, one) in next.iter_mut().enumerate() {
            *one = FakeMonitor {
                number,
                on: true,
                mode: one.modes[0],
                place: (x, 0),
                scale: 1.0,
                transform: 0,
                primary: false,
                color: 0,
                ..one.clone()
            };
            x += one.mode.width.cast_signed();
        }
        let largest = next.iter().map(pixels).max();
        let largest = next.iter().position(|one| Some(pixels(one)) == largest);
        if let Some(at) = was.or(largest) {
            next[at].primary = true;
        }
        self.show(next);
    }

    /// Show the monitors as `next` has them. Mutter goes through the areas in
    /// their order, and makes all of them anew from the first that is another.
    fn show(&mut self, mut next: Vec<FakeMonitor>) {
        let mut on: Vec<_> = next.iter_mut().filter(|one| one.on).collect();
        on.sort_by_key(|one| one.number);
        let mut same = true;
        for one in on {
            let mut was = self.monitors.iter();
            let was = was.find(|was| was.on && was.number == one.number);
            let is = |one: &FakeMonitor| (one.connector.clone(), one.rect(), one.transform);
            same &= was.is_some_and(|was| is(was) == is(one));
            one.claims = one.primary || same && was.is_some_and(|was| was.claims);
        }
        self.monitors = next;
        self.changed();
    }

    /// End the sessions that `is` picks, and their monitors with them, which
    /// are listed until it finds the time.
    fn close(&mut self, is: impl Fn(&Session) -> bool) {
        let ended: Vec<_> = self.sessions.extract_if(.., |_, one| is(one)).collect();
        for (path, session) in ended {
            self.say(&path, SESSION, "Closed", |_| {});
            for one in &mut self.monitors {
                if session.connector.as_ref() == Some(&one.connector) {
                    one.ended = true;
                    self.due = self.due.or(Some(Instant::now() + self.busy));
                }
            }
        }
    }

    /// Drop the monitors that ended, once there's time for that.
    fn tidy_up(&mut self) {
        if self.due.is_some_and(|due| Instant::now() >= due) {
            self.lay_out();
        }
    }

    fn answer(&mut self, owner: &str, call: &Message) -> Answer {
        let mut args = In::new(&call.body);
        let mut out = Out::default();
        let interface = call.interface.as_deref().unwrap_or_default();
        let path = call.path.clone().unwrap_or_default();
        match (interface, call.member.as_deref().unwrap_or_default()) {
            // The bus' own part, where there is none between us.
            ("org.freedesktop.DBus", "AddMatch") => {}
            ("org.freedesktop.DBus", "NameHasOwner") => {
                out.bool(args.string().is_some_and(|name| NAMES.contains(&name)));
            }
            ("org.freedesktop.DBus.Properties", "Get") => {
                out.value(Value::Text(&self.version));
            }
            (CONFIG, "GetCurrentState") => self.describe(&mut out),
            (CONFIG, "GetResources") => self.outputs(&mut out),
            (CONFIG, "ApplyMonitorsConfig") => {
                self.arrange(&mut args)?;
            }
            (CAST, "CreateSession") if self.locked => {
                return Err((DENIED, "Session creation inhibited".into()));
            }
            (CAST, "CreateSession") => {
                self.counted += 1;
                let path = format!("/org/gnome/Mutter/ScreenCast/Session/u{}", self.counted);
                let session = Session {
                    owner: owner.into(),
                    modes: Vec::new(),
                    connector: None,
                };
                self.sessions.insert(path.clone(), session);
                out.string(&path);
            }
            (SESSION, member) => {
                let session = self.sessions.get_mut(&path);
                let Some(session) = session.filter(|one| one.owner == owner) else {
                    return Err((DENIED, "Permission denied".into()));
                };
                match member {
                    "RecordVirtual" => {
                        session.modes = wanted(&mut args)?;
                        out.string("/org/gnome/Mutter/ScreenCast/Stream/u1");
                    }
                    "Start" if self.fails == 0 => {
                        return Err((FAILED, "There are no more".into()));
                    }
                    "Start" => {
                        self.fails -= 1;
                        let modes = session.modes.clone();
                        let there = |n: &u32| {
                            let name = format!("Meta-{n}");
                            let mut monitors = self.monitors.iter();
                            monitors.all(|one| one.ended || one.connector != name)
                        };
                        let free = (0..).find(there).unwrap_or_default();
                        let connector = format!("Meta-{free}");
                        session.connector = Some(connector.clone());
                        self.counted += 1;
                        let serial = format!("0x{:06x}", self.counted);
                        self.add(&connector, VENDOR, &serial, modes);
                    }
                    "Stop" if session.connector.is_none() => {
                        return Err((FAILED, "Session not started".into()));
                    }
                    _ => {
                        let connector = session.connector.clone();
                        self.close(|one| one.connector == connector);
                    }
                }
            }
            (_, member) => return Err((INVALID, format!("There is no {member}"))),
        }
        Ok(out)
    }

    fn describe(&self, out: &mut Out) {
        out.u32(self.serial);
        out.array("((ssss)a(siiddada{sv})a{sv})", |out| {
            for one in &self.monitors {
                out.structure(|out| {
                    out.structure(|out| one.spec(out));
                    out.array("(siiddada{sv})", |out| {
                        for mode in &one.modes {
                            one.describe_mode(out, *mode);
                        }
                    });
                    out.array("{sv}", |out| {
                        out.entry(|out| {
                            out.string("is-builtin").value(Value::Bool(false));
                        });
                        out.entry(|out| {
                            out.string("supported-color-modes").variant("au", |out| {
                                out.array("u", |out| {
                                    out.u32(0).u32(1);
                                });
                            });
                        });
                        out.entry(|out| {
                            out.string("color-mode").value(Value::U32(one.color));
                        });
                    });
                });
            }
        });
        out.array("(iiduba(ssss)a{sv})", |out| {
            for one in self.monitors.iter().filter(|one| one.on) {
                out.structure(|out| {
                    out.i32(one.place.0).i32(one.place.1).f64(one.scale);
                    out.u32(one.transform).bool(one.claims);
                    out.array("(ssss)", |out| {
                        out.structure(|out| one.spec(out));
                    });
                    out.array("{sv}", |_| {});
                });
            }
        });
        out.array("{sv}", |out| {
            out.entry(|out| {
                out.string("layout-mode").value(Value::U32(1));
            });
            out.entry(|out| {
                out.string("supports-changing-layout-mode")
                    .value(Value::Bool(true));
            });
        });
    }

    fn outputs(&self, out: &mut Out) {
        out.u32(self.serial);
        out.array("(uxiiiiiuaua{sv})", |_| {});
        // The virtual ones are left out.
        let real = self.monitors.iter().filter(|one| one.vendor != VENDOR);
        out.array("(uxiausauaua{sv})", |out| {
            for one in real {
                out.structure(|out| {
                    out.u32(0).i64(0).i32(-1);
                    out.array("u", |out| {
                        out.u32(0);
                    });
                    out.string(&one.connector);
                    out.array("u", |_| {}).array("u", |_| {});
                    out.array("{sv}", |out| {
                        out.entry(|out| {
                            out.string("primary").value(Value::Bool(one.primary));
                        });
                    });
                });
            }
        });
        out.array("(uxuudu)", |_| {}).i32(0).i32(0);
    }

    /// Take an arrangement, by Mutter's rules.
    fn arrange(&mut self, args: &mut In<'_>) -> Result<(), (&'static str, String)> {
        self.applied += 1;
        let no = |why: &str| (INVALID, why.to_string());
        if args.u32() != Some(self.serial) {
            let why = "The requested configuration is based on stale information";
            return Err((DENIED, why.into()));
        }
        if self.stubborn {
            return Err(no("Monitor configuration is not to its taste"));
        }
        assert_eq!(args.u32(), Some(1), "nothing that GNOME asks about");
        let mut next = self.monitors.clone();
        for one in &mut next {
            (one.on, one.primary) = (false, false);
        }
        let areas = args.array("(", |args| {
            let place = (args.structure().i32()?, args.i32()?);
            let (scale, transform, primary) = (args.f64()?, args.u32()?, args.bool()?);
            let shown = args.array("(", |args| {
                let connector = args.structure().string()?;
                Some((connector, args.string()?, args.dictionary()))
            })?;
            Some((place, scale, transform, primary, shown))
        });
        let areas = areas.ok_or(no("What?"))?;
        for (number, (place, scale, transform, primary, shown)) in areas.into_iter().enumerate() {
            for (connector, id, settings) in shown {
                let one = next.iter_mut().find(|one| one.connector == connector);
                let one = one.ok_or(no("Invalid connector specified"))?;
                let mode = one.modes.iter().find(|mode| name(**mode) == id);
                one.mode = *mode.ok_or(no("Invalid mode specified"))?;
                if !scales(one.mode).contains(&scale) {
                    return Err(no("Scale not valid for resolution"));
                }
                (one.on, one.place, one.scale) = (true, place, scale);
                (one.transform, one.primary, one.number) = (transform, primary, number);
                // What isn't said is as the maker made it.
                let color = settings.iter().find(|(key, _)| *key == "color-mode");
                one.color = match color {
                    Some((_, Value::U32(color))) => *color,
                    _ => 0,
                };
            }
        }
        verify(&next).map_err(no)?;
        let ended = next.iter().find(|one| one.on && one.ended);
        if let Some(FakeMonitor { connector, .. }) = ended {
            panic!("GNOME crashes: it's to show {connector}, which ended");
        }
        self.show(next);
        Ok(())
    }
}

/// What Mutter wants of every arrangement.
fn verify(monitors: &[FakeMonitor]) -> Result<(), &'static str> {
    let on: Vec<_> = monitors.iter().filter(|one| one.on).collect();
    let rects: Vec<_> = on.iter().map(|one| one.rect()).collect();
    if on.iter().filter(|one| one.primary).count() != 1 {
        return Err("Config is missing primary logical");
    }
    let least = |of: fn(&(i32, i32, i32, i32)) -> i32| rects.iter().map(of).min();
    if least(|rect| rect.0) != Some(0) || least(|rect| rect.1) != Some(0) {
        return Err("Logical monitors positions are offset");
    }
    // Each as left, top, right and bottom.
    for (at, a) in rects.iter().enumerate() {
        for b in &rects[at + 1..] {
            if a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3 {
                return Err("Logical monitors overlap");
            }
        }
    }
    let adjacent = |a: &(i32, i32, i32, i32), b: &(i32, i32, i32, i32)| {
        let beside = (a.0 == b.2 || a.2 == b.0) && !(a.3 <= b.1 || a.1 >= b.3);
        let above = (a.1 == b.3 || a.3 == b.1) && !(a.2 <= b.0 || a.0 >= b.2);
        beside || above
    };
    let mut reached = vec![0];
    let mut at = 0;
    while at < reached.len() {
        for other in 0..rects.len() {
            if !reached.contains(&other) && adjacent(&rects[reached[at]], &rects[other]) {
                reached.push(other);
            }
        }
        at += 1;
    }
    if reached.len() < rects.len() {
        return Err("Logical monitors not adjacent");
    }
    Ok(())
}

impl FakeMonitor {
    fn spec(&self, out: &mut Out) {
        out.string(&self.connector).string(&self.vendor);
        out.string("A Monitor").string(&self.serial);
    }

    fn describe_mode(&self, out: &mut Out, mode: Mode) {
        out.structure(|out| {
            out.string(&name(mode)).i32(mode.width.cast_signed());
            out.i32(mode.height.cast_signed())
                .f64(mode.hz.into())
                .f64(1.0);
            out.array("d", |out| {
                for scale in scales(mode) {
                    out.f64(scale);
                }
            });
            out.array("{sv}", |out| {
                if mode == self.mode && self.on {
                    out.entry(|out| {
                        out.string("is-current").value(Value::Bool(true));
                    });
                }
                if mode == self.modes[0] {
                    out.entry(|out| {
                        out.string("is-preferred").value(Value::Bool(true));
                    });
                }
            });
        });
    }

    /// Its left, top, right and bottom on the desktop.
    fn rect(&self) -> (i32, i32, i32, i32) {
        let (width, height) = match self.transform % 2 {
            0 => (self.mode.width, self.mode.height),
            _ => (self.mode.height, self.mode.width),
        };
        let scaled = |pixels: u32| (f64::from(pixels) / self.scale).round() as i32;
        let (x, y) = self.place;
        (x, y, x + scaled(width), y + scaled(height))
    }
}

/// Mutter's name for a mode.
fn name(mode: Mode) -> String {
    format!("{}x{}@{}.000", mode.width, mode.height, mode.hz)
}

/// Those that make whole pixels of it.
fn scales(mode: Mode) -> Vec<f64> {
    let whole = |scale: &f64| {
        let divides = |pixels: u32| (f64::from(pixels) / scale).fract() == 0.0;
        divides(mode.width) && divides(mode.height)
    };
    [1.0, 1.25, 1.5, 2.0].into_iter().filter(whole).collect()
}

/// The modes a virtual monitor is asked to have.
fn wanted(args: &mut In<'_>) -> Result<Vec<Mode>, (&'static str, String)> {
    let mut modes: Vec<(Mode, bool)> = Vec::new();
    let read = args.array("{", |args| {
        match (args.structure().string()?, args.kind()?) {
            ("modes", "aa{sv}") => modes = args.array("a", described)?,
            ("cursor-mode", "u") => drop(args.u32()?),
            ("is-platform", "b") => drop(args.bool()?),
            _ => return None,
        }
        Some(())
    });
    if read.is_none() || modes.iter().filter(|(_, first)| *first).count() != 1 {
        let why = "Exactly one mode must be preferred";
        return Err((INVALID, why.into()));
    }
    // One this small is only there as the first.
    modes.sort_by_key(|(_, first)| !first);
    modes.retain(|(mode, first)| *first || mode.width * mode.height >= 800 * 480);
    Ok(modes.into_iter().map(|(mode, _)| mode).collect())
}

/// A mode, and whether it's the first one to be shown.
fn described(args: &mut In<'_>) -> Option<(Mode, bool)> {
    let (mut mode, mut first) = (mode(0, 0, 60), false);
    args.array("{", |args| {
        match (args.structure().string()?, args.kind()?) {
            ("size", "(uu)") => {
                (mode.width, mode.height) = (args.structure().u32()?, args.u32()?);
            }
            ("refresh-rate", "d") => mode.hz = args.f64()? as u32,
            ("is-preferred", "b") => first = args.bool()?,
            _ => return None,
        }
        Some(())
    })?;
    Some((mode, first))
}

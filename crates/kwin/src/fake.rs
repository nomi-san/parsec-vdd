//! A made-up KWin for the tests, at the other end of a socket. It answers as
//! KWin's source does, in the ways its versions have, and keeps what KWin
//! keeps of an output between two of the same name.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use vdd_core::Mode;
use vdd_session::wayland::{Args, Event, Reader, Wire};

use crate::kwin::KWin;

/// The versions that differ in how they are talked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plasma {
    /// Outputs one by one, and no modes for a virtual one.
    V6_3,
    /// Outputs one by one, and custom modes by size and rate.
    V6_6,
    /// Outputs in a list.
    V6_7,
    /// Custom modes by their timings, and no permission needed.
    V6_8,
}

impl Plasma {
    pub const ALL: [Self; 4] = [Self::V6_3, Self::V6_6, Self::V6_7, Self::V6_8];

    fn management(self) -> u32 {
        match self {
            Self::V6_3 => 12,
            Self::V6_6 => 19,
            Self::V6_7 => 21,
            Self::V6_8 => 22,
        }
    }

    fn lists(self) -> bool {
        matches!(self, Self::V6_7 | Self::V6_8)
    }

    pub fn takes_modes(self) -> bool {
        self != Self::V6_3
    }
}

/// An output's mode: its size, its rate in mHz, and whether it's a custom one.
type FakeMode = ((u32, u32), u32, bool);

#[derive(Debug, Clone, PartialEq)]
pub struct FakeOutput {
    /// Another one each time it's added.
    pub number: u32,
    pub name: String,
    pub shown: String,
    /// Turned on.
    pub on: bool,
    pub position: (i32, i32),
    pub transform: u32,
    pub scale: f64,
    pub modes: Vec<FakeMode>,
    pub current: usize,
    /// Its place in the order, once it was given one.
    priority: u32,
    /// The connection whose screencast it lives with.
    owner: Option<u32>,
}

#[derive(Debug)]
pub struct State {
    pub plasma: Plasma,
    pub outputs: Vec<FakeOutput>,
    /// Whether a `.desktop` file grants us the screencast.
    pub permitted: bool,
    /// Why the next screencast fails, if it does.
    pub fails: Option<String>,
    /// Another session has the screen. KWin changes no output then, and a new
    /// one is off.
    pub away: bool,
    /// Busy with something else: it takes in nothing, and says nothing.
    pub busy: bool,
    /// What was kept of each name.
    memory: HashMap<String, FakeOutput>,
    /// Every connection is closed that is not newer than this.
    hung_up: u32,
    connections: u32,
    numbers: u32,
}

/// The made-up KWin; clones are the same one.
#[derive(Debug, Clone)]
pub struct Fake(Arc<Mutex<State>>);

impl Fake {
    /// One with a monitor, `DP-1` at 2560 x 1440, 120 Hz.
    pub fn new(plasma: Plasma) -> Self {
        let fake = Self(Arc::new(Mutex::new(State {
            plasma,
            outputs: Vec::new(),
            permitted: true,
            fails: None,
            away: false,
            busy: false,
            memory: HashMap::new(),
            hung_up: 0,
            connections: 0,
            numbers: 0,
        })));
        fake.plug("DP-1");
        fake
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Plug a monitor in, or take it out.
    pub fn plug(&self, name: &str) {
        let modes = vec![
            ((2560, 1440), 119_998, false),
            ((1920, 1080), 60_000, false),
        ];
        self.state().add(name, "Some Monitor", modes, None);
    }

    pub fn unplug(&self, name: &str) {
        self.state().outputs.retain(|output| output.name != name);
    }

    pub fn output(&self, name: &str) -> Option<FakeOutput> {
        let state = self.state();
        state.outputs.iter().find(|o| o.name == name).cloned()
    }

    /// Change an output as a person does in System Settings.
    pub fn change(&self, name: &str, change: impl FnOnce(&mut FakeOutput)) {
        let mut state = self.state();
        let output = state.outputs.iter_mut().find(|o| o.name == name).unwrap();
        change(output);
        let kept = output.clone();
        state.memory.insert(name.into(), kept);
    }

    /// End every connection, as when KWin crashes, and wait until the displays
    /// that were theirs are gone. What it keeps, it keeps.
    pub fn hang_up(&self) {
        let mut state = self.state();
        state.hung_up = state.connections;
        let last = Some(state.hung_up);
        while state
            .outputs
            .iter()
            .any(|o| o.owner.is_some() && o.owner <= last)
        {
            drop(state);
            thread::sleep(Duration::from_millis(1));
            state = self.state();
        }
    }

    pub fn connect(&self) -> KWin {
        let (near, far) = UnixStream::pair().unwrap();
        self.serve(far);
        KWin::over(near).unwrap()
    }

    /// Connect as one who waits no longer than `patience` for an answer.
    pub fn connect_hasty(&self, patience: Duration) -> KWin {
        let mut kwin = self.connect();
        kwin.patience = patience;
        kwin
    }

    /// Be the compositor whose socket is at `path`, for as long as the test
    /// runs.
    pub fn listen(&self, path: &Path) {
        // One that was there before left its socket.
        let _ = std::fs::remove_file(path);
        let listener = UnixListener::bind(path).unwrap();
        let fake = self.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                fake.serve(stream.unwrap());
            }
        });
    }

    fn serve(&self, far: UnixStream) {
        let state = Arc::clone(&self.0);
        let number = {
            let mut state = state.lock().unwrap();
            state.connections += 1;
            state.connections
        };
        thread::spawn(move || {
            let mut server = Server {
                wire: Wire::new(far, "KWin's client").unwrap(),
                state,
                number,
                objects: HashMap::new(),
                next: 0xFF00_0000,
                registry: 0,
                list: None,
                order: None,
                announced: BTreeMap::new(),
                told: Vec::new(),
            };
            // Until the other end is gone, or we hang up.
            while server.turn().is_some() {}
            server.leave();
        });
    }
}

impl State {
    fn add(&mut self, name: &str, shown: &str, modes: Vec<FakeMode>, owner: Option<u32>) {
        self.numbers += 1;
        let right = self
            .outputs
            .iter()
            .map(|o| o.position.0 + o.modes[o.current].0.0 as i32)
            .max();
        let mut output = FakeOutput {
            number: self.numbers,
            name: name.into(),
            shown: shown.into(),
            on: !self.away,
            position: (right.unwrap_or(0), 0),
            transform: 0,
            scale: 1.0,
            modes,
            current: 0,
            priority: u32::MAX,
            owner,
        };
        if let Some(kept) = self.memory.get(name) {
            output.on &= kept.on;
            output.position = kept.position;
            output.transform = kept.transform;
            output.scale = kept.scale;
            if self.plasma.takes_modes() {
                output.modes.extend(kept.modes.iter().filter(|mode| mode.2));
                let at = kept.modes[kept.current];
                output.current = output.modes.iter().position(|m| *m == at).unwrap_or(0);
            }
        }
        self.outputs.push(output);
    }

    /// The primary one first.
    fn order(&mut self) {
        self.outputs.sort_by_key(|output| output.priority);
    }

    fn keep(&mut self, number: u32) {
        if let Some(output) = self.outputs.iter().find(|o| o.number == number) {
            self.memory.insert(output.name.clone(), output.clone());
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Obj {
    Management,
    Screencast,
    /// Of the output with this number.
    Device(u32),
    ModeOf(u32, FakeMode),
    Stream(u32),
    Configuration(Vec<Change>),
    ModeList {
        size: (u32, u32),
        rate: u32,
        modes: Vec<FakeMode>,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum Change {
    On(u32, bool),
    Turn(u32, u32),
    /// 1 is the primary one's.
    Priority(u32, u32),
    Mode(u32, FakeMode),
    CustomModes(u32, Vec<FakeMode>),
}

/// One connection's other end.
struct Server {
    wire: Wire,
    state: Arc<Mutex<State>>,
    number: u32,
    objects: HashMap<u32, Obj>,
    next: u32,
    registry: u32,
    list: Option<u32>,
    order: Option<u32>,
    /// The outputs said so far, by number: each as it was last said, and its
    /// objects at the client.
    announced: BTreeMap<u32, (Option<FakeOutput>, HashSet<u32>)>,
    told: Vec<String>,
}

/// The first global of an output, where each is one.
const FIRST_DEVICE: u32 = 100;

impl Server {
    /// Answer one request, or say what changed; none once it's over.
    fn turn(&mut self) -> Option<()> {
        if self.state.lock().unwrap().hung_up >= self.number {
            return None;
        }
        if self.state.lock().unwrap().busy {
            thread::sleep(Duration::from_millis(2));
            return Some(());
        }
        while let Some(request) = self.wire.event().ok()? {
            self.request(request)?;
        }
        self.tell()?;
        let soon = Instant::now() + Duration::from_millis(2);
        self.wire.read(soon).ok().map(drop)
    }

    fn leave(&mut self) {
        let mut state = self.state.lock().unwrap();
        state.outputs.retain(|o| o.owner != Some(self.number));
    }

    fn say(&mut self, object: u32, opcode: u16, args: Args) -> Option<()> {
        self.wire.send(object, opcode, &args).ok()
    }

    fn new_object(&mut self, object: Obj) -> u32 {
        self.next += 1;
        self.objects.insert(self.next, object);
        self.next
    }

    fn request(&mut self, request: Event) -> Option<()> {
        let mut args = Reader::new(&request.body);
        if request.object == 1 {
            let new = args.u32()?;
            if request.opcode == 1 {
                self.registry = new;
                return self.globals();
            }
            // Whatever was asked before is done, and said, by now.
            self.tell()?;
            return self.say(new, 0, Args::default().u32(0));
        }
        if request.object == self.registry {
            let (name, _interface, _version) = (args.u32()?, args.string()?, args.u32()?);
            return self.bind(name, args.u32()?);
        }
        let object = self.objects.get(&request.object)?.clone();
        match (object, request.opcode) {
            (Obj::Management, 0) => {
                self.objects
                    .insert(args.u32()?, Obj::Configuration(Vec::new()));
            }
            (Obj::Management, _) => {
                let list = Obj::ModeList {
                    size: (0, 0),
                    rate: 0,
                    modes: Vec::new(),
                };
                self.objects.insert(args.u32()?, list);
            }
            (Obj::Screencast, 5) => {
                let (stream, name, shown) = (args.u32()?, args.string()?, args.string()?);
                let size = (args.u32()?, args.u32()?);
                self.stream(stream, &name, &shown, size)?;
            }
            (Obj::Stream(output), 0) => {
                // Whoever asks more of it is hung up on.
                self.objects.remove(&request.object);
                let mut state = self.state.lock().unwrap();
                state.outputs.retain(|o| o.number != output);
            }
            (Obj::Configuration(changes), opcode @ (0 | 2 | 11)) => {
                let Obj::Device(output) = self.objects.get(&args.u32()?)?.clone() else {
                    panic!("a device is turned, on, off or round");
                };
                let value = args.u32()?;
                self.add(
                    request.object,
                    changes,
                    match opcode {
                        0 => Change::On(output, value != 0),
                        2 => Change::Turn(output, value),
                        _ => Change::Priority(output, value),
                    },
                );
            }
            (Obj::Configuration(changes), 1) => {
                let (Obj::Device(output), Obj::ModeOf(_, mode)) = (
                    self.objects.get(&args.u32()?)?.clone(),
                    self.objects.get(&args.u32()?)?.clone(),
                ) else {
                    panic!("a mode is set of a device and its mode");
                };
                self.add(request.object, changes, Change::Mode(output, mode));
            }
            (Obj::Configuration(changes), 28) => {
                let (Obj::Device(output), Obj::ModeList { modes, .. }) = (
                    self.objects.get(&args.u32()?)?.clone(),
                    self.objects.get(&args.u32()?)?.clone(),
                ) else {
                    panic!("a list is set of a device");
                };
                self.add(request.object, changes, Change::CustomModes(output, modes));
            }
            (Obj::Configuration(_), 5) if self.state.lock().unwrap().away => {
                self.say(request.object, 1, Args::default())?;
            }
            (Obj::Configuration(changes), 5) => {
                assert!(!changes.is_empty(), "there is something to apply");
                for change in &changes {
                    self.apply(change);
                }
                self.state.lock().unwrap().order();
                self.tell()?;
                self.say(request.object, 0, Args::default())?;
            }
            (
                Obj::ModeList {
                    size,
                    rate,
                    mut modes,
                },
                opcode,
            ) => {
                let (mut size, mut rate) = (size, rate);
                let timed = self.state.lock().unwrap().plasma == Plasma::V6_8;
                match opcode {
                    // KWin 6.8 rounds these, as CVT does.
                    1 if timed => modes.push(((size.0 & !7, size.1), rate - 123, true)),
                    1 => modes.push((size, rate, true)),
                    2 => size = (args.u32()?, args.u32()?),
                    3 => rate = args.u32()?,
                    5 => {
                        assert!(timed, "no timings before 6.8");
                        let timings: Vec<u64> =
                            std::iter::from_fn(|| args.u32().map(u64::from)).collect();
                        let rate =
                            (timings[0] * 1_000_000 / timings[4] + timings[9] / 2) / timings[9];
                        let size = (timings[1] as u32, timings[6] as u32);
                        modes.push((size, rate as u32, true));
                    }
                    _ => {}
                }
                let list = Obj::ModeList { size, rate, modes };
                self.objects.insert(request.object, list);
            }
            _ => {}
        }
        Some(())
    }

    fn globals(&mut self) -> Option<()> {
        let (plasma, permitted) = {
            let state = self.state.lock().unwrap();
            (state.plasma, state.permitted)
        };
        let mut globals = vec![
            (1, "wl_compositor", 6),
            (2, "kde_output_management_v2", plasma.management()),
            (3, "kde_output_order_v1", 1),
        ];
        if permitted || plasma == Plasma::V6_8 {
            globals.push((4, "zkde_screencast_unstable_v1", 5));
        }
        if plasma.lists() {
            globals.push((5, "kde_output_device_registry_v2", 23));
        }
        for (name, interface, version) in globals {
            let args = Args::default().u32(name).string(interface).u32(version);
            self.say(self.registry, 0, args)?;
        }
        self.tell()
    }

    fn bind(&mut self, name: u32, object: u32) -> Option<()> {
        match name {
            2 => self.objects.insert(object, Obj::Management).map(drop),
            3 => self.order.replace(object).map(drop),
            4 => self.objects.insert(object, Obj::Screencast).map(drop),
            5 => self.list.replace(object).map(drop),
            _ => {
                let number = name - FIRST_DEVICE;
                self.objects.insert(object, Obj::Device(number));
                let known = self.announced.get_mut(&number)?;
                known.1.insert(object);
                // All of it is to be said to the new object.
                known.0 = None;
                None
            }
        };
        self.tell()
    }

    fn stream(&mut self, stream: u32, name: &str, shown: &str, size: (u32, u32)) -> Option<()> {
        let name = format!("Virtual-{name}");
        let (number, fails) = {
            let mut state = self.state.lock().unwrap();
            // KWin makes the output first, whatever becomes of the stream.
            state.add(&name, shown, vec![(size, 60_000, false)], Some(self.number));
            (state.numbers, state.fails.take())
        };
        self.objects.insert(stream, Obj::Stream(number));
        self.tell()?;
        match fails {
            Some(why) => self.say(stream, 2, Args::default().string(&why)),
            None => self.say(stream, 1, Args::default().u32(77)),
        }
    }

    fn add(&mut self, configuration: u32, mut changes: Vec<Change>, change: Change) {
        changes.push(change);
        self.objects
            .insert(configuration, Obj::Configuration(changes));
    }

    fn apply(&mut self, change: &Change) {
        let mut state = self.state.lock().unwrap();
        let (Change::On(number, _)
        | Change::Turn(number, _)
        | Change::Priority(number, _)
        | Change::Mode(number, _)
        | Change::CustomModes(number, _)) = change;
        let output = state.outputs.iter_mut().find(|o| o.number == *number);
        let output = output.unwrap();
        match change {
            Change::On(_, on) => output.on = *on,
            Change::Turn(_, transform) => output.transform = *transform,
            Change::Priority(_, priority) => output.priority = *priority,
            Change::Mode(_, mode) => {
                output.current = output.modes.iter().position(|m| m == mode).unwrap();
            }
            Change::CustomModes(_, modes) => {
                let at = output.modes[output.current];
                output.modes.retain(|mode| !mode.2);
                output.modes.extend(modes);
                if !output.modes.contains(&at) {
                    output.modes.insert(0, at);
                }
                output.current = output.modes.iter().position(|m| *m == at).unwrap();
            }
        }
        state.keep(*number);
    }

    /// Say what changed since it was last said.
    fn tell(&mut self) -> Option<()> {
        if self.registry == 0 {
            return Some(());
        }
        let (plasma, outputs) = {
            let state = self.state.lock().unwrap();
            (state.plasma, state.outputs.clone())
        };
        let gone: Vec<u32> = self
            .announced
            .keys()
            .copied()
            .filter(|number| !outputs.iter().any(|o| o.number == *number))
            .collect();
        for number in gone {
            let (_, devices) = self.announced.remove(&number)?;
            if plasma.lists() {
                for device in devices {
                    self.say(device, 36, Args::default())?;
                }
            } else {
                let name = Args::default().u32(FIRST_DEVICE + number);
                self.say(self.registry, 1, name)?;
            }
        }
        for output in &outputs {
            if !self.announced.contains_key(&output.number) {
                let mut devices = HashSet::new();
                if plasma.lists() {
                    let Some(list) = self.list else { continue };
                    let device = self.new_object(Obj::Device(output.number));
                    self.say(list, 1, Args::default().u32(device))?;
                    devices.insert(device);
                } else {
                    let args = Args::default()
                        .u32(FIRST_DEVICE + output.number)
                        .string("kde_output_device_v2")
                        .u32(20);
                    self.say(self.registry, 0, args)?;
                }
                self.announced.insert(output.number, (None, devices));
            }
            let (said, devices) = self.announced[&output.number].clone();
            if said.as_ref() == Some(output) || devices.is_empty() {
                continue;
            }
            for device in devices {
                self.describe(device, output, said.as_ref())?;
            }
            self.announced.get_mut(&output.number)?.0 = Some(output.clone());
        }
        let names: Vec<String> = outputs.into_iter().map(|output| output.name).collect();
        if let Some(order) = self.order
            && names != self.told
        {
            for name in &names {
                self.say(order, 0, Args::default().string(name))?;
            }
            self.say(order, 1, Args::default())?;
            self.told = names;
        }
        Some(())
    }

    fn describe(
        &mut self,
        device: u32,
        output: &FakeOutput,
        said: Option<&FakeOutput>,
    ) -> Option<()> {
        let geometry = Args::default()
            .i32(output.position.0)
            .i32(output.position.1)
            .i32(600)
            .i32(340)
            .i32(0)
            .string("Maker")
            .string(&output.shown)
            .u32(output.transform);
        self.say(device, 0, geometry)?;
        self.say(device, 14, Args::default().string(&output.name))?;
        self.say(device, 4, Args::default().fixed(output.scale))?;
        self.say(device, 6, Args::default().i32(i32::from(output.on)))?;
        let takes = output.owner.is_some() && self.state.lock().unwrap().plasma.takes_modes();
        self.say(
            device,
            10,
            Args::default().u32(if takes { 0x2000 } else { 0 }),
        )?;
        let had: &[FakeMode] = said.map_or(&[], |said| &said.modes);
        for mode in output.modes.iter().filter(|mode| !had.contains(mode)) {
            let object = self.new_object(Obj::ModeOf(device, *mode));
            self.say(device, 2, Args::default().u32(object))?;
            self.say(object, 0, Args::default().u32(mode.0.0).u32(mode.0.1))?;
            self.say(object, 1, Args::default().u32(mode.1))?;
        }
        let gone: Vec<u32> = self
            .objects
            .iter()
            .filter(|(_, object)| {
                matches!(object, Obj::ModeOf(of, mode)
                    if *of == device && !output.modes.contains(mode))
            })
            .map(|(id, _)| *id)
            .collect();
        for object in gone {
            self.objects.remove(&object);
            self.say(object, 3, Args::default())?;
        }
        let current = Obj::ModeOf(device, output.modes[output.current]);
        let current = self.objects.iter().find(|(_, object)| **object == current);
        let current = *current?.0;
        self.say(device, 1, Args::default().u32(current))?;
        self.say(device, 3, Args::default())
    }
}

/// A mode, written short.
pub const fn mode(width: u32, height: u32, hz: u32) -> Mode {
    Mode { width, height, hz }
}

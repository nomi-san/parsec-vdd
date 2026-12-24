//! A made-up Hyprland for the tests, at the other end of its two sockets. It
//! does what the real one was seen to do, in the ways its versions have.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use vdd_session::wayland::{Args, Event, Reader, Wire};

use crate::commands::Commands;
use crate::hyprland::Hyprland;

/// The versions that differ in how they are talked to: the first is Ubuntu
/// 26.04's, with an aquamarine of before 0.11.
pub const V0_53: &str = "0.53.3";
pub const V0_57: &str = "0.57.2";

/// An output's size, and its rate in mHz.
type FakeMode = ((u32, u32), u32);

/// What a rule of the person's configuration, or a program, says of an output.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rule {
    pub mode: Option<FakeMode>,
    pub scale: Option<f64>,
    pub transform: Option<u32>,
    pub off: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FakeOutput {
    /// Another one each time it's added.
    pub number: u32,
    pub name: String,
    pub headless: bool,
    pub on: bool,
    pub mode: FakeMode,
    pub transform: u32,
    pub scale: f64,
    pub position: (i32, i32),
    /// The scale that was asked for, however near to that one.
    asked: Option<f64>,
    /// As it is without any rule.
    own: FakeMode,
}

impl FakeOutput {
    /// How large it is on the desktop.
    fn size(&self) -> (i32, i32) {
        let logical = |pixels: u32| (f64::from(pixels) / self.scale).round() as i32;
        let (width, height) = (logical(self.mode.0.0), logical(self.mode.0.1));
        if self.transform.is_multiple_of(2) {
            (width, height)
        } else {
            (height, width)
        }
    }
}

#[derive(Debug)]
pub struct State {
    pub version: &'static str,
    pub outputs: Vec<FakeOutput>,
    pub pointer: (i32, i32),
    /// Where that may go: each output's corner, and its size.
    reach: Vec<((i32, i32), (i32, i32))>,
    /// The rules of the person's configuration, by output.
    pub rules: HashMap<String, Rule>,
    /// Something moves on the screens, so they are drawn all the time.
    pub lively: bool,
    /// Another session has the screen, so nothing is drawn at all.
    pub away: bool,
    /// How often a copy of an output was made, and not only asked for.
    pub copied: u32,
    /// What programs set, by connection, and there by output.
    set: BTreeMap<u32, HashMap<String, Rule>>,
    /// Every connection is closed that is not newer than this.
    hung_up: u32,
    connections: u32,
    numbers: u32,
}

/// The made-up Hyprland; clones are the same one.
#[derive(Debug, Clone)]
pub struct Fake {
    state: Arc<Mutex<State>>,
    /// Where it takes commands.
    commands: Arc<Folder>,
}

/// A folder of its own, which goes with the last clone.
#[derive(Debug)]
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Fake {
    /// One with a monitor, `DP-1` at 2560 x 1440, 120 Hz.
    pub fn new(version: &'static str) -> Self {
        static MADE: Mutex<u32> = Mutex::new(0);
        let made = {
            let mut made = MADE.lock().unwrap();
            *made += 1;
            *made
        };
        let folder = format!("pd-hyprland-{}-{made}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let state = State {
            version,
            outputs: Vec::new(),
            pointer: (100, 80),
            reach: Vec::new(),
            rules: HashMap::new(),
            // Its virtual displays never stop drawing.
            lively: version == V0_53,
            away: false,
            copied: 0,
            set: BTreeMap::new(),
            hung_up: 0,
            connections: 0,
            numbers: 0,
        };
        let fake = Self {
            state: Arc::new(Mutex::new(state)),
            commands: Arc::new(Folder(folder)),
        };
        fake.plug("DP-1");
        fake.take_commands(&fake.commands.0.join(".socket.sock"));
        fake
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Plug a monitor in, or take it out.
    pub fn plug(&self, name: &str) {
        self.state().add(name, ((2560, 1440), 119_998), false);
    }

    pub fn unplug(&self, name: &str) {
        self.state().remove(name);
    }

    pub fn output(&self, name: &str) -> Option<FakeOutput> {
        let state = self.state();
        state.outputs.iter().find(|o| o.name == name).cloned()
    }

    /// Read the person's configuration again.
    pub fn reload(&self) {
        self.state().reload();
    }

    /// End every connection, as when Hyprland crashes. Its outputs go only
    /// with it.
    pub fn hang_up(&self) {
        let mut state = self.state();
        state.hung_up = state.connections;
    }

    pub fn connect(&self) -> Hyprland {
        let (near, far) = UnixStream::pair().unwrap();
        self.serve(far);
        let commands = Commands(self.commands.0.join(".socket.sock"));
        Hyprland::over(commands, near).unwrap()
    }

    /// Connect as one who waits no longer than `patience` for an answer.
    pub fn connect_hasty(&self, patience: Duration) -> Hyprland {
        let mut hyprland = self.connect();
        hyprland.patience = patience;
        hyprland
    }

    /// Be the compositor of the session whose folder is `runtime`, for as long
    /// as the test runs.
    pub fn listen(&self, runtime: &Path) {
        let folder = runtime.join("hypr").join("fake");
        // One that was there before left its sockets.
        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::remove_file(runtime.join("wayland-1"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("hyprland.lock"), "1\nwayland-1\n").unwrap();
        self.take_commands(&folder.join(".socket.sock"));
        let listener = UnixListener::bind(runtime.join("wayland-1")).unwrap();
        let fake = self.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                fake.serve(stream.unwrap());
            }
        });
    }

    fn take_commands(&self, path: &Path) {
        let listener = UnixListener::bind(path).unwrap();
        let state = Arc::clone(&self.state);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut words = [0; 1024];
                let read = stream.read(&mut words).unwrap_or_default();
                let words = String::from_utf8_lossy(&words[..read]).into_owned();
                let answer = state.lock().unwrap().command(&words);
                let _ = stream.write_all(answer.as_bytes());
            }
        });
    }

    fn serve(&self, far: UnixStream) {
        let state = Arc::clone(&self.state);
        let number = {
            let mut state = state.lock().unwrap();
            state.connections += 1;
            state.connections
        };
        thread::spawn(move || {
            let mut server = Server {
                wire: Wire::new(far, "Hyprland's client").unwrap(),
                state,
                number,
                objects: HashMap::new(),
                next: 0xFF00_0000,
                registry: 0,
                manager: None,
                told: BTreeMap::new(),
                waiting: Vec::new(),
                stirred: false,
            };
            // Until the other end is gone, or we hang up.
            while server.turn().is_some() {}
            // What it had set holds until the next reload.
            server.state.lock().unwrap().set.remove(&number);
        });
    }
}

impl State {
    fn add(&mut self, name: &str, own: FakeMode, headless: bool) {
        self.numbers += 1;
        self.outputs.push(FakeOutput {
            number: self.numbers,
            name: name.into(),
            headless,
            on: true,
            mode: own,
            transform: 0,
            scale: 1.0,
            position: (0, 0),
            asked: None,
            own,
        });
        self.look_up(self.outputs.len() - 1);
        self.arrange();
        self.find_reach();
    }

    fn remove(&mut self, name: &str) {
        self.outputs.retain(|output| output.name != name);
        if self.version == V0_53 {
            // Before the others move.
            self.find_reach();
            self.arrange();
        } else {
            self.arrange();
            self.find_reach();
        }
        if let Some(other) = self.outputs.first() {
            // Of the pixels it has, and not of the desktop's: a slip of
            // Hyprland's own.
            let (width, height) = other.mode.0;
            self.point((
                other.position.0 + width as i32 / 2,
                other.position.1 + height as i32 / 2,
            ));
        }
    }

    fn find_reach(&mut self) {
        let on = self.outputs.iter().filter(|output| output.on);
        self.reach = on.map(|on| (on.position, on.size())).collect();
    }

    /// Move the pointer, as near as it gets.
    fn point(&mut self, (x, y): (i32, i32)) {
        let near = self.reach.iter().map(|((left, top), (width, height))| {
            let near = (
                x.clamp(*left, left + width - 1),
                y.clamp(*top, top + height - 1),
            );
            ((near.0 - x).abs() + (near.1 - y).abs(), near)
        });
        if let Some((_, near)) = near.min() {
            self.pointer = near;
        }
    }

    /// Set an output as the rules say, and over them the first program that
    /// set it.
    fn look_up(&mut self, index: usize) {
        let output = &mut self.outputs[index];
        let mut rule = self.rules.get(&output.name).cloned().unwrap_or_default();
        let mut set = self.set.values();
        if let Some(set) = set.find_map(|by| by.get(&output.name)) {
            rule.off = set.off;
            rule.mode = set.mode.or(rule.mode);
            rule.scale = set.scale.or(rule.scale);
            rule.transform = set.transform.or(rule.transform);
        }
        output.on = !rule.off;
        output.mode = rule.mode.unwrap_or(output.own);
        output.transform = rule.transform.unwrap_or(0);
        // An output that is of no size in millimetres is taken for a dense one.
        let auto = if output.headless { 2.0 } else { 1.0 };
        output.scale = divides(output.mode.0, rule.scale.unwrap_or(auto));
        output.asked = rule.scale;
    }

    fn reload(&mut self) {
        for index in 0..self.outputs.len() {
            self.look_up(index);
        }
        self.arrange();
        self.find_reach();
    }

    /// Each right of the one before.
    fn arrange(&mut self) {
        let mut right = 0;
        for output in self.outputs.iter_mut().filter(|output| output.on) {
            output.position = (right, 0);
            right += output.size().0;
        }
    }

    fn command(&mut self, words: &str) -> String {
        let taken = |name: &str| self.outputs.iter().any(|output| output.name == name);
        let lua = self.version == V0_57;
        let at = |text: &str| text.trim_end_matches(',').parse().ok();
        match words.split(' ').collect::<Vec<_>>()[..] {
            ["/version"] => {
                let version = self.version;
                return format!("Hyprland {version} built from branch v{version} at commit 1.\n");
            }
            ["/cursorpos"] => return format!("{}, {}", self.pointer.0, self.pointer.1),
            ["/output", "create", "headless", name] if taken(name) => {
                return "Name already taken".into();
            }
            ["/output", "create", "headless", name] => {
                // That aquamarine takes the 60 for mHz.
                let rate = if lua { 60_000 } else { 60 };
                self.add(name, ((1920, 1080), rate), true);
            }
            ["/output", "remove", name] if !taken(name) => return "output not found".into(),
            ["/output", "remove", name] => self.remove(name),
            ["/dispatch", "movecursor", x, y] if !lua => match (at(x), at(y)) {
                (Some(x), Some(y)) => self.point((x, y)),
                _ => return "Invalid arguments".into(),
            },
            [
                "/dispatch",
                "hl.dsp.cursor.move({",
                "x",
                "=",
                x,
                "y",
                "=",
                y,
                "})",
            ] if lua => match (at(x), at(y)) {
                (Some(x), Some(y)) => self.point((x, y)),
                _ => return "error: that is no Lua".into(),
            },
            _ => return "Invalid dispatcher".into(),
        }
        "ok".into()
    }
}

/// The scale nearest to one that leaves no pixel split, as Hyprland looks for
/// it.
fn divides(size: (u32, u32), scale: f64) -> f64 {
    let near = (scale * 120.0).round() as i64;
    let whole = |steps: i64| {
        let fits = |pixels: u32| steps > 0 && i64::from(pixels) * 120 % steps == 0;
        fits(size.0) && fits(size.1)
    };
    let steps = (0..90).flat_map(|off| [near + off, near - off]);
    steps
        .into_iter()
        .find(|steps| whole(*steps))
        .map_or(1.0, |steps| steps as f64 / 120.0)
}

#[derive(Debug, Clone, PartialEq)]
enum Obj {
    /// Of the output with this number.
    Output(u32),
    Place(u32),
    Head(u32),
    Places,
    Manager,
    Copies,
    /// The settings of a configuration, and the output they are of.
    Configuration(Option<(u32, Rule)>),
    /// Settings, of the configuration with this object.
    Settings(u32),
    Copy,
    Memory,
    Pool,
    Buffer,
}

/// One connection's other end.
struct Server {
    wire: Wire,
    state: Arc<Mutex<State>>,
    number: u32,
    objects: HashMap<u32, Obj>,
    next: u32,
    registry: u32,
    manager: Option<u32>,
    /// The outputs said so far, by number, each as it was last said.
    told: BTreeMap<u32, FakeOutput>,
    /// The configurations that were applied and not taken in yet.
    waiting: Vec<u32>,
    /// A copy was asked for since the screens were last drawn.
    stirred: bool,
}

/// The first global of an output.
const FIRST_OUTPUT: u32 = 100;

impl Server {
    /// Answer one request, or say what changed; none once it's over.
    fn turn(&mut self) -> Option<()> {
        if self.state.lock().unwrap().hung_up >= self.number {
            return None;
        }
        while let Some(request) = self.wire.event().ok()? {
            self.request(request)?;
        }
        self.draw()?;
        self.tell()?;
        let soon = Instant::now() + Duration::from_millis(2);
        self.wire.read(soon).ok().map(drop)
    }

    fn say(&mut self, object: u32, opcode: u16, args: Args) -> Option<()> {
        self.wire.send(object, opcode, &args).ok()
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
        // Whoever asks something of an object that isn't there is hung up on.
        let object = self.objects.get(&request.object)?.clone();
        match (object, request.opcode) {
            (Obj::Output(_) | Obj::Place(_) | Obj::Head(_) | Obj::Buffer, 0) => {
                self.objects.remove(&request.object);
            }
            (Obj::Memory, 0) => drop(self.objects.insert(args.u32()?, Obj::Pool)),
            (Obj::Pool, 0) => drop(self.objects.insert(args.u32()?, Obj::Buffer)),
            (Obj::Pool, 1) => drop(self.objects.remove(&request.object)),
            (Obj::Places, 1) => {
                let (place, output) = (args.u32()?, args.u32()?);
                let Obj::Output(number) = self.objects.get(&output)?.clone() else {
                    panic!("a place is an output's");
                };
                self.objects.insert(place, Obj::Place(number));
                if let Some(output) = self.told.get(&number).cloned() {
                    self.place(place, &output)?;
                }
            }
            (Obj::Manager, 0) => {
                self.objects.insert(args.u32()?, Obj::Configuration(None));
            }
            (Obj::Configuration(_), 0) => {
                let (settings, head) = (args.u32()?, args.u32()?);
                let Obj::Head(number) = self.objects.get(&head)?.clone() else {
                    panic!("a head is set");
                };
                let of = Obj::Configuration(Some((number, Rule::default())));
                self.objects.insert(request.object, of);
                self.objects.insert(settings, Obj::Settings(request.object));
            }
            (Obj::Settings(configuration), opcode) => {
                let of = self.objects.get_mut(&configuration)?;
                let Obj::Configuration(Some((_, rule))) = of else {
                    panic!("settings are a configuration's");
                };
                match opcode {
                    1 => rule.mode = Some(((args.u32()?, args.u32()?), args.u32()?)),
                    3 => rule.transform = Some(args.u32()?),
                    4 => rule.scale = Some(args.fixed()?),
                    _ => panic!("nothing else is to be set"),
                }
            }
            (Obj::Configuration(_), 2) => self.waiting.push(request.object),
            (Obj::Configuration(_), 4) => {
                self.objects.remove(&request.object);
            }
            (Obj::Copies, opcode @ (0 | 1)) => {
                let (copy, _pointer, output) = (args.u32()?, args.u32()?, args.u32()?);
                let Obj::Output(number) = self.objects.get(&output)?.clone() else {
                    panic!("a copy is an output's");
                };
                let (mut width, mut height) = self.told.get(&number)?.mode.0;
                let upright = self.state.lock().unwrap().version == V0_57;
                if upright && !self.told[&number].transform.is_multiple_of(2) {
                    (width, height) = (height, width);
                }
                // The rest is a region, which is always one pixel here.
                if opcode == 1 {
                    (width, height) = (1, 1);
                }
                self.objects.insert(copy, Obj::Copy);
                let layout = Args::default().u32(1).u32(width).u32(height);
                self.say(copy, 0, layout.u32(width * 4))?;
            }
            (Obj::Copy, 0) => {
                assert_eq!(self.objects.get(&args.u32()?), Some(&Obj::Buffer));
                self.stirred = true;
                self.waiting.push(request.object);
            }
            (Obj::Copy, 1) => {
                self.objects.remove(&request.object);
            }
            _ => {}
        }
        Some(())
    }

    /// Take in what was set, and make what copies are still wanted.
    fn draw(&mut self) -> Option<()> {
        let waiting = {
            let mut state = self.state.lock().unwrap();
            let draws = (state.lively || self.stirred) && !state.away;
            if !draws || self.waiting.is_empty() {
                return Some(());
            }
            let waiting = std::mem::take(&mut self.waiting);
            for object in &waiting {
                match self.objects.get(object) {
                    Some(Obj::Configuration(Some((number, rule)))) => {
                        let outputs = state.outputs.iter();
                        let mut named = outputs.filter(|output| output.number == *number);
                        let Some(name) = named.next().map(|output| output.name.clone()) else {
                            continue;
                        };
                        let by = state.set.entry(self.number).or_default();
                        let set = by.entry(name).or_default();
                        set.off = false;
                        set.mode = rule.mode.or(set.mode);
                        set.scale = rule.scale.or(set.scale);
                        set.transform = rule.transform.or(set.transform);
                    }
                    Some(Obj::Copy) => state.copied += 1,
                    _ => {}
                }
            }
            state.reload();
            waiting
        };
        self.stirred = false;
        self.tell()?;
        for object in waiting {
            match self.objects.get(&object) {
                Some(Obj::Configuration(_)) => self.say(object, 0, Args::default())?,
                // With the time it was made.
                Some(Obj::Copy) => self.say(object, 2, Args::default().u32(0).u32(0).u32(0))?,
                _ => {}
            }
        }
        Some(())
    }

    /// The outputs come before what tells their places.
    fn globals(&mut self) -> Option<()> {
        self.tell()?;
        for (name, interface, version) in [
            (1, "wl_shm", 1),
            (2, "zxdg_output_manager_v1", 3),
            (3, "zwlr_output_manager_v1", 4),
            (4, "zwlr_screencopy_manager_v1", 3),
        ] {
            let args = Args::default().u32(name).string(interface).u32(version);
            self.say(self.registry, 0, args)?;
        }
        Some(())
    }

    fn bind(&mut self, name: u32, object: u32) -> Option<()> {
        match name {
            1 => drop(self.objects.insert(object, Obj::Memory)),
            2 => drop(self.objects.insert(object, Obj::Places)),
            3 => {
                self.objects.insert(object, Obj::Manager);
                self.manager = Some(object);
                let told: Vec<_> = self.told.values().cloned().collect();
                for output in &told {
                    self.head(object, output)?;
                }
                self.say(object, 1, Args::default().u32(1))?;
            }
            4 => drop(self.objects.insert(object, Obj::Copies)),
            _ => {
                let number = name - FIRST_OUTPUT;
                self.objects.insert(object, Obj::Output(number));
                // One that went meanwhile says nothing.
                if let Some(output) = self.told.get(&number).cloned() {
                    self.describe(object, &output)?;
                }
            }
        }
        Some(())
    }

    /// Say what changed since it was last said.
    fn tell(&mut self) -> Option<()> {
        if self.registry == 0 {
            return Some(());
        }
        let outputs = self.state.lock().unwrap().outputs.clone();
        let gone: Vec<FakeOutput> = self
            .told
            .values()
            .filter(|told| !outputs.iter().any(|output| output.number == told.number))
            .cloned()
            .collect();
        for output in gone {
            self.told.remove(&output.number);
            if output.on {
                let global = Args::default().u32(FIRST_OUTPUT + output.number);
                self.say(self.registry, 1, global)?;
            }
            for head in self.of(&Obj::Head(output.number)) {
                self.say(head, 9, Args::default())?;
            }
        }
        for output in outputs {
            let told = self.told.insert(output.number, output.clone());
            if told.as_ref() == Some(&output) {
                continue;
            }
            let global = Args::default().u32(FIRST_OUTPUT + output.number);
            let was_on = told.as_ref().is_some_and(|told| told.on);
            if output.on && !was_on {
                let global = global.string("wl_output").u32(4);
                self.say(self.registry, 0, global)?;
            } else if !output.on && was_on {
                self.say(self.registry, 1, global)?;
            }
            let heads = self.of(&Obj::Head(output.number));
            if let (Some(manager), true) = (self.manager, heads.is_empty()) {
                self.head(manager, &output)?;
            }
            // Of an output that only moved, nothing but its place is told; nor
            // from 0.57 on of one that was only turned.
            let shortly = self.state.lock().unwrap().version == V0_57;
            let moved = told.is_some_and(|told| {
                let position = output.position;
                let transform = if shortly {
                    output.transform
                } else {
                    told.transform
                };
                let moved = FakeOutput {
                    position,
                    transform,
                    ..told
                };
                moved == output
            });
            if !moved {
                for object in self.of(&Obj::Output(output.number)) {
                    self.describe(object, &output)?;
                }
                for head in heads {
                    let scale = Args::default().fixed(output.scale);
                    self.say(head, 8, scale)?;
                }
            }
            for place in self.of(&Obj::Place(output.number)) {
                self.place(place, &output)?;
            }
        }
        Some(())
    }

    fn of(&self, object: &Obj) -> Vec<u32> {
        let objects = self.objects.iter();
        let same = objects.filter(|(_, one)| *one == object);
        same.map(|(id, _)| *id).collect()
    }

    fn head(&mut self, manager: u32, output: &FakeOutput) -> Option<()> {
        self.next += 1;
        let head = self.next;
        self.objects.insert(head, Obj::Head(output.number));
        self.say(manager, 0, Args::default().u32(head))?;
        self.say(head, 0, Args::default().string(&output.name))?;
        self.say(head, 4, Args::default().i32(i32::from(output.on)))?;
        self.say(head, 8, Args::default().fixed(output.scale))
    }

    fn describe(&mut self, object: u32, output: &FakeOutput) -> Option<()> {
        self.say(object, 4, Args::default().string(&output.name))?;
        self.say(object, 3, Args::default().i32(output.scale.ceil() as i32))?;
        let ((width, height), rate) = output.mode;
        let mode = Args::default().u32(1).u32(width).u32(height).u32(rate);
        self.say(object, 1, mode)?;
        let geometry = [0; 5].into_iter().fold(Args::default(), Args::i32);
        let geometry = geometry.string("").string("").u32(output.transform);
        self.say(object, 0, geometry)?;
        self.say(object, 2, Args::default())
    }

    fn place(&mut self, place: u32, output: &FakeOutput) -> Option<()> {
        let (position, size) = (output.position, output.size());
        self.say(place, 0, Args::default().i32(position.0).i32(position.1))?;
        self.say(place, 1, Args::default().i32(size.0).i32(size.1))
    }
}

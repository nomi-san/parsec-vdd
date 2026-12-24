//! Hyprland, as a program of its session sees it: its outputs, headless ones
//! of our own among them, and how they are set.
//!
//! Hyprland keeps a headless output until it's told to remove it, whoever
//! added it and whether that still runs. It's set by `wlr-output-management`.
//! What is set so lies over the rules in the person's configuration, through
//! every reload of it, for as long as this connection lives; what isn't set
//! is as those rules say. So a display's place is left to them, and to
//! Hyprland, which puts a new one right of the others.
//!
//! Hyprland takes a setting in as it next draws. An output that keeps to its
//! refresh rate isn't drawn while nothing on it moves, so on a quiet desktop,
//! or one whose screens sleep, that may be never: see [`Hyprland::stir`].
//!
//! That is so from aquamarine 0.11 on, the library Hyprland has its outputs
//! from. Before, a headless one draws at whatever rate it can, and has none at
//! all to say until its first mode is set.
//!
//! Before 0.55 the pointer can't get to where others moved as one went: see
//! [`Hyprland::remove`].

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use vdd_core::{Mode, Orientation};
use vdd_session::wayland::{Args, Event, Reader, Wire};
use vdd_session::{Fault, Picture};

use crate::commands::Commands;
use crate::instance::{self, Instance};
use crate::scale::Scale;
use crate::shot::{Layout, turned};

/// How long Hyprland may take to answer.
const ANSWER: Duration = Duration::from_secs(5);
/// And to make a picture: some people have it ask them first, for each program.
const PICTURED: Duration = Duration::from_secs(25);
/// The oldest one that is known to work as is said above.
const OLDEST: (u32, u32) = (0, 53);
/// The first one whose pictures are the right way up.
const TURNS_PICTURES: (u32, u32) = (0, 57);
/// The first one that lets the pointer to where outputs moved.
const FOLLOWS_MOVES: (u32, u32) = (0, 55);
/// The output Hyprland makes by itself where there is no other: nobody's.
const STAND_IN: &str = "FALLBACK";
/// What one of ours that is there for a moment only is called, before the
/// time: an older Hyprland hangs up on a program that comes to look at an
/// output once there is another of its name.
const PASSING: &str = "ParsecDisplay-0";

/// The connection itself.
const DISPLAY: u32 = 1;

const OUTPUT: &str = "wl_output";
const MEMORY: &str = "wl_shm";
const PLACES: &str = "zxdg_output_manager_v1";
const MANAGER: &str = "zwlr_output_manager_v1";
const COPIES: &str = "zwlr_screencopy_manager_v1";

/// The version of an output that says its name.
const OUTPUT_VERSION: u32 = 4;
const PLACES_VERSION: u32 = 3;
/// The version whose heads can be given back.
const MANAGER_VERSION: u32 = 3;

/// What is used of each interface, by the numbers its description gives it.
mod op {
    // wl_display
    pub const SYNC: u16 = 0;
    pub const GET_REGISTRY: u16 = 1;
    pub const PROTOCOL_ERROR: u16 = 0;
    // wl_registry
    pub const BIND: u16 = 0;
    pub const GLOBAL: u16 = 0;
    pub const GLOBAL_REMOVE: u16 = 1;
    // wl_output
    pub const RELEASE_OUTPUT: u16 = 0;
    pub const GEOMETRY: u16 = 0;
    pub const MODE: u16 = 1;
    pub const DONE: u16 = 2;
    pub const NAME: u16 = 4;
    // zxdg_output_manager_v1, and the place it tells
    pub const GET_PLACE: u16 = 1;
    pub const DESTROY_PLACE: u16 = 0;
    pub const POSITION: u16 = 0;
    pub const SIZE: u16 = 1;
    // zwlr_output_manager_v1
    pub const CREATE_CONFIGURATION: u16 = 0;
    pub const HEAD: u16 = 0;
    pub const SERIAL: u16 = 1;
    // zwlr_output_head_v1
    pub const RELEASE_HEAD: u16 = 0;
    pub const HEAD_NAME: u16 = 0;
    pub const HEAD_SCALE: u16 = 8;
    pub const FINISHED: u16 = 9;
    // zwlr_output_configuration_v1
    pub const ENABLE_HEAD: u16 = 0;
    pub const APPLY: u16 = 2;
    pub const DESTROY_CONFIGURATION: u16 = 4;
    pub const SUCCEEDED: u16 = 0;
    // zwlr_output_configuration_head_v1
    pub const SET_CUSTOM_MODE: u16 = 1;
    pub const SET_TRANSFORM: u16 = 3;
    pub const SET_SCALE: u16 = 4;
    // zwlr_screencopy_manager_v1, and the copy it makes
    pub const COPY_OUTPUT: u16 = 0;
    pub const COPY_REGION: u16 = 1;
    pub const COPY: u16 = 0;
    pub const DESTROY_COPY: u16 = 1;
    pub const LAYOUT: u16 = 0;
    pub const COPIED: u16 = 2;
    pub const COPY_FAILED: u16 = 3;
    // wl_shm, its pool, and the buffer in that
    pub const CREATE_POOL: u16 = 0;
    pub const CREATE_BUFFER: u16 = 0;
    pub const DESTROY_POOL: u16 = 1;
    pub const DESTROY_BUFFER: u16 = 0;
}

/// The flag of an output's mode that is the one it has.
const CURRENT: u32 = 1;
/// The pointer is left out of a copy.
const NO_POINTER: i32 = 0;
/// Memory for a copy of one pixel, which is a few on the screen at a large
/// scale.
const PIXEL: u32 = 4096;

/// A part of the desktop, in its own pixels: at scale 2 it has half as many
/// each way as the screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    /// Where a point is in it, from its corner.
    fn within(self, (x, y): (i32, i32)) -> Option<(i32, i32)> {
        let (x, y) = (x - self.x, y - self.y);
        ((0..self.width).contains(&x) && (0..self.height).contains(&y)).then_some((x, y))
    }
}

/// An output that is on: a monitor, or a virtual display.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// Hyprland's name for it, such as `DP-1`, and the one we gave ours.
    pub name: String,
    pub orientation: Orientation,
    /// The part of the desktop it shows.
    pub area: Area,
    /// Of no rate where it was given none.
    mode: Mode,
    /// Its objects: the output, and what tells its place.
    object: u32,
    place: u32,
}

impl Output {
    pub fn mode(&self) -> Option<Mode> {
        (self.mode.hz > 0).then_some(self.mode)
    }

    /// Whether all of it was said once.
    fn is_whole(&self) -> bool {
        !self.name.is_empty() && self.mode.width > 0 && self.area.width > 0
    }
}

/// An output as it's set, be it on or off.
#[derive(Debug, Default)]
struct Head {
    name: String,
    scale: f64,
}

/// What to set of an output. The rest stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Change {
    pub mode: Option<Mode>,
    /// One that fits the mode ([`Scale::fitting`]).
    pub scale: Option<Scale>,
    pub orientation: Option<Orientation>,
}

/// How far a copy of an output is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copying {
    Asked,
    /// It would be laid out so.
    Offered(Layout),
    Made,
    Failed,
}

/// What an object is, by which its events are read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Registry,
    Callback,
    /// An output, and what tells its place, by the output's global.
    Output(u32),
    Place(u32),
    Manager,
    Head,
    /// A configuration, and whether it was taken in, once that is said.
    Configuration(Option<bool>),
    Copy(Copying),
}

/// A connection to Hyprland.
#[derive(Debug)]
pub struct Hyprland {
    commands: Commands,
    version: String,
    wire: Wire,
    registry: u32,
    /// By their objects; one that isn't here has nothing to say to us.
    objects: HashMap<u32, Kind>,
    /// Each bound interface's object.
    places: Option<u32>,
    manager: Option<u32>,
    memory: Option<u32>,
    copies: Option<u32>,
    /// The memory that [`Self::stir`] offers.
    pixel: Option<u32>,
    /// How each output's scale was last said, by its name.
    said: HashMap<String, i32>,
    /// What the manager last called the state of its outputs.
    serial: u32,
    /// By the globals they came as.
    outputs: BTreeMap<u32, Output>,
    /// By their objects.
    heads: BTreeMap<u32, Head>,
    changed: bool,
    /// How long to wait for an answer.
    pub(crate) patience: Duration,
}

impl Hyprland {
    /// The one this program was started in.
    pub fn named() -> Option<Self> {
        Self::at(&instance::named()?)
    }

    /// Any that runs for this user, as a shell over SSH doesn't know which it
    /// belongs to.
    pub fn found() -> Option<Self> {
        instance::all().iter().find_map(Self::at)
    }

    /// None where it's gone, or older than is understood here.
    fn at(instance: &Instance) -> Option<Self> {
        let commands = Commands(instance.commands.clone());
        // One that crashed leaves its sockets behind.
        let stream = UnixStream::connect(&instance.wayland).ok()?;
        let hyprland = Self::over(commands, stream).ok()?;
        let understood = !is_before(&hyprland.version, OLDEST);
        (hyprland.manager.is_some() && understood).then_some(hyprland)
    }

    pub(crate) fn over(commands: Commands, stream: UnixStream) -> Result<Self, Fault> {
        let mut hyprland = Self {
            version: commands.version()?,
            commands,
            wire: Wire::new(stream, "Hyprland")?,
            registry: 0,
            objects: HashMap::new(),
            places: None,
            manager: None,
            memory: None,
            copies: None,
            pixel: None,
            said: HashMap::new(),
            serial: 0,
            outputs: BTreeMap::new(),
            heads: BTreeMap::new(),
            changed: false,
            patience: ANSWER,
        };
        hyprland.registry = hyprland.object(Kind::Registry);
        let registry = Args::default().u32(hyprland.registry);
        hyprland.wire.send(DISPLAY, op::GET_REGISTRY, &registry)?;
        hyprland.settle()?;
        // The outputs that came before what tells their places.
        let globals: Vec<u32> = hyprland.outputs.keys().copied().collect();
        for global in globals {
            hyprland.ask_place(global);
        }
        hyprland.settle()?;
        Ok(hyprland)
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// Every output that is on, monitors and virtual displays.
    pub fn outputs(&self) -> impl Iterator<Item = &Output> {
        let known = self.outputs.values().filter(|output| output.is_whole());
        known.filter(|output| output.name != STAND_IN)
    }

    pub fn output(&self, name: &str) -> Option<&Output> {
        self.outputs().find(|output| output.name == name)
    }

    /// The names of every output, be it off.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.heads.values().map(|head| head.name.as_str())
    }

    /// Whether there is an output of this name, be it off.
    pub fn has(&self, name: &str) -> bool {
        self.names().any(|one| one == name)
    }

    /// The scale an output is at, or would be.
    pub fn scale(&self, name: &str) -> Option<Scale> {
        let mut heads = self.heads.values();
        let head = heads.find(|head| head.name == name)?;
        Scale::new(head.scale)
    }

    /// Add a headless output, right of the others, or where a rule of the
    /// person's puts it. Its name has no spaces.
    pub fn add(&mut self, name: &str) -> Result<(), Fault> {
        if self.has(name) {
            return Err(Fault::Refused(format!("There is a {name} already.")));
        }
        self.commands.add(name)?;
        let there = self.until(|hyprland| hyprland.has(name));
        if there.is_err() {
            let _ = self.commands.remove(name);
        }
        there?;
        self.refresh()
    }

    /// Remove outputs that were added. Hyprland throws the pointer into the
    /// middle of some monitor each time, so it's put back to where it was on
    /// its own, unless that one went.
    ///
    /// Those right of one that went move to its place, and before 0.55
    /// Hyprland has looked by then where the pointer may go: the person's own
    /// mouse would be stuck beside their monitor. It looks again as another
    /// output comes.
    pub fn remove(&mut self, names: &[String]) -> Result<(), Fault> {
        let pointer = self.commands.pointer();
        let pointed = pointer.and_then(|pointer| {
            self.outputs()
                .find_map(|output| Some((output.name.clone(), output.area.within(pointer)?)))
        });
        let before: Vec<_> = self.outputs().map(|one| (one.object, one.area)).collect();
        self.take_away(names)?;
        let moved = self
            .outputs()
            .any(|one| !before.contains(&(one.object, one.area)));
        if moved && is_before(&self.version, FOLLOWS_MOVES) {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let passing = format!("{PASSING}-{}", now.unwrap_or_default().as_millis());
            self.add(&passing)?;
            self.take_away(&[passing])?;
        }
        if let Some((name, (x, y))) = pointed
            && let Some(Output { area, .. }) = self.output(&name)
        {
            // Not worth calling it a failure.
            let _ = self.commands.point((area.x + x, area.y + y));
        }
        Ok(())
    }

    fn take_away(&mut self, names: &[String]) -> Result<(), Fault> {
        let mut removed = Ok(());
        for name in names.iter().filter(|name| self.has(name)) {
            removed = removed.and(self.commands.remove(name));
        }
        removed?;
        self.until(|hyprland| !names.iter().any(|name| hyprland.has(name)))?;
        // And where the others are now.
        self.settle()
    }

    /// Set an output, which turns it on where it was off.
    ///
    /// Where nothing changes but the turn, 0.57 tells no program, whose
    /// windows and pictures are of the wrong size then. So with a turn the
    /// scale is always said too, each time in another way.
    pub fn set(&mut self, name: &str, change: Change) -> Result<(), Fault> {
        self.configure(name, change)?;
        if !self.is_set(name, change) && change.orientation.is_some() {
            // Somebody before us may have said it in that very way.
            self.configure(name, change)?;
        }
        if self.is_set(name, change) {
            Ok(())
        } else {
            Err(Fault::Refused(format!(
                "Hyprland keeps {name} as another program set it."
            )))
        }
    }

    /// Whether an output is as it was to be set. Hyprland heeds the first
    /// program alone that set one, and tells the others that it did what they
    /// asked.
    fn is_set(&self, name: &str, change: Change) -> bool {
        self.output(name).is_some_and(|output| {
            change.mode.is_none_or(|mode| output.mode == mode)
                && change.orientation.is_none_or(|to| output.orientation == to)
                && change.scale.is_none_or(|to| self.scale(name) == Some(to))
        })
    }

    fn configure(&mut self, name: &str, change: Change) -> Result<(), Fault> {
        let mut heads = self.heads.iter();
        let head = heads.find(|(_, head)| head.name == name).map(|(id, _)| *id);
        let head = head.ok_or_else(|| Fault::Refused(format!("Hyprland has no {name}.")))?;
        let Some(manager) = self.manager else {
            return Err(Fault::Refused("Hyprland sets no outputs.".into()));
        };
        let configuration = self.object(Kind::Configuration(None));
        let new = Args::default().u32(configuration).u32(self.serial);
        self.wire.send(manager, op::CREATE_CONFIGURATION, &new)?;
        // It goes with its configuration.
        let settings = self.wire.allocate();
        let enabled = Args::default().u32(settings).u32(head);
        self.wire.send(configuration, op::ENABLE_HEAD, &enabled)?;
        if let Some(mode) = change.mode {
            let size = [mode.width, mode.height, mode.hz * 1000];
            let mode = size.into_iter().fold(Args::default(), Args::u32);
            self.wire.send(settings, op::SET_CUSTOM_MODE, &mode)?;
        }
        if let Some(orientation) = change.orientation {
            let transform = Args::default().u32(orientation as u32);
            self.wire.send(settings, op::SET_TRANSFORM, &transform)?;
        }
        let now = change.orientation.and_then(|_| self.scale(name));
        if let Some(scale) = change.scale.or(now) {
            let [other, nearest] = scale.sayings();
            let said = self.said.get(name);
            let saying = if said == Some(&other) { nearest } else { other };
            self.said.insert(name.to_string(), saying);
            let scale = Args::default().i32(saying);
            self.wire.send(settings, op::SET_SCALE, &scale)?;
        }
        self.wire.send(configuration, op::APPLY, &Args::default())?;
        let waited = self.stir(name).and_then(|()| {
            self.until(|hyprland| {
                let answer = hyprland.objects.get(&configuration);
                !matches!(answer, Some(Kind::Configuration(None)))
            })
        });
        let answer = self.objects.remove(&configuration);
        self.wire
            .send(configuration, op::DESTROY_CONFIGURATION, &Args::default())?;
        waited.map_err(|fault| match fault {
            Fault::Refused(_) => Fault::Refused(
                "Hyprland takes this in once it shows something again: another session may have \
                 the screen."
                    .into(),
            ),
            lost => lost,
        })?;
        if answer != Some(Kind::Configuration(Some(true))) {
            return Err(Fault::Refused("Hyprland refuses that.".into()));
        }
        self.settle()
    }

    /// Hear all that changed until now.
    pub fn refresh(&mut self) -> Result<(), Fault> {
        self.settle()?;
        // An output that came was only asked then what it is.
        self.settle()
    }

    /// Whether an output came, left or changed since this was last asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Read what has come, once [`vdd_session::wait`] says there is something.
    pub fn read(&mut self) -> Result<(), Fault> {
        self.wire.read(Instant::now())?;
        self.catch_up()
    }

    /// Take in what came with an answer and after it.
    pub fn catch_up(&mut self) -> Result<(), Fault> {
        while let Some(event) = self.wire.event()? {
            self.take(event)?;
        }
        Ok(())
    }

    /// A picture of what an output shows. The pointer is left out where that
    /// can be: into a headless one Hyprland paints it itself.
    pub fn capture(&mut self, name: &str) -> Result<Picture, Fault> {
        let refused = |why: &str| Fault::Refused(format!("Hyprland gave no picture: {why}."));
        let output = self.output(name).map(|one| (one.object, one.orientation));
        let (Some((output, orientation)), Some(copies), Some(memory)) =
            (output, self.copies, self.memory)
        else {
            return Err(refused("there is nothing to take one of"));
        };
        let copy = self.object(Kind::Copy(Copying::Asked));
        let args = Args::default().u32(copy).i32(NO_POINTER).u32(output);
        self.wire.send(copies, op::COPY_OUTPUT, &args)?;
        let Some(layout) = self.offered(copy)? else {
            return Err(refused("it can't be taken now"));
        };
        let unknown = || refused(&format!("it is of a kind unknown here ({layout:?})"));
        let size = layout.size().ok_or_else(unknown)?;
        let mut file = shared(size).map_err(|error| refused(&error.to_string()))?;
        let pool = self.wire.allocate();
        let args = Args::default().u32(pool).u32(size);
        self.wire
            .send_with(memory, op::CREATE_POOL, &args, file.as_fd())?;
        let buffer = self.wire.allocate();
        self.wire.send_all(&[
            (pool, op::CREATE_BUFFER, layout.buffer(buffer)),
            (pool, op::DESTROY_POOL, Args::default()),
            (copy, op::COPY, Args::default().u32(buffer)),
        ])?;
        let made = self.until_within(PICTURED, |hyprland| {
            let copy = hyprland.objects.get(&copy);
            !matches!(copy, Some(Kind::Copy(Copying::Offered(_))))
        });
        let copied = self.objects.remove(&copy);
        self.wire.send_all(&[
            (copy, op::DESTROY_COPY, Args::default()),
            (buffer, op::DESTROY_BUFFER, Args::default()),
        ])?;
        made?;
        if copied != Some(Kind::Copy(Copying::Made)) {
            return Err(refused("it may not be taken"));
        }
        let mut bytes = vec![0; size as usize];
        file.read_exact(&mut bytes)
            .map_err(|error| refused(&error.to_string()))?;
        let picture = layout.picture(&bytes).ok_or_else(unknown)?;
        // As the screen has it, which is mounted that way round.
        Ok(if is_before(&self.version, TURNS_PICTURES) {
            turned(picture, orientation as u32)
        } else {
            picture
        })
    }

    /// How a copy that was asked for would be laid out: not at all where there
    /// can be none.
    fn offered(&mut self, copy: u32) -> Result<Option<Layout>, Fault> {
        self.until(|hyprland| {
            let copy = hyprland.objects.get(&copy);
            !matches!(copy, Some(Kind::Copy(Copying::Asked)))
        })?;
        Ok(match self.objects.get(&copy) {
            Some(Kind::Copy(Copying::Offered(layout))) => Some(*layout),
            _ => None,
        })
    }

    /// Have Hyprland draw an output once. Asking for a copy of one pixel does
    /// that, asleep or not. It's given up in the same breath: once a copy is
    /// made, programs that show whether the screen is shared are told so.
    fn stir(&mut self, name: &str) -> Result<(), Fault> {
        let on = |output: &&Output| output.name == name;
        let output = self.outputs().find(on).or_else(|| self.outputs().next());
        let (Some(output), Some(copies)) = (output.map(|output| output.object), self.copies) else {
            return Ok(());
        };
        let Some(pixel) = self.pixel()? else {
            return Ok(());
        };
        let copy = self.object(Kind::Copy(Copying::Asked));
        let (corner, size) = ([0, 0], [1, 1]);
        let args = Args::default().u32(copy).i32(NO_POINTER).u32(output);
        let args = corner.into_iter().chain(size).fold(args, Args::i32);
        self.wire.send(copies, op::COPY_REGION, &args)?;
        let layout = self.offered(copy)?;
        self.objects.remove(&copy);
        if let Some(layout) = layout
            && layout.stride.saturating_mul(layout.height) <= PIXEL
        {
            let buffer = self.wire.allocate();
            return self.wire.send_all(&[
                (pixel, op::CREATE_BUFFER, layout.buffer(buffer)),
                (copy, op::COPY, Args::default().u32(buffer)),
                (copy, op::DESTROY_COPY, Args::default()),
                (buffer, op::DESTROY_BUFFER, Args::default()),
            ]);
        }
        self.wire.send(copy, op::DESTROY_COPY, &Args::default())
    }

    /// The memory for that one, made when it's first needed. Nobody ever
    /// reads it.
    fn pixel(&mut self) -> Result<Option<u32>, Fault> {
        if self.pixel.is_none()
            && let (Some(memory), Ok(file)) = (self.memory, shared(PIXEL))
        {
            let pool = self.wire.allocate();
            let args = Args::default().u32(pool).u32(PIXEL);
            self.wire
                .send_with(memory, op::CREATE_POOL, &args, file.as_fd())?;
            self.pixel = Some(pool);
        }
        Ok(self.pixel)
    }

    /// An id for a new object of this kind.
    fn object(&mut self, kind: Kind) -> u32 {
        let id = self.wire.allocate();
        self.objects.insert(id, kind);
        id
    }

    /// Wait until Hyprland has done all it was asked so far, and said so.
    fn settle(&mut self) -> Result<(), Fault> {
        let callback = self.object(Kind::Callback);
        self.wire
            .send(DISPLAY, op::SYNC, &Args::default().u32(callback))?;
        self.until(|hyprland| !hyprland.objects.contains_key(&callback))
    }

    /// Take in what Hyprland says until `done`.
    fn until(&mut self, done: impl Fn(&Self) -> bool) -> Result<(), Fault> {
        self.until_within(self.patience, done)
    }

    fn until_within(
        &mut self,
        within: Duration,
        done: impl Fn(&Self) -> bool,
    ) -> Result<(), Fault> {
        let deadline = Instant::now() + within;
        while !done(self) {
            if let Some(event) = self.wire.event()? {
                self.take(event)?;
            } else if !self.wire.read(deadline)? {
                return Err(Fault::Refused("Hyprland gave no answer.".into()));
            }
        }
        Ok(())
    }

    fn take(&mut self, event: Event) -> Result<(), Fault> {
        let mut args = Reader::new(&event.body);
        if event.object == DISPLAY {
            if event.opcode == op::PROTOCOL_ERROR {
                let _ = (args.u32(), args.u32());
                let why = args.string().unwrap_or_default();
                return Err(Fault::Lost(format!("Hyprland hung up on us: {why}")));
            }
            return Ok(());
        }
        // An event said short of what it should hold is passed over.
        let _ = self.take_from(event.object, event.opcode, args);
        Ok(())
    }

    fn take_from(&mut self, object: u32, opcode: u16, mut args: Reader<'_>) -> Option<()> {
        match self.objects.get_mut(&object)? {
            Kind::Registry => match opcode {
                op::GLOBAL => {
                    let (name, interface, version) = (args.u32()?, args.string()?, args.u32()?);
                    self.global(name, &interface, version);
                }
                op::GLOBAL_REMOVE => self.leave(args.u32()?),
                _ => {}
            },
            Kind::Callback => {
                self.objects.remove(&object);
            }
            Kind::Output(global) => {
                let output = self.outputs.get_mut(global)?;
                match opcode {
                    op::GEOMETRY => {
                        // A place that Hyprland may not have told anew, a size
                        // in millimetres, the subpixels, and who made it.
                        let _ = [(); 5].map(|()| args.i32());
                        let _ = (args.string()?, args.string()?);
                        output.orientation = Orientation::from_raw(args.u32()?);
                    }
                    op::MODE => {
                        let current = args.u32()? & CURRENT != 0;
                        let (width, height) = (args.u32()?, args.u32()?);
                        let hz = (args.u32()? + 500) / 1000;
                        if current {
                            output.mode = Mode { width, height, hz };
                        }
                    }
                    op::NAME => output.name = args.string()?,
                    op::DONE => self.changed = true,
                    _ => {}
                }
            }
            Kind::Place(global) => {
                let area = &mut self.outputs.get_mut(global)?.area;
                let (first, second) = (args.i32()?, args.i32()?);
                match opcode {
                    op::POSITION => (area.x, area.y) = (first, second),
                    op::SIZE => (area.width, area.height) = (first, second),
                    _ => {}
                }
                self.changed = true;
            }
            Kind::Manager => match opcode {
                op::HEAD => {
                    let head = args.u32()?;
                    self.objects.insert(head, Kind::Head);
                    self.heads.insert(head, Head::default());
                }
                op::SERIAL => {
                    self.serial = args.u32()?;
                    self.changed = true;
                }
                _ => {}
            },
            Kind::Head => match opcode {
                op::HEAD_NAME => self.heads.get_mut(&object)?.name = args.string()?,
                op::HEAD_SCALE => self.heads.get_mut(&object)?.scale = args.fixed()?,
                op::FINISHED => {
                    self.objects.remove(&object);
                    self.heads.remove(&object);
                    self.changed = true;
                    let _ = self.wire.send(object, op::RELEASE_HEAD, &Args::default());
                }
                _ => {}
            },
            Kind::Configuration(taken) => *taken = Some(opcode == op::SUCCEEDED),
            Kind::Copy(copying) => match opcode {
                op::LAYOUT => {
                    *copying = Copying::Offered(Layout {
                        format: args.u32()?,
                        width: args.u32()?,
                        height: args.u32()?,
                        stride: args.u32()?,
                    });
                }
                op::COPIED => *copying = Copying::Made,
                op::COPY_FAILED => *copying = Copying::Failed,
                _ => {}
            },
        }
        Some(())
    }

    /// Something Hyprland offers: take what is used here.
    fn global(&mut self, name: u32, interface: &str, version: u32) {
        match interface {
            OUTPUT if version >= OUTPUT_VERSION => {
                let object = self.bind(name, interface, OUTPUT_VERSION);
                self.objects.insert(object, Kind::Output(name));
                let output = Output {
                    object,
                    ..Output::default()
                };
                self.outputs.insert(name, output);
                self.ask_place(name);
            }
            PLACES if self.places.is_none() => {
                let version = version.min(PLACES_VERSION);
                self.places = Some(self.bind(name, interface, version));
            }
            MANAGER if self.manager.is_none() && version >= MANAGER_VERSION => {
                let manager = self.bind(name, interface, MANAGER_VERSION);
                self.objects.insert(manager, Kind::Manager);
                self.manager = Some(manager);
            }
            MEMORY if self.memory.is_none() => self.memory = Some(self.bind(name, interface, 1)),
            // The first says one layout, and nothing after it.
            COPIES if self.copies.is_none() => self.copies = Some(self.bind(name, interface, 1)),
            _ => {}
        }
    }

    /// Ask where the output that came as `global` is, and hear of it whenever
    /// that changes: the output itself may not say so.
    fn ask_place(&mut self, global: u32) {
        let (Some(places), Some(output)) = (self.places, self.outputs.get(&global)) else {
            return;
        };
        if output.place != 0 {
            return;
        }
        let object = output.object;
        let place = self.object(Kind::Place(global));
        let args = Args::default().u32(place).u32(object);
        // A connection that is gone says so at the next read.
        let _ = self.wire.send(places, op::GET_PLACE, &args);
        if let Some(output) = self.outputs.get_mut(&global) {
            output.place = place;
        }
    }

    fn bind(&mut self, name: u32, interface: &str, version: u32) -> u32 {
        let id = self.wire.allocate();
        let args = Args::default()
            .u32(name)
            .string(interface)
            .u32(version)
            .u32(id);
        // Likewise.
        let _ = self.wire.send(self.registry, op::BIND, &args);
        id
    }

    fn leave(&mut self, global: u32) {
        let Some(output) = self.outputs.remove(&global) else {
            return;
        };
        for (object, destroy) in [
            (output.place, op::DESTROY_PLACE),
            (output.object, op::RELEASE_OUTPUT),
        ] {
            if self.objects.remove(&object).is_some() {
                let _ = self.wire.send(object, destroy, &Args::default());
            }
        }
        self.changed = true;
    }
}

impl AsFd for Hyprland {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.wire.as_fd()
    }
}

/// Memory of this many bytes that another program may write to.
fn shared(size: u32) -> std::io::Result<File> {
    let file = memfd_create("parsec-display", MemfdFlags::CLOEXEC)?;
    ftruncate(&file, size.into())?;
    Ok(File::from(file))
}

/// Whether a version is older than another. One that can't be read is new.
fn is_before(version: &str, other: (u32, u32)) -> bool {
    let mut numbers = version.split('.').map(str::parse);
    match (numbers.next(), numbers.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor) < other,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, Rule, V0_53, V0_57};

    const VERSIONS: [&str; 2] = [V0_53, V0_57];

    const fn mode(width: u32, height: u32, hz: u32) -> Mode {
        Mode { width, height, hz }
    }

    fn at(mode: Mode) -> Change {
        Change {
            mode: Some(mode),
            ..Change::default()
        }
    }

    const fn area(x: i32, y: i32, width: i32, height: i32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn lists_the_outputs_that_are_on() {
        for version in VERSIONS {
            let fake = Fake::new(version);
            let turned = Rule {
                scale: Some(1.25),
                transform: Some(1),
                ..Rule::default()
            };
            fake.state().rules.insert("DP-2".into(), turned);
            fake.plug("DP-2");
            fake.plug(STAND_IN);
            let hyprland = fake.connect();
            assert_eq!(hyprland.version(), version);
            let names: Vec<_> = hyprland.outputs().map(|o| o.name.as_str()).collect();
            assert_eq!(names, ["DP-1", "DP-2"]);
            let monitor = hyprland.output("DP-1").unwrap();
            assert_eq!(monitor.mode(), Some(mode(2560, 1440, 120)), "119.998 Hz");
            assert_eq!(monitor.area, area(0, 0, 2560, 1440));
            let turned = hyprland.output("DP-2").unwrap();
            assert_eq!(turned.orientation, Orientation::Portrait);
            assert_eq!(turned.area, area(2560, 0, 1152, 2048));
            assert_eq!(hyprland.scale("DP-2"), Scale::new(1.25));
        }
    }

    #[test]
    fn follows_monitors_as_they_come_and_go() {
        let fake = Fake::new(V0_57);
        let mut hyprland = fake.connect();
        hyprland.take_changed();
        assert!(!hyprland.take_changed());
        fake.plug("DP-2");
        hyprland.until(|h| h.output("DP-2").is_some()).unwrap();
        assert!(hyprland.take_changed());
        fake.unplug("DP-1");
        // Nothing but its place changes of the one that is left.
        let moved = |h: &Hyprland| h.output("DP-2").is_some_and(|one| one.area.x == 0);
        hyprland.until(moved).unwrap();
        assert!(hyprland.output("DP-1").is_none() && !hyprland.has("DP-1"));
        assert!(hyprland.take_changed());
    }

    #[test]
    fn adds_a_display_and_removes_it() {
        for version in VERSIONS {
            let fake = Fake::new(version);
            let mut hyprland = fake.connect();
            hyprland.add("One").unwrap();
            let one = hyprland.output("One").unwrap();
            assert_eq!(one.area, area(2560, 0, 960, 540), "at scale 2");
            // An older aquamarine gives it none.
            let first = (version == V0_57).then_some(mode(1920, 1080, 60));
            assert_eq!(one.mode(), first);
            let twice = hyprland.add("One");
            assert!(matches!(twice, Err(Fault::Refused(_))), "{twice:?}");
            assert_eq!(fake.state().outputs.len(), 2);
            hyprland.remove(&["One".into(), "Two".into()]).unwrap();
            assert!(!hyprland.has("One") && fake.output("One").is_none());
        }
    }

    #[test]
    fn sets_a_display_be_the_desktop_ever_so_quiet() {
        for version in VERSIONS {
            let fake = Fake::new(version);
            let mut hyprland = fake.connect();
            hyprland.add("One").unwrap();
            let phone = mode(1284, 2778, 120);
            let all = Change {
                mode: Some(phone),
                scale: Scale::new(1.5),
                orientation: Some(Orientation::LandscapeFlipped),
            };
            hyprland.set("One", all).unwrap();
            let one = hyprland.output("One").unwrap();
            assert_eq!(one.mode(), Some(phone));
            assert_eq!(one.orientation, Orientation::LandscapeFlipped);
            assert_eq!(one.area, area(2560, 0, 856, 1852));
            assert_eq!(hyprland.scale("One"), Scale::new(1.5));
            // Each thing by itself leaves the others as they are.
            hyprland.set("One", at(mode(3840, 2160, 60))).unwrap();
            let set = fake.output("One").unwrap();
            assert_eq!(set.mode, ((3840, 2160), 60_000));
            assert_eq!((set.scale, set.transform), (1.5, 2));
            assert_eq!(fake.state().copied, 0, "nobody was told of a shared screen");
            let none = hyprland.set("Two", at(phone));
            assert!(matches!(none, Err(Fault::Refused(_))), "{none:?}");
        }
    }

    #[test]
    fn tells_every_program_of_a_turn() {
        for version in VERSIONS {
            let fake = Fake::new(version);
            let mut hyprland = fake.connect();
            hyprland.add("One").unwrap();
            hyprland.set("One", at(mode(1280, 720, 60))).unwrap();
            let mut other = fake.connect();
            for (turns, quarters) in [1, 2, 3, 0, 1, 2, 3].into_iter().enumerate() {
                let to = Orientation::from_raw(quarters);
                let turn = Change {
                    orientation: Some(to),
                    ..Change::default()
                };
                // At last by one that knows nothing of those before.
                if turns > 4 {
                    drop(hyprland);
                    std::thread::sleep(Duration::from_millis(20));
                    hyprland = fake.connect();
                }
                hyprland.set("One", turn).unwrap();
                other.refresh().unwrap();
                assert_eq!(other.output("One").unwrap().orientation, to, "{version}");
                assert_eq!(hyprland.scale("One"), Some(Scale::DOUBLE), "as it was");
            }
        }
    }

    #[test]
    fn leaves_to_the_rules_what_it_does_not_set() {
        let fake = Fake::new(V0_57);
        let rule = Rule {
            mode: Some(((1280, 720), 60_000)),
            scale: Some(1.25),
            off: true,
            ..Rule::default()
        };
        fake.state().rules.insert("One".into(), rule);
        let mut hyprland = fake.connect();
        hyprland.add("One").unwrap();
        assert!(hyprland.has("One") && hyprland.output("One").is_none());
        hyprland.set("One", at(mode(2560, 1440, 60))).unwrap();
        assert_eq!(hyprland.scale("One"), Scale::new(1.25));
        // Nor does what it set go with the next look at the rules.
        fake.reload();
        hyprland.refresh().unwrap();
        let one = hyprland.output("One").unwrap();
        assert_eq!(one.mode(), Some(mode(2560, 1440, 60)));
    }

    #[test]
    fn says_what_hyprland_does_not_do() {
        let fake = Fake::new(V0_57);
        let mut first = fake.connect();
        first.add("One").unwrap();
        first.set("One", at(mode(1280, 720, 60))).unwrap();
        let mut second = fake.connect_hasty(Duration::from_millis(60));
        let late = second.set("One", at(mode(1600, 900, 60)));
        assert_eq!(
            late,
            Err(Fault::Refused(
                "Hyprland keeps One as another program set it.".into()
            ))
        );
        fake.state().away = true;
        let away = second.set("One", at(mode(1280, 720, 60)));
        let why = away.unwrap_err().to_string();
        assert!(why.contains("once it shows something again"), "{why}");
        // It goes on from there.
        fake.state().away = false;
        second.set("One", at(mode(1280, 720, 60))).unwrap();
    }

    #[test]
    fn takes_a_picture_of_what_a_display_shows() {
        for version in VERSIONS {
            let fake = Fake::new(version);
            let mut hyprland = fake.connect();
            hyprland.add("One").unwrap();
            let turned = Change {
                orientation: Some(Orientation::Portrait),
                ..at(mode(1280, 720, 60))
            };
            hyprland.set("One", turned).unwrap();
            let picture = hyprland.capture("One").unwrap();
            assert_eq!((picture.width, picture.height), (720, 1280));
            assert_eq!(picture.rgba.len(), 720 * 1280 * 4);
            assert!(picture.rgba.chunks(4).all(|pixel| pixel == [0, 0, 0, 255]));
            assert_eq!(fake.state().copied, 1);
            let none = hyprland.capture("Two");
            assert!(matches!(none, Err(Fault::Refused(_))), "{none:?}");
        }
    }

    #[test]
    fn puts_the_pointer_back_where_it_was() {
        for version in VERSIONS {
            let fake = Fake::new(version);
            let mut hyprland = fake.connect();
            for name in ["One", "Two", "Three"] {
                hyprland.add(name).unwrap();
            }
            fake.state().pointer = (300, 200);
            hyprland.remove(&["Three".into()]).unwrap();
            assert_eq!(fake.state().pointer, (300, 200), "on the monitor");
            // The one it's on moves to the left as one before it goes.
            fake.state().pointer = (2560 + 960 + 30, 40);
            hyprland.remove(&["One".into()]).unwrap();
            assert_eq!(fake.state().pointer, (2560 + 30, 40));
            // And with its own gone it's where Hyprland puts it.
            hyprland.remove(&["Two".into()]).unwrap();
            assert_eq!(fake.state().pointer, (1280, 720));
        }
    }

    #[test]
    fn hears_when_hyprland_is_gone() {
        let fake = Fake::new(V0_57);
        let mut hyprland = fake.connect();
        fake.hang_up();
        let after = Instant::now() + ANSWER;
        while hyprland.read().is_ok() {
            assert!(Instant::now() < after, "it never heard");
        }
        assert!(matches!(hyprland.settle(), Err(Fault::Lost(_))));
    }

    #[test]
    fn leaves_the_pointer_free_to_go_everywhere() {
        for version in VERSIONS {
            let fake = Fake::new(version);
            // As a monitor that was off and on again: right of ours.
            fake.unplug("DP-1");
            let mut hyprland = fake.connect();
            hyprland.add("One").unwrap();
            fake.plug("DP-1");
            hyprland.refresh().unwrap();
            assert_eq!(hyprland.output("DP-1").unwrap().area.x, 960);
            hyprland.remove(&["One".into()]).unwrap();
            hyprland.commands.point((10, 10)).unwrap();
            assert_eq!(fake.state().pointer, (10, 10), "{version}");
            assert_eq!(fake.state().outputs.len(), 1);
        }
    }

    #[test]
    fn tells_versions_apart() {
        for version in ["0.53.3", "0.57", "0.60.0", "1.0.0", "of a branch"] {
            assert!(!is_before(version, OLDEST), "{version}");
        }
        for version in ["0.52.2", "0.9.1"] {
            assert!(is_before(version, OLDEST), "{version}");
        }
    }
}

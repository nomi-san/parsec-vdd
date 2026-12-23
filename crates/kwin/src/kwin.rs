//! KWin, as a program of its session sees it: its outputs and their modes,
//! and virtual outputs of our own.
//!
//! A virtual output comes with a screencast of it
//! (`zkde_screencast_unstable_v1`), and lives until the screencast is closed
//! or the connection is gone. The screencast is only that lease here: it
//! keeps its first size when the output gets another, so whoever wants the
//! pictures opens one of their own.
//!
//! KWin's interfaces, by version:
//! - up to 6.7 it keeps the screencast from every program that no `.desktop`
//!   file grants it to ([`crate::permission`]), from 6.8 on only from
//!   sandboxed ones;
//! - up to 6.6 each output is announced by itself, from 6.7 on a list hands
//!   them out;
//! - from 6.6.1 on a virtual output takes custom modes, and from 6.8 on their
//!   timings. Before it has one, its first, at 60 Hz.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use vdd_core::{Mode, Orientation};
use vdd_session::folders;

use crate::modes;
use crate::wire::{Args, Event, Reader, Wire};

/// How long KWin may take to answer.
const ANSWER: Duration = Duration::from_secs(5);

/// The connection itself.
const DISPLAY: u32 = 1;

const SCREENCAST: &str = "zkde_screencast_unstable_v1";
const MANAGEMENT: &str = "kde_output_management_v2";
const LIST: &str = "kde_output_device_registry_v2";
const DEVICE: &str = "kde_output_device_v2";
const ORDER: &str = "kde_output_order_v1";

/// The version of an output that is understood here. The list takes none
/// older; later ones only say more.
const DEVICE_VERSION: u32 = 21;
/// The screencast's with a description for the output, KWin 6.3's.
const SCREENCAST_VERSION: u32 = 4;
/// Management's with lists of modes; one more, and they have timings.
const TIMINGS_VERSION: u32 = 22;

/// What is used of each interface, by the numbers KDE's descriptions give it.
mod op {
    // wl_display
    pub const SYNC: u16 = 0;
    pub const GET_REGISTRY: u16 = 1;
    pub const PROTOCOL_ERROR: u16 = 0;
    // wl_registry
    pub const BIND: u16 = 0;
    pub const GLOBAL: u16 = 0;
    pub const GLOBAL_REMOVE: u16 = 1;
    // zkde_screencast_unstable_v1, and the stream it makes
    pub const STREAM_VIRTUAL_OUTPUT_WITH_DESCRIPTION: u16 = 5;
    pub const CLOSE: u16 = 0;
    pub const CREATED: u16 = 1;
    pub const STREAM_FAILED: u16 = 2;
    // kde_output_device_registry_v2
    pub const OUTPUT: u16 = 1;
    // kde_output_device_v2
    pub const RELEASE: u16 = 0;
    pub const GEOMETRY: u16 = 0;
    pub const CURRENT_MODE: u16 = 1;
    pub const MODE: u16 = 2;
    pub const DONE: u16 = 3;
    pub const SCALE: u16 = 4;
    pub const ENABLED: u16 = 6;
    pub const CAPABILITIES: u16 = 10;
    pub const NAME: u16 = 14;
    pub const REMOVED: u16 = 36;
    // kde_output_device_mode_v2
    pub const SIZE: u16 = 0;
    pub const REFRESH: u16 = 1;
    pub const MODE_REMOVED: u16 = 3;
    // kde_output_management_v2
    pub const CREATE_CONFIGURATION: u16 = 0;
    pub const CREATE_MODE_LIST: u16 = 1;
    // kde_output_configuration_v2
    pub const ENABLE: u16 = 0;
    pub const SET_MODE: u16 = 1;
    pub const SET_TRANSFORM: u16 = 2;
    pub const APPLY: u16 = 5;
    pub const DESTROY_CONFIGURATION: u16 = 6;
    pub const SET_PRIORITY: u16 = 11;
    pub const SET_CUSTOM_MODES: u16 = 28;
    pub const APPLIED: u16 = 0;
    pub const FAILED: u16 = 1;
    pub const FAILURE_REASON: u16 = 2;
    // kde_mode_list_v2
    pub const DESTROY_MODE_LIST: u16 = 0;
    pub const ADD_MODE: u16 = 1;
    pub const SET_RESOLUTION: u16 = 2;
    pub const SET_REFRESH_RATE: u16 = 3;
    pub const SET_REDUCED_BLANKING: u16 = 4;
    pub const ADD_CVT: u16 = 5;
    // kde_output_order_v1
    pub const ORDERED: u16 = 0;
    pub const ORDER_DONE: u16 = 1;
}

/// The screencast's pointer: left out. Nobody looks at ours.
const POINTER_HIDDEN: u32 = 1;
/// The capability of an output that takes custom modes.
const CUSTOM_MODES: u32 = 0x2000;

/// Why KWin didn't do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It refused, or can't: in words for a person.
    Refused(String),
    /// The connection is gone, or was never there.
    Lost(String),
}

impl Fault {
    pub(crate) fn lost(error: std::io::Error) -> Self {
        Self::Lost(format!("KWin is gone ({error})"))
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(text) | Self::Lost(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Fault {}

/// One of KWin's outputs: a monitor, or a virtual display.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// KWin's name for it, such as `DP-1` or `Virtual-ParsecDisplay-1`.
    pub name: String,
    /// The name System Settings shows: a monitor's model, or what a virtual
    /// display was described as.
    pub shown: String,
    pub enabled: bool,
    pub scale: f64,
    pub orientation: Orientation,
    pub position: (i32, i32),
    capabilities: u32,
    /// By their objects.
    modes: BTreeMap<u32, (Mode, u32)>,
    current: Option<u32>,
    /// The global it came as, where there is no list.
    global: Option<u32>,
    /// All of it was said once.
    whole: bool,
}

impl Output {
    pub fn mode(&self) -> Option<Mode> {
        self.modes.get(&self.current?).map(|(mode, _)| *mode)
    }

    pub fn modes(&self) -> impl Iterator<Item = Mode> {
        self.modes.values().map(|(mode, _)| *mode)
    }

    /// Whether it takes modes of ours. A virtual display that doesn't has its
    /// first alone.
    pub fn takes_modes(&self) -> bool {
        self.capabilities & CUSTOM_MODES != 0
    }

    /// The object of the mode of this size whose rate is nearest, within half
    /// a hertz: a rate of KWin's own making is a little off.
    fn find(&self, mode: Mode) -> Option<u32> {
        let off = |millihertz: u32| millihertz.abs_diff(mode.hz * 1000);
        self.modes
            .iter()
            .filter(|(_, (one, _))| (one.width, one.height) == (mode.width, mode.height))
            .filter(|(_, (_, rate))| off(*rate) <= 500)
            .min_by_key(|(_, (_, rate))| off(*rate))
            .map(|(id, _)| *id)
    }
}

/// What an object is, by which its events are read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Registry,
    Callback,
    List,
    Order,
    Output,
    /// A mode, of the output with this object.
    Mode(u32),
    /// A configuration, and what KWin said of it.
    Configuration(Option<Result<(), String>>),
    /// A screencast of ours, likewise.
    Stream(Option<Result<(), String>>),
}

/// A connection to KWin.
#[derive(Debug)]
pub struct KWin {
    wire: Wire,
    registry: u32,
    /// By their objects; one that isn't here has nothing to say to us.
    objects: HashMap<u32, Kind>,
    /// Each bound interface's object and version.
    management: Option<(u32, u32)>,
    screencast: Option<u32>,
    list: Option<u32>,
    outputs: BTreeMap<u32, Output>,
    /// The outputs' names, the primary one's first.
    order: Vec<String>,
    /// The same, while KWin is saying it.
    ordering: Vec<String>,
    changed: bool,
    /// How long to wait for an answer.
    pub(crate) patience: Duration,
}

impl KWin {
    /// Connect to the KWin of this user's session: the one
    /// `$WAYLAND_DISPLAY` names, else the first found, as a shell over SSH
    /// lacks the variable.
    pub fn connect() -> Result<Self, Fault> {
        let mut others = false;
        for path in sockets() {
            let Ok(stream) = UnixStream::connect(path) else {
                continue;
            };
            match Self::over(stream) {
                Ok(kwin) if kwin.management.is_some() => return Ok(kwin),
                _ => others = true,
            }
        }
        Err(Fault::Lost(
            if others {
                "This desktop is not KDE Plasma 6.3 or newer on Wayland, the only one with \
                 virtual displays for vdd so far."
            } else {
                "No desktop on Wayland is running for this user."
            }
            .into(),
        ))
    }

    /// The same over a connected stream, to whatever compositor.
    pub(crate) fn over(stream: UnixStream) -> Result<Self, Fault> {
        let mut kwin = Self {
            wire: Wire::new(stream)?,
            registry: 0,
            objects: HashMap::new(),
            management: None,
            screencast: None,
            list: None,
            outputs: BTreeMap::new(),
            order: Vec::new(),
            ordering: Vec::new(),
            changed: false,
            patience: ANSWER,
        };
        kwin.registry = kwin.object(Kind::Registry);
        let registry = Args::default().u32(kwin.registry);
        kwin.wire.send(DISPLAY, op::GET_REGISTRY, &registry)?;
        kwin.refresh()?;
        Ok(kwin)
    }

    /// Every output, monitors and virtual displays, on or off.
    pub fn outputs(&self) -> impl Iterator<Item = &Output> {
        self.outputs.values().filter(|output| output.whole)
    }

    pub fn output(&self, name: &str) -> Option<&Output> {
        self.outputs().find(|output| output.name == name)
    }

    /// The primary output's name.
    pub fn primary(&self) -> Option<&str> {
        self.order.first().map(String::as_str)
    }

    /// Whether KWin lets this program add displays.
    pub fn may_add(&self) -> bool {
        self.screencast.is_some()
    }

    /// Add a virtual display called `Virtual-NAME`, `shown` to people as that,
    /// at this size and 60 Hz; KWin puts back what it knows of one with this
    /// name. Answers what [`Self::remove`] takes.
    pub fn add(&mut self, name: &str, shown: &str, size: (u32, u32)) -> Result<u32, Fault> {
        let Some(screencast) = self.screencast else {
            return Err(Fault::Refused(
                "KWin does not let this program add displays.".into(),
            ));
        };
        let output = output_name(name);
        // KWin would make a second one of the same name.
        if self.output(&output).is_some() {
            return Err(Fault::Refused(format!("There is a {output} already.")));
        }
        let stream = self.object(Kind::Stream(None));
        let args = Args::default()
            .u32(stream)
            .string(name)
            .string(shown)
            .u32(size.0)
            .u32(size.1)
            .fixed(1.0)
            .u32(POINTER_HIDDEN);
        self.wire.send(
            screencast,
            op::STREAM_VIRTUAL_OUTPUT_WITH_DESCRIPTION,
            &args,
        )?;
        let made = self
            .until(|kwin| !matches!(kwin.objects.get(&stream), Some(Kind::Stream(None))))
            .and_then(|()| match self.objects.get(&stream) {
                Some(Kind::Stream(Some(Err(why)))) => Err(Fault::Refused(why.clone())),
                _ => self.until(|kwin| kwin.output(&output).is_some()),
            });
        if let Err(fault) = made {
            // The output may be there all the same.
            self.close(stream)?;
            return Err(fault);
        }
        Ok(stream)
    }

    /// Remove a display of ours, by its name and what [`Self::add`] answered.
    pub fn remove(&mut self, name: &str, stream: u32) -> Result<(), Fault> {
        self.close(stream)?;
        let output = output_name(name);
        self.until(|kwin| kwin.output(&output).is_none())
    }

    fn close(&mut self, stream: u32) -> Result<(), Fault> {
        self.objects.remove(&stream);
        self.wire.send(stream, op::CLOSE, &Args::default())
    }

    /// Have an output that takes them offer `modes`, and no others beside its
    /// first and the one it's at.
    pub fn offer(&mut self, output: &str, modes: &[Mode]) -> Result<(), Fault> {
        let device = self.device(output)?;
        let Some((management, version)) = self.management else {
            return Err(Fault::Refused("KWin sets no modes.".into()));
        };
        let list = self.wire.allocate();
        self.wire
            .send(management, op::CREATE_MODE_LIST, &Args::default().u32(list))?;
        for mode in modes {
            if version >= TIMINGS_VERSION {
                let args = modes::timings(*mode)
                    .into_iter()
                    .fold(Args::default(), Args::u32);
                self.wire.send(list, op::ADD_CVT, &args)?;
                continue;
            }
            let size = Args::default().u32(mode.width).u32(mode.height);
            self.wire.send(list, op::SET_RESOLUTION, &size)?;
            let rate = Args::default().u32(mode.hz * 1000);
            self.wire.send(list, op::SET_REFRESH_RATE, &rate)?;
            let reduced = Args::default().u32(1);
            self.wire.send(list, op::SET_REDUCED_BLANKING, &reduced)?;
            self.wire.send(list, op::ADD_MODE, &Args::default())?;
        }
        let args = Args::default().u32(device).u32(list);
        let answer = self.configure(&[(op::SET_CUSTOM_MODES, args)]);
        self.wire
            .send(list, op::DESTROY_MODE_LIST, &Args::default())?;
        answer?;
        // The new modes' objects, which came with the answer or after it.
        self.settle()
    }

    /// Set an output to one of its modes.
    pub fn set_mode(&mut self, output: &str, mode: Mode) -> Result<(), Fault> {
        let device = self.device(output)?;
        let wanted = self.outputs[&device]
            .find(mode)
            .ok_or_else(|| Fault::Refused(format!("{output} has no mode of {mode}.")))?;
        let args = Args::default().u32(device).u32(wanted);
        self.configure(&[(op::SET_MODE, args)])?;
        self.settle()
    }

    /// Turn an output.
    pub fn turn(&mut self, output: &str, orientation: Orientation) -> Result<(), Fault> {
        let args = Args::default()
            .u32(self.device(output)?)
            .i32(orientation as i32);
        self.configure(&[(op::SET_TRANSFORM, args)])?;
        self.settle()
    }

    /// Make an output the primary one; the others keep their order after it.
    pub fn make_primary(&mut self, output: &str) -> Result<(), Fault> {
        let first = self.device(output)?;
        let place = |name: &str| self.order.iter().position(|one| one == name);
        let mut others: Vec<(usize, u32)> = self
            .outputs
            .iter()
            .filter(|(device, one)| **device != first && one.whole && one.enabled)
            .map(|(device, one)| (place(&one.name).unwrap_or(usize::MAX), *device))
            .collect();
        others.sort_unstable();
        let priorities = std::iter::once(first).chain(others.into_iter().map(|(_, device)| device));
        let changes: Vec<_> = priorities
            .zip(1..)
            .map(|(device, priority)| {
                let args = Args::default().u32(device).u32(priority);
                (op::SET_PRIORITY, args)
            })
            .collect();
        self.configure(&changes)?;
        self.settle()
    }

    /// Turn an output on, which KWin adds turned off where a person had one of
    /// its name so.
    pub fn enable(&mut self, output: &str) -> Result<(), Fault> {
        let args = Args::default().u32(self.device(output)?).i32(1);
        self.configure(&[(op::ENABLE, args)])?;
        self.settle()
    }

    /// Hear all that changed until now.
    pub fn refresh(&mut self) -> Result<(), Fault> {
        self.settle()?;
        // One that came by itself, as before KWin 6.7, was only asked then what
        // it is. And the first time that goes for everything.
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

    fn device(&self, output: &str) -> Result<u32, Fault> {
        self.outputs
            .iter()
            .find(|(_, one)| one.whole && one.name == output)
            .map(|(device, _)| *device)
            .ok_or_else(|| Fault::Refused(format!("KWin has no {output}.")))
    }

    /// Change something of the outputs, all of it or nothing, and wait for
    /// KWin's word on it.
    fn configure(&mut self, changes: &[(u16, Args)]) -> Result<(), Fault> {
        let Some((management, _)) = self.management else {
            return Err(Fault::Refused("KWin sets no modes.".into()));
        };
        let configuration = self.object(Kind::Configuration(None));
        let new = Args::default().u32(configuration);
        self.wire.send(management, op::CREATE_CONFIGURATION, &new)?;
        for (request, args) in changes {
            self.wire.send(configuration, *request, args)?;
        }
        self.wire.send(configuration, op::APPLY, &Args::default())?;
        let waited = self.until(|kwin| {
            !matches!(
                kwin.objects.get(&configuration),
                Some(Kind::Configuration(None))
            )
        });
        let answer = self.objects.remove(&configuration);
        self.wire
            .send(configuration, op::DESTROY_CONFIGURATION, &Args::default())?;
        waited?;
        match answer {
            Some(Kind::Configuration(Some(Err(why)))) => Err(Fault::Refused(why)),
            _ => Ok(()),
        }
    }

    /// An id for a new object of this kind.
    fn object(&mut self, kind: Kind) -> u32 {
        let id = self.wire.allocate();
        self.objects.insert(id, kind);
        id
    }

    /// Wait until KWin has done all it was asked so far, and said so.
    fn settle(&mut self) -> Result<(), Fault> {
        let callback = self.object(Kind::Callback);
        self.wire
            .send(DISPLAY, op::SYNC, &Args::default().u32(callback))?;
        self.until(|kwin| !kwin.objects.contains_key(&callback))
    }

    /// Take in what KWin says until `done`.
    fn until(&mut self, done: impl Fn(&Self) -> bool) -> Result<(), Fault> {
        let deadline = Instant::now() + self.patience;
        while !done(self) {
            if let Some(event) = self.wire.event()? {
                self.take(event)?;
            } else if !self.wire.read(deadline)? {
                return Err(Fault::Refused("KWin gave no answer.".into()));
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
                return Err(Fault::Lost(format!("KWin hung up on us: {why}")));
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
                op::GLOBAL_REMOVE => {
                    let name = Some(args.u32()?);
                    let gone = self.outputs.iter().find(|(_, one)| one.global == name);
                    self.leave(*gone?.0);
                }
                _ => {}
            },
            Kind::Callback => {
                self.objects.remove(&object);
            }
            Kind::List => {
                if opcode == op::OUTPUT {
                    self.arrive(args.u32()?, None);
                }
            }
            Kind::Order => match opcode {
                op::ORDERED => self.ordering.push(args.string()?),
                op::ORDER_DONE => {
                    self.order = std::mem::take(&mut self.ordering);
                    self.changed = true;
                }
                _ => {}
            },
            Kind::Output if opcode == op::REMOVED => {
                self.leave(object);
                let _ = self.wire.send(object, op::RELEASE, &Args::default());
            }
            Kind::Output => {
                if let Some(mode) = self.outputs.get_mut(&object)?.take(opcode, args)? {
                    self.objects.insert(mode, Kind::Mode(object));
                }
                self.changed |= opcode == op::DONE;
            }
            Kind::Mode(output) => {
                let output = self.outputs.get_mut(output);
                let modes = output.map(|output| &mut output.modes);
                if opcode == op::MODE_REMOVED {
                    modes.map(|modes| modes.remove(&object));
                    self.objects.remove(&object);
                    return Some(());
                }
                let (mode, rate) = modes?.get_mut(&object)?;
                match opcode {
                    op::SIZE => (mode.width, mode.height) = (args.u32()?, args.u32()?),
                    op::REFRESH => {
                        *rate = args.u32()?;
                        mode.hz = (*rate + 500) / 1000;
                    }
                    _ => {}
                }
            }
            Kind::Configuration(answer) => match opcode {
                // The reason, where there is one, comes before the failure.
                op::FAILURE_REASON => *answer = Some(Err(args.string()?)),
                op::FAILED if answer.is_none() => {
                    *answer = Some(Err("KWin refused, and did not say why.".into()));
                }
                op::APPLIED => *answer = Some(Ok(())),
                _ => {}
            },
            Kind::Stream(answer) => match opcode {
                op::CREATED => *answer = Some(Ok(())),
                op::STREAM_FAILED => *answer = Some(Err(args.string()?)),
                // Closed by KWin, as when PipeWire restarts: the display stays
                // until we close it too.
                _ => {}
            },
        }
        Some(())
    }

    /// Something KWin offers: take what is used here.
    fn global(&mut self, name: u32, interface: &str, version: u32) {
        match interface {
            MANAGEMENT if self.management.is_none() => {
                let version = version.min(TIMINGS_VERSION);
                self.management = Some((self.bind(name, interface, version), version));
            }
            SCREENCAST if self.screencast.is_none() && version >= SCREENCAST_VERSION => {
                self.screencast = Some(self.bind(name, interface, SCREENCAST_VERSION));
            }
            LIST if self.list.is_none() && version >= DEVICE_VERSION => {
                let list = self.bind(name, interface, DEVICE_VERSION);
                self.objects.insert(list, Kind::List);
                self.list = Some(list);
            }
            DEVICE => {
                let device = self.bind(name, interface, version.min(DEVICE_VERSION));
                self.arrive(device, Some(name));
            }
            ORDER => {
                let order = self.bind(name, interface, 1);
                self.objects.insert(order, Kind::Order);
            }
            _ => {}
        }
    }

    fn bind(&mut self, name: u32, interface: &str, version: u32) -> u32 {
        let id = self.wire.allocate();
        let args = Args::default()
            .u32(name)
            .string(interface)
            .u32(version)
            .u32(id);
        // A connection that is gone says so at the next read.
        let _ = self.wire.send(self.registry, op::BIND, &args);
        id
    }

    fn arrive(&mut self, device: u32, global: Option<u32>) {
        self.objects.insert(device, Kind::Output);
        self.outputs.insert(
            device,
            Output {
                global,
                ..Output::default()
            },
        );
    }

    fn leave(&mut self, device: u32) {
        self.outputs.remove(&device);
        self.objects
            .retain(|object, kind| *object != device && *kind != Kind::Mode(device));
        self.changed = true;
    }
}

impl AsFd for KWin {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.wire.as_fd()
    }
}

impl Output {
    /// Take in what KWin says of it; answers the object of a new mode.
    fn take(&mut self, opcode: u16, mut args: Reader<'_>) -> Option<Option<u32>> {
        match opcode {
            op::GEOMETRY => {
                self.position = (args.i32()?, args.i32()?);
                // Its size in millimetres, its subpixels, and its maker.
                let _ = (args.i32()?, args.i32()?, args.i32()?, args.string()?);
                self.shown = args.string()?;
                self.orientation = Orientation::from_raw(args.u32()?);
            }
            op::CURRENT_MODE => self.current = Some(args.u32()?),
            op::MODE => {
                let mode = args.u32()?;
                self.modes.insert(mode, (Mode::default(), 0));
                return Some(Some(mode));
            }
            op::DONE => self.whole = !self.name.is_empty(),
            op::SCALE => self.scale = args.fixed()?,
            op::ENABLED => self.enabled = args.i32()? != 0,
            op::CAPABILITIES => self.capabilities = args.u32()?,
            op::NAME => self.name = args.string()?,
            _ => {}
        }
        Some(None)
    }
}

/// What KWin calls a virtual display of this name.
pub fn output_name(name: &str) -> String {
    format!("Virtual-{name}")
}

/// The sockets a compositor of this user's session may be at.
fn sockets() -> Vec<PathBuf> {
    let folder = folders::runtime();
    if let Some(named) = std::env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty()) {
        let named = PathBuf::from(named);
        return match folder {
            Some(folder) if named.is_relative() => vec![folder.join(named)],
            _ => vec![named],
        };
    }
    let mut found: Vec<PathBuf> = folder
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("wayland-")
                .is_some_and(|number| number.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, Plasma, mode};

    #[test]
    fn lists_the_outputs_of_every_version() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            fake.plug("DP-2");
            fake.change("DP-2", |output| {
                (output.transform, output.scale) = (1, 1.25);
            });
            let kwin = fake.connect();
            let names: Vec<_> = kwin.outputs().map(|o| o.name.as_str()).collect();
            assert_eq!(names, ["DP-1", "DP-2"], "{plasma:?}");
            assert_eq!(kwin.primary(), Some("DP-1"));
            let monitor = kwin.output("DP-1").unwrap();
            assert_eq!(monitor.shown, "Some Monitor");
            assert_eq!(monitor.mode(), Some(mode(2560, 1440, 120)), "119.998 Hz");
            assert_eq!(monitor.modes().count(), 2);
            assert!(monitor.enabled && !monitor.takes_modes());
            let turned = kwin.output("DP-2").unwrap();
            assert_eq!(turned.orientation, Orientation::Portrait);
            assert_eq!((turned.scale, turned.position), (1.25, (2560, 0)));
        }
    }

    #[test]
    fn follows_monitors_as_they_come_and_go() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let mut kwin = fake.connect();
            kwin.take_changed();
            assert!(!kwin.take_changed());
            fake.plug("HDMI-A-1");
            kwin.until(|kwin| kwin.output("HDMI-A-1").is_some())
                .unwrap();
            assert!(kwin.take_changed());
            fake.unplug("DP-1");
            kwin.until(|kwin| kwin.output("DP-1").is_none()).unwrap();
            assert!(kwin.take_changed());
            kwin.until(|kwin| kwin.primary() == Some("HDMI-A-1"))
                .unwrap();
        }
    }

    #[test]
    fn adds_a_display_and_removes_it() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            let mut kwin = fake.connect();
            let stream = kwin.add("One", "The first", (1600, 900)).unwrap();
            let output = kwin.output("Virtual-One").unwrap();
            assert_eq!(output.shown, "The first");
            assert_eq!(output.mode(), Some(mode(1600, 900, 60)));
            assert_eq!(output.takes_modes(), plasma.takes_modes());
            let twice = kwin.add("One", "Again", (800, 600));
            assert!(matches!(twice, Err(Fault::Refused(_))), "{twice:?}");
            assert!(fake.output("Virtual-One").is_some());
            kwin.remove("One", stream).unwrap();
            assert!(kwin.output("Virtual-One").is_none());
            assert!(fake.output("Virtual-One").is_none());
        }
    }

    #[test]
    fn sets_modes_exactly_where_kwin_takes_them() {
        for plasma in Plasma::ALL.into_iter().filter(|p| p.takes_modes()) {
            let fake = Fake::new(plasma);
            let mut kwin = fake.connect();
            kwin.add("One", "One", (1920, 1080)).unwrap();
            let phone = mode(1284, 2778, 120);
            let refused = kwin.set_mode("Virtual-One", phone);
            assert!(matches!(refused, Err(Fault::Refused(_))), "not offered yet");
            kwin.offer("Virtual-One", &[phone, mode(1280, 720, 60)])
                .unwrap();
            kwin.set_mode("Virtual-One", phone).unwrap();
            assert_eq!(kwin.output("Virtual-One").unwrap().mode(), Some(phone));
            let output = fake.output("Virtual-One").unwrap();
            assert_eq!(output.modes[output.current], ((1284, 2778), 120_000, true));
            // Its first mode, and the two.
            assert_eq!(kwin.output("Virtual-One").unwrap().modes().count(), 3);
            // Another list drops what it doesn't have, but the one in use.
            kwin.offer("Virtual-One", &[mode(3840, 2160, 60)]).unwrap();
            let output = kwin.output("Virtual-One").unwrap();
            assert_eq!(output.modes().count(), 3);
            assert_eq!(output.mode(), Some(phone));
        }
    }

    #[test]
    fn turns_a_display_and_makes_it_the_primary_one() {
        for plasma in Plasma::ALL {
            let fake = Fake::new(plasma);
            fake.plug("DP-2");
            let mut kwin = fake.connect();
            kwin.add("One", "One", (1920, 1080)).unwrap();
            kwin.turn("Virtual-One", Orientation::Portrait).unwrap();
            let one = kwin.output("Virtual-One").unwrap();
            assert_eq!(one.orientation, Orientation::Portrait);
            assert_eq!(fake.output("Virtual-One").unwrap().transform, 1);

            kwin.make_primary("Virtual-One").unwrap();
            assert_eq!(kwin.order, ["Virtual-One", "DP-1", "DP-2"], "{plasma:?}");
            kwin.make_primary("DP-2").unwrap();
            assert_eq!(kwin.order, ["DP-2", "Virtual-One", "DP-1"]);
            assert!(kwin.make_primary("DP-3").is_err());
        }
    }

    #[test]
    fn says_what_kwin_refuses() {
        let fake = Fake::new(Plasma::V6_3);
        fake.state().permitted = false;
        let mut kwin = fake.connect();
        assert!(!kwin.may_add());
        assert!(matches!(
            kwin.add("One", "One", (800, 600)),
            Err(Fault::Refused(_))
        ));

        fake.state().permitted = true;
        let mut kwin = fake.connect();
        assert!(kwin.may_add());
        fake.state().fails = Some("OpenGL compositing is required".into());
        assert_eq!(
            kwin.add("One", "One", (800, 600)),
            Err(Fault::Refused("OpenGL compositing is required".into()))
        );
        // KWin had made the output all the same: it's gone too.
        kwin.settle().unwrap();
        assert!(fake.output("Virtual-One").is_none());
        kwin.add("One", "One", (800, 600)).unwrap();
    }

    #[test]
    fn hears_when_kwin_is_gone() {
        let fake = Fake::new(Plasma::V6_8);
        let mut kwin = fake.connect();
        kwin.add("One", "One", (800, 600)).unwrap();
        fake.hang_up();
        let after = Instant::now() + ANSWER;
        while kwin.read().is_ok() {
            assert!(Instant::now() < after, "it never heard");
        }
        assert!(matches!(kwin.settle(), Err(Fault::Lost(_))));
    }

    #[test]
    fn a_display_goes_with_its_connection() {
        let fake = Fake::new(Plasma::V6_3);
        let mut watcher = fake.connect();
        let mut holder = fake.connect();
        holder.add("One", "One", (800, 600)).unwrap();
        watcher
            .until(|kwin| kwin.output("Virtual-One").is_some())
            .unwrap();
        drop(holder);
        watcher
            .until(|kwin| kwin.output("Virtual-One").is_none())
            .unwrap();
    }
}

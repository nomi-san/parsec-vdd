//! What Mutter says of its monitors, and what it's told of them.

use vdd_core::Mode;
use vdd_session::bus::{In, Out, Value};

use crate::mutter::Lease;

/// The monitors there are, and the areas of the desktop they show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct State {
    /// Mutter counts its changes, and takes one only from who knows the last.
    pub(crate) serial: u32,
    pub monitors: Vec<Monitor>,
    pub areas: Vec<Area>,
    /// Whether an area of scale 2 takes half its pixels of the desktop.
    pub(crate) scaled: bool,
    /// The same as Mutter says it, where it may be said back.
    pub(crate) layout_mode: Option<u32>,
}

/// A monitor, on or off, be it a virtual one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Monitor {
    /// What it's connected to, such as `DP-1`, or `Meta-0` for a virtual one.
    pub connector: String,
    pub vendor: String,
    pub product: String,
    pub serial: String,
    pub modes: Vec<Timing>,
    /// Set aside for a program of its own, as a headset is.
    pub leased: bool,
}

/// A mode of a monitor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timing {
    /// Mutter's name for it.
    pub id: String,
    pub width: u32,
    pub height: u32,
    /// In Hz.
    pub rate: f64,
    /// The scales an area may have in it.
    pub scales: Vec<f64>,
}

/// A part of the desktop, and the monitors that show it: more than one where
/// they show the same.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub scale: f64,
    /// How far it's turned, in quarters; from 4 on it's mirrored too.
    pub transform: u32,
    pub primary: bool,
    pub monitors: Vec<Shown>,
}

/// How a monitor shows its area.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub connector: String,
    /// The mode, by Mutter's name for it.
    pub mode: String,
    pub settings: Settings,
}

/// What else a person set for a monitor, such as HDR. Mutter takes back what
/// isn't said with every change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    pub underscanning: Option<bool>,
    pub color_mode: Option<u32>,
    pub rgb_range: Option<u32>,
}

impl Timing {
    pub fn mode(&self) -> Mode {
        Mode {
            width: self.width,
            height: self.height,
            hz: self.rate.round() as u32,
        }
    }
}

impl Monitor {
    /// Whether it's the same one: virtual ones come after each other at one
    /// connector.
    pub(crate) fn is(&self, other: &Self) -> bool {
        self.connector == other.connector && self.serial == other.serial
    }
}

impl Area {
    /// The monitor it goes by, where more than one show it.
    pub fn first(&self) -> Option<&str> {
        self.monitors.first().map(|one| one.connector.as_str())
    }

    pub fn shows(&self, connector: &str) -> bool {
        self.monitors.iter().any(|one| one.connector == connector)
    }
}

impl State {
    /// Whether this virtual monitor is listed.
    pub(crate) fn has(&self, lease: &Lease) -> bool {
        self.monitor(&lease.connector)
            .is_some_and(|one| one.serial == lease.serial)
    }

    pub fn monitor(&self, connector: &str) -> Option<&Monitor> {
        self.monitors.iter().find(|one| one.connector == connector)
    }

    /// The area a monitor shows, while it's on.
    pub fn area(&self, connector: &str) -> Option<&Area> {
        self.areas.iter().find(|area| area.shows(connector))
    }

    /// The mode a monitor shows its area in.
    pub fn timing(&self, shown: &Shown) -> Option<&Timing> {
        let modes = &self.monitor(&shown.connector)?.modes;
        modes.iter().find(|timing| timing.id == shown.mode)
    }

    /// Whether the monitors are arranged as `areas` say, whatever their order.
    pub fn is_arranged(&self, areas: &[Area]) -> bool {
        self.areas.len() == areas.len() && areas.iter().all(|area| self.areas.contains(area))
    }

    /// Read what `GetCurrentState` answers.
    pub fn read(body: &[u8]) -> Option<Self> {
        let mut read = In::new(body);
        let serial = read.u32()?;
        let read_monitors = read.array("(", monitor)?;
        let current = |connector: String| {
            let of = |one: &&(Monitor, Shown)| one.0.connector == connector;
            read_monitors.iter().find(of).map(|one| one.1.clone())
        };
        let areas = read.array("(", |read| {
            let mut area = Area {
                x: read.structure().i32()?,
                y: read.i32()?,
                scale: read.f64()?,
                transform: read.u32()?,
                primary: read.bool()?,
                monitors: Vec::new(),
            };
            let connectors = read.array("(", |read| spec(read).map(|[connector, ..]| connector))?;
            area.monitors = connectors.into_iter().filter_map(current).collect();
            read.dictionary();
            Some(area)
        })?;
        let mut state = Self {
            serial,
            areas,
            scaled: true,
            ..Self::default()
        };
        let mut changeable = false;
        for (key, value) in read.dictionary() {
            match (key, value) {
                ("layout-mode", Value::U32(mode)) => {
                    state.scaled = mode == SCALED;
                    state.layout_mode = Some(mode);
                }
                ("supports-changing-layout-mode", Value::Bool(yes)) => changeable = yes,
                _ => {}
            }
        }
        state.layout_mode = state.layout_mode.filter(|_| changeable);
        state.monitors = read_monitors.into_iter().map(|one| one.0).collect();
        Some(state)
    }

    /// What `ApplyMonitorsConfig` takes to show `areas`.
    pub fn write(&self, areas: &[Area]) -> Out {
        let mut body = Out::default();
        body.u32(self.serial).u32(TEMPORARY);
        // The primary one first: in another order Mutter makes its areas anew,
        // and forgets that another was it.
        let (first, rest): (Vec<_>, Vec<_>) = areas.iter().partition(|area| area.primary);
        body.array("(iiduba(ssa{sv}))", |out| {
            for area in first.into_iter().chain(rest) {
                out.structure(|out| {
                    out.i32(area.x).i32(area.y).f64(area.scale);
                    out.u32(area.transform).bool(area.primary);
                    out.array("(ssa{sv})", |out| {
                        for shown in &area.monitors {
                            out.structure(|out| {
                                out.string(&shown.connector).string(&shown.mode);
                                out.array("{sv}", |out| shown.settings.write(out));
                            });
                        }
                    });
                });
            }
        });
        let leased: Vec<_> = self.monitors.iter().filter(|one| one.leased).collect();
        body.array("{sv}", |out| {
            if let Some(mode) = self.layout_mode {
                out.entry(|out| {
                    out.string("layout-mode").value(Value::U32(mode));
                });
            }
            if !leased.is_empty() {
                out.entry(|out| {
                    out.string("monitors-for-lease").variant("a(ssss)", |out| {
                        out.array("(ssss)", |out| {
                            for one in leased {
                                out.structure(|out| {
                                    out.string(&one.connector).string(&one.vendor);
                                    out.string(&one.product).string(&one.serial);
                                });
                            }
                        });
                    });
                });
            }
        });
        body
    }
}

/// The layout mode in which an area takes its scaled size.
const SCALED: u32 = 1;
/// How a change is made: until the next one, asking nobody and storing
/// nothing. A stored one has GNOME ask whether to keep it.
const TEMPORARY: u32 = 1;

impl Settings {
    fn write(self, out: &mut Out) {
        let mut entry = |name: &str, value| {
            out.entry(|out| {
                out.string(name).value(value);
            });
        };
        if let Some(on) = self.underscanning {
            entry("underscanning", Value::Bool(on));
        }
        if let Some(mode) = self.color_mode {
            entry("color-mode", Value::U32(mode));
        }
        if let Some(range) = self.rgb_range {
            entry("rgb-range", Value::U32(range));
        }
    }
}

/// A monitor's connector, vendor, product and serial number.
fn spec(read: &mut In<'_>) -> Option<[String; 4]> {
    read.structure();
    let mut next = || read.string().map(str::to_string);
    Some([next()?, next()?, next()?, next()?])
}

/// A monitor, and how it shows its area, where it's on.
fn monitor(read: &mut In<'_>) -> Option<(Monitor, Shown)> {
    let [connector, vendor, product, serial] = spec(read.structure())?;
    let mut shown = Shown {
        connector: connector.clone(),
        ..Shown::default()
    };
    let modes = read.array("(", |read| {
        let id = read.structure().string()?.to_string();
        let (width, height) = (read.i32()?, read.i32()?);
        let (rate, _preferred_scale) = (read.f64()?, read.f64()?);
        let scales = read.array("d", In::f64)?;
        if read
            .dictionary()
            .contains(&("is-current", Value::Bool(true)))
        {
            shown.mode.clone_from(&id);
        }
        Some(Timing {
            id,
            width: width.cast_unsigned(),
            height: height.cast_unsigned(),
            rate,
            scales,
        })
    })?;
    let mut leased = false;
    for (key, value) in read.dictionary() {
        match (key, value) {
            ("is-underscanning", Value::Bool(on)) => shown.settings.underscanning = Some(on),
            ("color-mode", Value::U32(mode)) => shown.settings.color_mode = Some(mode),
            ("rgb-range", Value::U32(range)) => shown.settings.rgb_range = Some(range),
            ("is-for-lease", Value::Bool(yes)) => leased = yes,
            _ => {}
        }
    }
    let monitor = Monitor {
        connector,
        vendor,
        product,
        serial,
        modes,
        leased,
    };
    Some((monitor, shown))
}

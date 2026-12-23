//! Where the monitors were, by which of them were there. GNOME remembers that
//! for monitors it knows again, and never knows a virtual one again: with one
//! of ours among them it lays all of them out anew whenever any comes or goes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::io;
use std::path::Path;

use vdd_core::settings::write_aside;
use vdd_core::{Mode, ModeChange};
use vdd_mutter::{Area, Lease, Monitor, Place, Settings, Shown, State};

const FILE: &str = "layouts.conf";
/// How many sets of monitors are remembered.
const MANY: usize = 32;

/// A monitor as it's known again.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Who {
    Ours(u32),
    /// By its connector, maker, model and serial number, as GNOME knows it.
    Other([String; 4]),
}

/// How a monitor showed its area.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    who: Who,
    /// By Mutter's name for it.
    mode: String,
    settings: Settings,
}

/// An area, and the monitors that showed it.
#[derive(Debug, Clone, PartialEq)]
struct Spot {
    place: Place,
    scale: f64,
    transform: u32,
    primary: bool,
    seen: Vec<Seen>,
}

/// A set of monitors, and how they were arranged.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    spots: Vec<Spot>,
    off: Vec<Who>,
}

impl Layout {
    /// How the monitors are now, `leases` being ours.
    pub fn of(state: &State, leases: &BTreeMap<u32, Lease>) -> Self {
        let who = |monitor: &Monitor| {
            let mut ours = leases.iter();
            match ours.find(|(_, lease)| lease.connector == monitor.connector) {
                Some((number, _)) => Who::Ours(*number),
                None => Who::Other([
                    monitor.connector.clone(),
                    monitor.vendor.clone(),
                    monitor.product.clone(),
                    monitor.serial.clone(),
                ]),
            }
        };
        let seen = |shown: &Shown| {
            Some(Seen {
                who: who(state.monitor(&shown.connector)?),
                mode: shown.mode.clone(),
                settings: shown.settings,
            })
        };
        let spots = state.areas.iter().map(|area| Spot {
            place: state.place(area),
            scale: area.scale,
            transform: area.transform,
            primary: area.primary,
            seen: area.monitors.iter().filter_map(seen).collect(),
        });
        let off = state.monitors.iter().filter(|one| {
            // A headset is no part of the desktop.
            !one.leased && state.area(&one.connector).is_none()
        });
        Self {
            spots: spots.collect(),
            off: off.map(who).collect(),
        }
    }

    /// Whether both are of the same monitors.
    pub fn is_of_the_same(&self, other: &Self) -> bool {
        self.set() == other.set()
    }

    /// Whether any of them is ours: GNOME knows the others by itself.
    pub fn has_ours(&self) -> bool {
        self.set().iter().any(|who| matches!(who, Who::Ours(_)))
    }

    /// Leave display `number` of ours out, which another comes in the place of.
    pub fn forget(&mut self, number: u32) {
        let is = |who: &Who| *who == Who::Ours(number);
        self.off.retain(|who| !is(who));
        for spot in &mut self.spots {
            spot.seen.retain(|seen| !is(&seen.who));
        }
        self.spots.retain(|spot| !spot.seen.is_empty());
    }

    fn set(&self) -> BTreeSet<&Who> {
        let on = self.spots.iter().flat_map(|spot| &spot.seen);
        on.map(|seen| &seen.who).chain(&self.off).collect()
    }

    fn find(&self, who: &Who) -> Option<(&Spot, &Seen)> {
        self.spots.iter().find_map(|spot| {
            let seen = spot.seen.iter().find(|seen| seen.who == *who)?;
            Some((spot, seen))
        })
    }
}

/// The layouts there were, one for each set of monitors, the latest first.
#[derive(Debug, Default)]
pub struct Layouts(Vec<Layout>);

impl Layouts {
    /// Those kept in `folder`.
    pub fn read(folder: &Path) -> Self {
        let text = std::fs::read_to_string(folder.join(FILE));
        Self(text.map(|text| parse(&text)).unwrap_or_default())
    }

    /// Keep them in `folder`, which is made where it's missing.
    pub fn write(&self, folder: &Path) -> io::Result<()> {
        std::fs::create_dir_all(folder)?;
        write_aside(folder, &folder.join(FILE), &format(&self.0))
    }

    /// Remember how its monitors are arranged: whether that is any news.
    pub fn remember(&mut self, layout: &Layout) -> bool {
        if !layout.has_ours() || self.0.first() == Some(layout) {
            return false;
        }
        self.0.retain(|other| !other.is_of_the_same(layout));
        self.0.insert(0, layout.clone());
        self.0.truncate(MANY);
        true
    }

    /// The mode display `number` of ours had the last time.
    pub fn mode_of(&self, number: u32) -> Option<Mode> {
        let (_, seen) = self.last(&Who::Ours(number))?;
        let (size, rate) = seen.mode.split_once('@')?;
        let (width, height) = ModeChange::parse(size)?.size?;
        let hz = rate.parse::<f64>().ok()?.round() as u32;
        Some(Mode { width, height, hz })
    }

    fn last(&self, who: &Who) -> Option<(&Spot, &Seen)> {
        self.0.iter().find_map(|layout| layout.find(who))
    }

    /// Where the monitors of `state` go, now that some came or went. Each is
    /// as it was right before, one that came as it was the last time. They get
    /// the places they had when the same ones were there, else those they had
    /// right before.
    pub fn arrange(
        &self,
        state: &State,
        leases: &BTreeMap<u32, Lease>,
        before: &Layout,
    ) -> Vec<Area> {
        let now = Layout::of(state, leases);
        let here = now.set();
        let same = self.0.iter().find(|layout| layout.set() == here);
        let base = same.unwrap_or(before);
        let connector = |who: &Who| match who {
            Who::Ours(number) => leases.get(number).map(|lease| lease.connector.clone()),
            Who::Other([connector, ..]) => Some(connector.clone()),
        };
        // How one is to be: its area's scale and turn, and how it shows that.
        let habit = |who: &Who| {
            let right_before = before.find(who);
            let known = right_before.or_else(|| self.last(who));
            let is_now = now.find(who);
            let (spot, seen) = known.or(is_now)?;
            let connector = connector(who)?;
            let modes = &state.monitor(&connector)?.modes;
            // One of ours that is new was given the mode it's to have.
            let new = matches!(who, Who::Ours(_)) && right_before.is_none();
            let mut wanted = [(!new).then_some(seen), is_now.map(|(_, seen)| seen)]
                .into_iter()
                .flatten();
            let has = |seen: &&Seen| modes.iter().any(|timing| timing.id == seen.mode);
            let mode = wanted.find(has).map(|seen| seen.mode.clone());
            let shown = Shown {
                connector,
                mode: mode.or_else(|| modes.first().map(|timing| timing.id.clone()))?,
                settings: seen.settings,
            };
            Some((spot.scale, spot.transform, shown))
        };
        let area = |who: &mut dyn Iterator<Item = &Who>, primary: bool| {
            let mut all: Vec<_> = who.filter_map(habit).collect();
            let (scale, transform, _) = *all.first()?;
            Some(Area {
                scale,
                transform,
                primary,
                monitors: all.drain(..).map(|(.., shown)| shown).collect(),
                ..Area::default()
            })
        };
        let had = base.spots.iter().map(|spot| {
            let mut left = spot.seen.iter().map(|seen| &seen.who);
            let mut left = left.by_ref().filter(|who| here.contains(who));
            (spot.place, area(&mut left, spot.primary))
        });
        let mut had: Vec<_> = had.collect();
        let known = base.set();
        // One that a person turned off the last time stays so.
        let is_off = |who: &&&Who| {
            let layout = self.0.iter().find(|layout| layout.set().contains(*who));
            layout.is_some_and(|layout| layout.off.contains(who))
        };
        let new = here
            .iter()
            .filter(|who| !known.contains(*who) && !is_off(who));
        let new: Vec<_> = new
            .filter_map(|who| area(&mut std::iter::once(*who), false))
            .collect();
        // The primary one is gone: GNOME's choice, but not one of ours where
        // there is another.
        if !had.iter().flat_map(|(_, area)| area).any(|one| one.primary) {
            let is_ours = |area: &Area| {
                let mut ours = leases.values();
                ours.any(|lease| area.shows(&lease.connector))
            };
            let chosen = state.areas.iter().find(|area| area.primary);
            let chosen = chosen.and_then(Area::first).unwrap_or_default().to_string();
            let mut left = had.iter_mut().flat_map(|(_, area)| area);
            let best = left
                .by_ref()
                .filter(|area| !is_ours(area))
                .max_by_key(|area| area.shows(&chosen));
            if let Some(best) = best {
                best.primary = true;
            }
        }
        state.arrange(had, new)
    }

    /// The areas of `state`, and one more for display `number` of ours, which
    /// is off: as it was the last time it was on, to the right of all.
    pub fn turned_on(&self, state: &State, number: u32, connector: &str) -> Vec<Area> {
        let modes = state.monitor(connector).map(|monitor| &monitor.modes[..]);
        let first = modes.and_then(|modes| modes.first());
        let area = Area {
            scale: 1.0,
            monitors: vec![Shown {
                connector: connector.into(),
                mode: first.map(|timing| timing.id.clone()).unwrap_or_default(),
                ..Shown::default()
            }],
            ..Area::default()
        };
        let area = match self.last(&Who::Ours(number)) {
            Some((spot, _)) => Area {
                scale: spot.scale,
                transform: spot.transform,
                ..area
            },
            None => area,
        };
        let had = state.areas.iter();
        let had = had.map(|area| (state.place(area), Some(area.clone())));
        state.arrange(had.collect(), vec![area])
    }
}

const HEAD: &str = "\
# Where the monitors were while virtual displays of ParsecDisplay's were among
# them, which GNOME does not remember. ParsecDisplay writes this by itself.
";
/// What begins a layout.
const LAYOUT: &str = "[layout]";
/// In place of a place: the monitor was off, or showed the same as the one
/// before.
const OFF: &str = "off";
const SAME: &str = "same";

/// A line for each monitor: its place, how it showed that, and which it was.
/// `0,0 2560x1440 scale 1 turn 0 primary | 2560x1440@143.998 color 1 | DP-1 |
/// DEL | U2720Q | ABC` or `2560,0 1920x1080 scale 1 turn 0 | 1920x1080@60.000 |
/// 1`.
fn format(layouts: &[Layout]) -> String {
    let mut text = String::from(HEAD);
    let who = |who: &Who| match who {
        Who::Ours(number) => number.to_string(),
        Who::Other(names) => names.join(" | "),
    };
    for layout in layouts {
        let _ = writeln!(text, "\n{LAYOUT}");
        for spot in &layout.spots {
            let Place {
                x,
                y,
                width,
                height,
            } = spot.place;
            let (scale, turn) = (spot.scale, spot.transform);
            let mut place = format!("{x},{y} {width}x{height} scale {scale} turn {turn}");
            if spot.primary {
                place += " primary";
            }
            for seen in &spot.seen {
                let _ = write!(text, "{place} | {}", seen.mode);
                let settings = seen.settings;
                if let Some(on) = settings.underscanning {
                    let _ = write!(text, " underscanning {}", u32::from(on));
                }
                if let Some(mode) = settings.color_mode {
                    let _ = write!(text, " color {mode}");
                }
                if let Some(range) = settings.rgb_range {
                    let _ = write!(text, " range {range}");
                }
                let _ = writeln!(text, " | {}", who(&seen.who));
                place = SAME.into();
            }
        }
        for one in &layout.off {
            let _ = writeln!(text, "{OFF} | {}", who(one));
        }
    }
    text
}

/// What can't be read is passed over.
fn parse(text: &str) -> Vec<Layout> {
    let mut layouts: Vec<Layout> = Vec::new();
    for line in text.lines().map(str::trim) {
        if line == LAYOUT {
            layouts.push(Layout::default());
        } else if !line.starts_with('#')
            && let Some(layout) = layouts.last_mut()
        {
            let _ = parse_line(line, layout);
        }
    }
    layouts.retain(Layout::has_ours);
    layouts
}

fn parse_line(line: &str, layout: &mut Layout) -> Option<()> {
    let (place, rest) = line.split_once('|')?;
    let place = place.trim();
    if place == OFF {
        layout.off.push(parse_who(rest)?);
        return Some(());
    }
    let (how, who) = rest.split_once('|')?;
    let mut words = how.split_whitespace();
    let mut seen = Seen {
        who: parse_who(who)?,
        mode: words.next()?.into(),
        settings: Settings::default(),
    };
    while let (Some(key), Some(value)) = (words.next(), words.next()) {
        let value: u32 = value.parse().ok()?;
        match key {
            "underscanning" => seen.settings.underscanning = Some(value != 0),
            "color" => seen.settings.color_mode = Some(value),
            "range" => seen.settings.rgb_range = Some(value),
            _ => return None,
        }
    }
    if place == SAME {
        layout.spots.last_mut()?.seen.push(seen);
        return Some(());
    }
    let words: Vec<_> = place.split_whitespace().collect();
    let [at, size, "scale", scale, "turn", turn, rest @ ..] = &words[..] else {
        return None;
    };
    let pair = |text: &str, by: char| {
        let (a, b) = text.split_once(by)?;
        Some((a.parse().ok()?, b.parse().ok()?))
    };
    let ((x, y), (width, height)) = (pair(at, ',')?, pair(size, 'x')?);
    layout.spots.push(Spot {
        place: Place {
            x,
            y,
            width,
            height,
        },
        scale: scale.parse().ok()?,
        transform: turn.parse().ok()?,
        primary: *rest == ["primary"],
        seen: vec![seen],
    });
    Some(())
}

fn parse_who(text: &str) -> Option<Who> {
    let names: Vec<_> = text
        .split('|')
        .map(|name| name.trim().to_string())
        .collect();
    match <[String; 4]>::try_from(names) {
        Ok(names) => Some(Who::Other(names)),
        Err(names) if names.len() == 1 => names[0].parse().ok().map(Who::Ours),
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes() {
        let other =
            |connector: &str| Who::Other([connector, "DEL", "U 27", ""].map(str::to_string));
        let seen = |who: Who, mode: &str| Seen {
            who,
            mode: mode.into(),
            settings: Settings::default(),
        };
        let spot = |x, seen| Spot {
            place: Place {
                x,
                y: 0,
                width: 1536,
                height: 864,
            },
            scale: 1.25,
            transform: 0,
            primary: x == 0,
            seen,
        };
        let hdr = Settings {
            underscanning: Some(false),
            color_mode: Some(1),
            rgb_range: Some(2),
        };
        let main = Seen {
            settings: hdr,
            ..seen(other("DP-1"), "1920x1080@143.998+vrr")
        };
        let mirror = seen(other("HDMI-1"), "1920x1080@60.000");
        let ours = seen(Who::Ours(2), "1920x1080@120.000");
        let layouts = vec![
            Layout {
                spots: vec![
                    spot(0, vec![main.clone(), mirror]),
                    spot(1536, vec![ours.clone()]),
                ],
                off: vec![other("eDP-1"), Who::Ours(3)],
            },
            Layout {
                spots: vec![spot(0, vec![ours])],
                off: Vec::new(),
            },
        ];
        let text = format(&layouts);
        assert_eq!(parse(&text), layouts, "{text}");
        assert!(text.contains(
            "\n0,0 1536x864 scale 1.25 turn 0 primary | 1920x1080@143.998+vrr underscanning 0 \
             color 1 range 2 | DP-1 | DEL | U 27 | \nsame | 1920x1080@60.000 | HDMI-1 | "
        ));
        // One line that is odd is no reason to forget the rest.
        let odd = text.replace("eDP-1 | DEL", "eDP-1");
        assert_eq!(parse(&odd)[0].off, [Who::Ours(3)]);
        assert_eq!(parse(&odd)[1], layouts[1]);
        assert_eq!(parse("[layout]\n1,2 | x\nnonsense"), []);
    }

    #[test]
    fn remembers_each_set_once_and_the_latest_first() {
        let layout = |number, x| Layout {
            spots: vec![Spot {
                place: Place {
                    x,
                    ..Place::default()
                },
                scale: 1.0,
                transform: 0,
                primary: true,
                seen: vec![Seen {
                    who: Who::Ours(number),
                    mode: format!("{}x720@119.880", 1280 + x),
                    settings: Settings::default(),
                }],
            }],
            off: Vec::new(),
        };
        let mut layouts = Layouts::default();
        assert!(layouts.remember(&layout(1, 0)));
        assert!(!layouts.remember(&layout(1, 0)), "no news");
        assert!(layouts.remember(&layout(2, 0)));
        assert!(layouts.remember(&layout(1, 5)));
        assert_eq!(layouts.0, [layout(1, 5), layout(2, 0)]);
        let mode = Mode {
            width: 1285,
            height: 720,
            hz: 120,
        };
        assert_eq!(layouts.mode_of(1), Some(mode));
        assert_eq!(layouts.mode_of(3), None);
        // GNOME knows by itself what none of ours is in.
        assert!(!layouts.remember(&Layout::default()));
        for number in 1..=40 {
            layouts.remember(&layout(number, 0));
        }
        assert_eq!(layouts.0.len(), MANY);
    }
}

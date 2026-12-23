//! Where areas go when some of them come, go or change their size: beside the
//! others as they were. Mutter takes no gap between them, and no overlap.

use crate::state::{Area, State};

/// Where an area is on the desktop, and how large it is there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Place {
    fn right(self) -> i32 {
        self.x + self.width
    }

    fn bottom(self) -> i32 {
        self.y + self.height
    }

    /// How far two reach into each other, across and down: below zero where
    /// there is a gap.
    fn shares(self, other: Self) -> (i32, i32) {
        (
            self.right().min(other.right()) - self.x.max(other.x),
            self.bottom().min(other.bottom()) - self.y.max(other.y),
        )
    }

    fn overlaps(self, other: Self) -> bool {
        let (across, down) = self.shares(other);
        across > 0 && down > 0
    }

    /// Whether they have a part of an edge in common: a corner is none.
    fn touches(self, other: Self) -> bool {
        let (across, down) = self.shares(other);
        (across == 0 && down > 0) || (down == 0 && across > 0)
    }
}

impl State {
    /// Where an area is.
    pub fn place(&self, area: &Area) -> Place {
        let (width, height) = self.size(area);
        Place {
            x: area.x,
            y: area.y,
            width,
            height,
        }
    }

    fn size(&self, area: &Area) -> (i32, i32) {
        let timing = area.monitors.first().and_then(|one| self.timing(one));
        let (width, height) = timing.map_or((0, 0), |timing| (timing.width, timing.height));
        let scale = if self.scaled { area.scale } else { 1.0 };
        let scaled = |pixels: u32| (f64::from(pixels) / scale).round() as i32;
        if area.transform % 2 == 1 {
            (scaled(height), scaled(width))
        } else {
            (scaled(width), scaled(height))
        }
    }

    /// The areas with that of `connector` as `change` makes it, and the others
    /// beside it as they were. None where it's off, or gone.
    pub fn changed(&self, connector: &str, change: impl FnOnce(&mut Area)) -> Option<Vec<Area>> {
        let at = self.areas.iter().position(|area| area.shows(connector))?;
        let had = |area: &Area| (self.place(area), Some(area.clone()));
        let mut areas: Vec<_> = self.areas.iter().map(had).collect();
        change(areas[at].1.as_mut()?);
        Some(self.arrange(areas, Vec::new()))
    }

    /// Give every area its place. Those in `had` come with the one they had,
    /// or none any more, and keep to it as far as the sizes allow; those in
    /// `new` go to the right of all.
    pub fn arrange(&self, had: Vec<(Place, Option<Area>)>, new: Vec<Area>) -> Vec<Area> {
        let size = |area: &Option<Area>| {
            let area = area.as_ref().map(|area| self.scaled_as_it_can(area));
            area.map_or((0, 0), |area| self.size(&area))
        };
        let sizes: Vec<_> = had.iter().map(|(_, area)| size(area)).collect();
        let across = |was: &Place| (was.x, was.right());
        let down = |was: &Place| (was.y, was.bottom());
        let was: Vec<_> = had.iter().map(|(was, _)| *was).collect();
        let columns = along(&was, across, down, |at| sizes[at].0);
        let rows = along(&was, down, across, |at| sizes[at].1);
        let mut placed: Vec<(Place, Place, Area)> = Vec::new();
        for (at, (was, area)) in had.into_iter().enumerate() {
            let now = Place {
                x: columns[at],
                y: rows[at],
                width: sizes[at].0,
                height: sizes[at].1,
            };
            placed.extend(area.map(|area| (was, now, area)));
        }
        let places = |placed: &[(Place, Place, Area)]| -> Vec<Place> {
            placed.iter().map(|(_, now, _)| *now).collect()
        };
        if !fit(&places(&placed)) {
            // Side by side then, in their order.
            placed.sort_by_key(|(was, ..)| (was.x, was.y));
            let mut x = 0;
            for (_, now, _) in &mut placed {
                (now.x, now.y) = (x, 0);
                x = now.right();
            }
        }
        for area in new {
            let last = places(&placed)
                .into_iter()
                .max_by_key(|place| place.right());
            let (width, height) = size(&Some(area.clone()));
            let now = Place {
                x: last.map_or(0, Place::right),
                y: last.map_or(0, |last| last.y),
                width,
                height,
            };
            placed.push((now, now, area));
        }
        let left = placed.iter().map(|(_, now, _)| now.x).min();
        let top = placed.iter().map(|(_, now, _)| now.y).min();
        let (left, top) = (left.unwrap_or_default(), top.unwrap_or_default());
        let primary = placed.iter().position(|(.., area)| area.primary);
        let areas = placed
            .into_iter()
            .enumerate()
            .map(|(at, (_, now, area))| Area {
                x: now.x - left,
                y: now.y - top,
                primary: at == primary.unwrap_or_default(),
                ..self.scaled_as_it_can(&area)
            });
        areas.collect()
    }

    /// An area at the scale nearest to its own that its mode may have.
    fn scaled_as_it_can(&self, area: &Area) -> Area {
        let timing = area.monitors.first().and_then(|one| self.timing(one));
        let scales = timing.map(|timing| timing.scales.iter().copied());
        let far = |scale: &f64| (scale - area.scale).abs();
        let nearest = scales.and_then(|all| all.min_by(|a, b| far(a).total_cmp(&far(b))));
        Area {
            scale: nearest.unwrap_or(area.scale),
            ..area.clone()
        }
    }
}

/// Where each begins now in one direction, given its size there now: as far
/// from the nearest one before it as it was. `span` tells where one began and
/// ended in this direction, and `other` in the other.
fn along(
    was: &[Place],
    span: impl Fn(&Place) -> (i32, i32),
    other: impl Fn(&Place) -> (i32, i32),
    size: impl Fn(usize) -> i32,
) -> Vec<i32> {
    let mut order: Vec<usize> = (0..was.len()).collect();
    order.sort_by_key(|at| span(&was[*at]).0);
    let mut begins = vec![0; was.len()];
    for at in order {
        let (began, _) = span(&was[at]);
        let (from, to) = other(&was[at]);
        let before = (0..was.len()).filter(|one| span(&was[*one]).1 <= began && *one != at);
        // Those in its way come first: what else is there is only beside it.
        let in_way = |one: &usize| {
            let (first, last) = other(&was[*one]);
            first < to && from < last
        };
        let end = |one: usize| begins[one] + size(one);
        let nearest = before
            .clone()
            .max_by_key(|one| (in_way(one), span(&was[*one]).1, end(*one)));
        let kept = nearest.map_or(began, |one| end(one) + began - span(&was[one]).1);
        let free = before.filter(in_way).map(end).max();
        begins[at] = free.map_or(kept, |free| kept.max(free));
    }
    begins
}

/// Whether none overlaps another, and all hang together.
fn fit(places: &[Place]) -> bool {
    let later = |at: usize| places[at + 1..].iter();
    let mut all = places.iter().enumerate();
    if all.any(|(at, one)| later(at).any(|other| one.overlaps(*other))) {
        return false;
    }
    let mut left: Vec<Place> = places.to_vec();
    let mut reached: Vec<Place> = left.pop().into_iter().collect();
    let mut at = 0;
    while let Some(one) = reached.get(at).copied() {
        reached.extend(left.extract_if(.., |other| one.touches(*other)));
        at += 1;
    }
    left.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Monitor, Shown, Timing};

    /// Monitors at 1920 x 1080, 2560 x 1440 or 1280 x 720, named by letters.
    fn state(names: &str) -> State {
        let timing = |width, height| Timing {
            id: format!("{width}"),
            width,
            height,
            rate: 60.0,
            scales: vec![1.0, 1.25, 2.0],
        };
        let monitors = names.chars().map(|name| Monitor {
            connector: name.to_string(),
            modes: vec![timing(1920, 1080), timing(2560, 1440), timing(1280, 720)],
            ..Monitor::default()
        });
        State {
            monitors: monitors.collect(),
            scaled: true,
            ..State::default()
        }
    }

    fn area(name: &str, x: i32, y: i32, mode: u32) -> Area {
        Area {
            x,
            y,
            scale: 1.0,
            transform: 0,
            primary: false,
            monitors: vec![Shown {
                connector: name.into(),
                mode: mode.to_string(),
                ..Shown::default()
            }],
        }
    }

    /// Each area's name and place, by name.
    fn told(areas: &[Area]) -> Vec<(&str, i32, i32)> {
        let one = |area: &Area| (area.x, area.y);
        let mut told: Vec<_> = areas
            .iter()
            .map(|area| {
                (
                    area.monitors[0].connector.as_str(),
                    one(area).0,
                    one(area).1,
                )
            })
            .collect();
        told.sort_unstable();
        told
    }

    /// `areas` with one gone, by name.
    fn without(state: &State, areas: &[Area], name: &str) -> Vec<Area> {
        let had = areas.iter().map(|area| {
            let stays = !area.shows(name);
            (state.place(area), stays.then(|| area.clone()))
        });
        state.arrange(had.collect(), Vec::new())
    }

    #[test]
    fn puts_a_new_one_to_the_right_of_all() {
        let state = state("abc");
        let areas = [area("a", 0, 1440, 1920), area("b", 0, 0, 2560)];
        let had = areas
            .iter()
            .map(|one| (state.place(one), Some(one.clone())));
        let new = vec![area("c", 0, 0, 1280)];
        let areas = state.arrange(had.collect(), new.clone());
        assert_eq!(told(&areas), [("a", 0, 1440), ("b", 0, 0), ("c", 2560, 0)]);
        assert_eq!(areas.iter().filter(|area| area.primary).count(), 1);
        // The first one of all.
        let alone = state.arrange(Vec::new(), new);
        assert_eq!(told(&alone), [("c", 0, 0)]);
        assert!(alone[0].primary);
        assert_eq!(state.arrange(Vec::new(), Vec::new()), []);
    }

    #[test]
    fn closes_the_gap_one_leaves() {
        let state = state("abc");
        // In a row, their tops not in line.
        let row = [
            area("a", 0, 0, 1920),
            area("b", 1920, 300, 1280),
            area("c", 3200, 200, 1920),
        ];
        let left = without(&state, &row, "b");
        assert_eq!(told(&left), [("a", 0, 0), ("c", 1920, 200)]);
        let left = without(&state, &row, "a");
        assert_eq!(told(&left), [("b", 0, 100), ("c", 1280, 0)]);
        // One above the other.
        let column = [
            area("a", 0, 0, 1920),
            area("b", 100, 1080, 1280),
            area("c", 0, 1800, 1920),
        ];
        let left = without(&state, &column, "b");
        assert_eq!(told(&left), [("a", 0, 0), ("c", 0, 1080)]);
        // Only corners would touch: side by side.
        let corner = [
            area("a", 0, 0, 1920),
            area("b", 1920, 0, 1920),
            area("c", 1920, 1080, 1920),
        ];
        let left = without(&state, &corner, "b");
        assert_eq!(told(&left), [("a", 0, 0), ("c", 1920, 0)]);
    }

    #[test]
    fn makes_room_for_one_that_grows_or_turns() {
        let mut state = state("abc");
        state.areas = vec![
            area("a", 0, 0, 1920),
            area("b", 1920, 0, 1920),
            area("c", 1920, 1080, 1280),
        ];
        let grown = state.changed("a", |area| area.monitors[0].mode = "2560".into());
        let expected = [("a", 0, 0), ("b", 2560, 0), ("c", 2560, 1080)];
        assert_eq!(told(&grown.unwrap()), expected);
        let turned = state.changed("b", |area| area.transform = 1).unwrap();
        assert_eq!(
            told(&turned),
            [("a", 0, 0), ("b", 1920, 0), ("c", 1920, 1920)]
        );
        // A larger scale takes less of the desktop, and one that a mode can't
        // have becomes the nearest.
        let scaled = state.changed("a", |area| area.scale = 1.9).unwrap();
        assert!((scaled[0].scale - 2.0).abs() < 1e-9);
        assert_eq!(
            told(&scaled),
            [("a", 0, 0), ("b", 960, 0), ("c", 960, 1080)]
        );
        assert_eq!(state.changed("d", |_| {}), None);
        // Where the scale takes nothing of the size, it moves nobody.
        state.scaled = false;
        let same = state.changed("a", |area| area.scale = 2.0).unwrap();
        assert_eq!(told(&same), told(&state.areas));
    }

    /// Whatever there was and whatever becomes of it, Mutter would take it.
    #[test]
    fn always_ends_with_what_mutter_takes() {
        // A sequence that looks random and is the same each time.
        let mut seed = 7_u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % below
        };
        let state = state("abcdef");
        for round in 0..2000 {
            let mode = |n: u32| [1920, 2560, 1280][n as usize % 3];
            let mut areas: Vec<Area> = Vec::new();
            for name in ["a", "b", "c", "d", "e"] {
                // Anywhere it touches the others and overlaps none.
                let one = area(name, 0, 0, mode(random(3)));
                let size = state.place(&one);
                let spot = areas
                    .iter()
                    .map(|area| state.place(area))
                    .nth(random(areas.len().max(1) as u32) as usize);
                let (x, y) = spot.map_or((0, 0), |spot| {
                    let slide = random(700) as i32;
                    match random(4) {
                        0 => (spot.right(), spot.y + slide),
                        1 => (spot.x - size.width, spot.y + slide),
                        2 => (spot.x + slide, spot.bottom()),
                        _ => (spot.x + slide, spot.y - size.height),
                    }
                });
                let one = Area { x, y, ..one };
                let mut places: Vec<_> = areas.iter().map(|area| state.place(area)).collect();
                places.push(state.place(&one));
                if fit(&places) {
                    areas.push(one);
                }
            }
            let had = areas.into_iter().map(|area| {
                let was = state.place(&area);
                let now = match random(5) {
                    0 => None,
                    1 => Some(Area {
                        transform: random(4),
                        ..area
                    }),
                    2 => Some(Area {
                        monitors: vec![Shown {
                            mode: mode(random(3)).to_string(),
                            ..area.monitors[0].clone()
                        }],
                        ..area
                    }),
                    _ => Some(area),
                };
                (was, now)
            });
            let had: Vec<_> = had.collect();
            let kept = had.iter().filter(|(_, area)| area.is_some()).count();
            let areas = state.arrange(had, vec![area("f", 0, 0, 1920)]);
            assert_eq!(areas.len(), kept + 1);
            let places: Vec<_> = areas.iter().map(|area| state.place(area)).collect();
            assert!(fit(&places), "round {round}: {places:?}");
            assert_eq!(places.iter().map(|place| place.x).min(), Some(0));
            assert_eq!(places.iter().map(|place| place.y).min(), Some(0));
            assert_eq!(areas.iter().filter(|area| area.primary).count(), 1);
        }
    }
}

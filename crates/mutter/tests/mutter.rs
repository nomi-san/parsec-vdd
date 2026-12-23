//! Virtual monitors of the GNOME Shell that is installed, which
//! `scripts/test-linux.sh --gnome` runs beside the desktop, without a screen.

#![cfg(target_os = "linux")]

use std::time::Duration;

use vdd_core::{Mode, Orientation};
use vdd_mutter::{Event, Mutter, State, Timing};

const fn mode(width: u32, height: u32, hz: u32) -> Mode {
    Mode { width, height, hz }
}

/// The mode a monitor is at.
fn at(state: &State, connector: &str) -> Option<Mode> {
    let shown = state.area(connector)?.monitors.first()?;
    state.timing(shown).map(Timing::mode)
}

#[test]
#[ignore = "needs a GNOME Shell of its own: scripts/test-linux.sh --gnome"]
fn has_monitors_as_the_made_up_one_does() {
    assert!(
        std::env::var_os("VDD_TEST_SESSION").is_some(),
        "this would be your own desktop: run scripts/test-linux.sh --gnome"
    );
    let mut mutter = Mutter::connect().unwrap().unwrap();
    let before = mutter.state().unwrap();
    let first = before.monitors[0].connector.clone();
    let (phone, usual) = (mode(1284, 2778, 120), mode(1920, 1080, 60));
    let lease = mutter.add(&[phone, usual, mode(640, 480, 60)]).unwrap();
    let new = lease.connector.as_str();
    let state = mutter.state().unwrap();
    let monitor = state.monitor(new).unwrap();
    assert_eq!(monitor.vendor, "MetaVendor");
    let modes: Vec<_> = monitor.modes.iter().map(Timing::mode).collect();
    assert_eq!(modes.len(), 2, "one is too small to be offered: {modes:?}");
    assert!(modes.contains(&phone) && modes.contains(&usual));
    assert_eq!(at(&state, new), Some(phone));
    assert_eq!(state.areas.len(), before.areas.len() + 1);

    // It changes in place, and the others stay as they are.
    assert_eq!(mutter.set_mode(new, usual), Ok(true));
    assert_eq!(at(&mutter.state().unwrap(), new), Some(usual));
    assert_eq!(mutter.set_mode(new, mode(1920, 1080, 75)), Ok(false));
    mutter.turn(new, Orientation::Portrait).unwrap();
    mutter.make_primary(new).unwrap();
    let state = mutter.state().unwrap();
    let area = state.area(new).unwrap();
    assert_eq!((area.transform, area.primary), (1, true));
    assert_eq!(state.areas.iter().filter(|area| area.primary).count(), 1);
    let place = state.place(area);
    assert_eq!((place.width, place.height), (1080, 1920));
    assert_eq!(at(&state, &first), at(&before, &first));

    // Pictured as a person would see it.
    let recording = mutter.record(new).unwrap();
    let picture = vdd_pipewire::picture(recording.node, Duration::from_secs(5));
    mutter.stop(recording).unwrap();
    let picture = picture.unwrap();
    assert_eq!((picture.width, picture.height), (1080, 1920));
    assert_eq!(picture.rgba.len(), 1080 * 1920 * 4);
    assert!(picture.rgba.chunks(4).all(|pixel| pixel[3] == 255));
    assert_eq!(mutter.state().unwrap().monitors.len(), state.monitors.len());

    // A size that leaves a gap, or takes the room of another, moves that.
    let mut areas = state.areas.clone();
    for area in &mut areas {
        (area.x, area.y) = if area.shows(new) { (0, 0) } else { (1080, 700) };
    }
    mutter.apply(&state, &areas).unwrap();
    mutter.turn(new, Orientation::Landscape).unwrap();
    let state = mutter.state().unwrap();
    assert_eq!(
        state.area(&first).map(|area| (area.x, area.y)),
        Some((1920, 700))
    );
    mutter.make_primary(&first).unwrap();

    mutter.catch_up().unwrap();
    assert!(mutter.take_events().contains(&Event::Changed));
    assert_eq!(mutter.lets_in(), Ok(true));
    mutter.remove(&lease).unwrap();
    let after = mutter.state().unwrap();
    assert_eq!(after.monitors, before.monitors);
    // And one more, by the session that was begun to see.
    let lease = mutter.add(&[usual]).unwrap();
    mutter.remove(&lease).unwrap();
}

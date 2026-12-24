//! Headless outputs of the Hyprland that is installed, which
//! `scripts/test-linux.sh --hyprland` runs beside the desktop, in a window of
//! a KWin without a screen.

#![cfg(target_os = "linux")]

use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use vdd_core::{Mode, Orientation};
use vdd_hyprland::{Change, Hyprland, Scale};

const fn mode(width: u32, height: u32, hz: u32) -> Mode {
    Mode { width, height, hz }
}

fn at(mode: Mode) -> Change {
    Change {
        mode: Some(mode),
        ..Change::default()
    }
}

/// What Hyprland's own program answers.
fn hyprctl(words: &[&str]) -> String {
    let answer = Command::new("hyprctl").args(words).output().unwrap();
    String::from_utf8(answer.stdout).unwrap().trim().to_string()
}

#[test]
#[ignore = "needs a Hyprland of its own: scripts/test-linux.sh --hyprland"]
fn has_outputs_as_the_made_up_one_does() {
    assert!(
        std::env::var_os("VDD_TEST_SESSION").is_some(),
        "this would be your own desktop: run scripts/test-linux.sh --hyprland"
    );
    let mut hyprland = Hyprland::named().unwrap();
    println!("Hyprland {}", hyprland.version());
    assert!(hyprctl(&["version"]).contains(hyprland.version()));
    let monitors = hyprland.outputs().count();
    // It looks at nothing meanwhile, and at all of it once it's over.
    let mut late = Hyprland::found().unwrap();
    const ONE: &str = "ParsecDisplay-1";
    const TWO: &str = "ParsecDisplay-2";
    hyprland.add(ONE).unwrap();
    assert_eq!(hyprland.outputs().count(), monitors + 1);
    assert_eq!(
        hyprland.scale(ONE),
        Some(Scale::DOUBLE),
        "what it makes of 'auto'"
    );
    assert!(hyprland.add(ONE).is_err(), "there is one of that name");
    let phone = mode(1284, 2778, 120);
    let whole = Change {
        scale: Some(Scale::PLAIN),
        ..at(phone)
    };
    hyprland.set(ONE, whole).unwrap();
    let one = hyprland.output(ONE).unwrap();
    assert_eq!(one.mode(), Some(phone));
    assert_eq!((one.area.width, one.area.height), (1284, 2778));

    // With nothing moving on the screens for a while, and with them asleep.
    let quick = |hyprland: &mut Hyprland, change| {
        let asked = Instant::now();
        hyprland.set(ONE, change).unwrap();
        let took = asked.elapsed();
        println!("{change:?}: {took:?}");
        assert!(took < Duration::from_secs(1), "{took:?}");
    };
    sleep(Duration::from_secs(4));
    quick(&mut hyprland, at(mode(1920, 1080, 60)));
    sleep(Duration::from_secs(2));
    quick(&mut hyprland, at(mode(1920, 1080, 60)));
    sleep(Duration::from_secs(2));
    let turned = Change {
        orientation: Some(Orientation::Portrait),
        scale: Scale::new(5.0 / 3.0),
        ..Change::default()
    };
    quick(&mut hyprland, turned);
    let one = hyprland.output(ONE).unwrap();
    assert_eq!(one.orientation, Orientation::Portrait);
    assert_eq!((one.area.width, one.area.height), (648, 1152));
    assert_eq!(hyprland.scale(ONE), Scale::new(5.0 / 3.0));
    for asleep in [
        ["dispatch", "dpms off"],
        ["dispatch", "hl.dsp.dpms({ action = 'off' })"],
    ] {
        hyprctl(&asleep);
    }
    sleep(Duration::from_secs(2));
    quick(&mut hyprland, at(mode(1280, 720, 144)));
    for awake in [
        ["dispatch", "dpms on"],
        ["dispatch", "hl.dsp.dpms({ action = 'on' })"],
    ] {
        hyprctl(&awake);
    }

    // However it's turned, it's pictured as a person would see it, and every
    // program hears of it.
    let mut other = Hyprland::found().unwrap();
    for quarters in [2, 3, 0, 1] {
        let to = Orientation::from_raw(quarters);
        let turn = Change {
            orientation: Some(to),
            ..Change::default()
        };
        quick(&mut hyprland, turn);
        other.refresh().unwrap();
        assert_eq!(other.output(ONE).unwrap().orientation, to);
        let (width, height) = [(1280, 720), (720, 1280)][quarters as usize % 2];
        let asked = Instant::now();
        let picture = Hyprland::found().unwrap().capture(ONE).unwrap();
        println!("a picture: {:?}", asked.elapsed());
        assert_eq!((picture.width, picture.height), (width, height), "{to:?}");
        assert_eq!(picture.rgba.len(), 1280 * 720 * 4);
        assert!(picture.rgba.chunks(4).all(|pixel| pixel[3] == 255));
    }

    // What was set holds through a reload of the configuration.
    hyprctl(&["reload"]);
    sleep(Duration::from_millis(500));
    hyprland.refresh().unwrap();
    let one = hyprland.output(ONE).unwrap();
    assert_eq!(one.mode(), Some(mode(1280, 720, 144)));
    assert_eq!(one.orientation, Orientation::Portrait);

    // The pointer stays where it was, on a monitor that moves.
    hyprland.add(TWO).unwrap();
    hyprland.set(TWO, at(mode(1280, 720, 60))).unwrap();
    // That it's right of the other holds as that grows.
    hyprland.set(ONE, at(mode(3840, 2160, 60))).unwrap();
    let before = hyprland.output(TWO).unwrap().area;
    let point = |x: i32, y: i32| {
        hyprctl(&["dispatch", &format!("movecursor {x} {y}")]);
        hyprctl(&[
            "dispatch",
            &format!("hl.dsp.cursor.move({{ x = {x}, y = {y} }})"),
        ]);
        hyprctl(&["cursorpos"])
    };
    let there = point(before.x + 70, before.y + 50);
    assert_eq!(there, format!("{}, {}", before.x + 70, before.y + 50));
    hyprland.remove(&[ONE.into()]).unwrap();
    assert!(!hyprland.has(ONE));
    let after = hyprland.output(TWO).unwrap().area;
    assert!(after.x < before.x, "{after:?} was {before:?}");
    let expected = format!("{}, {}", after.x + 70, after.y + 50);
    assert_eq!(hyprctl(&["cursorpos"]), expected);
    hyprland.remove(&[TWO.into()]).unwrap();
    assert_eq!(hyprland.outputs().count(), monitors);
    late.refresh().unwrap();
    assert_eq!(late.outputs().count(), monitors);

    // A display outlives the program that added it.
    hyprland.add(ONE).unwrap();
    hyprland.set(ONE, at(phone)).unwrap();
    drop(hyprland);
    let mut another = Hyprland::found().unwrap();
    assert_eq!(another.output(ONE).unwrap().mode(), Some(phone));
    another.remove(&[ONE.into()]).unwrap();
    assert_eq!(another.outputs().count(), monitors);
}

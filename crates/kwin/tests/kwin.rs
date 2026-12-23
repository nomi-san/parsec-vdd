//! Virtual displays of the KWin that is installed, which
//! `scripts/test-linux.sh --kwin` runs beside the desktop, without a screen.

#![cfg(target_os = "linux")]

use vdd_core::{Mode, Orientation};
use vdd_kwin::{KWin, capture};

const fn mode(width: u32, height: u32, hz: u32) -> Mode {
    Mode { width, height, hz }
}

#[test]
#[ignore = "needs a KWin of its own: scripts/test-linux.sh --kwin"]
fn has_displays_as_the_made_up_one_does() {
    assert!(
        std::env::var_os("VDD_TEST_SESSION").is_some(),
        "this would be your own desktop: run scripts/test-linux.sh --kwin"
    );
    let mut kwin = KWin::connect().unwrap();
    assert!(kwin.may_add(), "it offers no screencast");
    let monitors = kwin.outputs().count();
    let stream = kwin.add("Test-1", "Test display", (1600, 900)).unwrap();
    const NAME: &str = "Virtual-Test-1";
    let output = kwin.output(NAME).unwrap();
    assert_eq!(output.mode(), Some(mode(1600, 900, 60)));
    assert_eq!(kwin.outputs().count(), monitors + 1);
    assert_eq!(output.position.1, 0);

    let takes_modes = output.takes_modes();
    let phone = mode(1284, 2778, 120);
    if takes_modes {
        kwin.offer(NAME, &[phone, mode(3840, 2160, 144)]).unwrap();
        kwin.set_mode(NAME, phone).unwrap();
        assert_eq!(kwin.output(NAME).unwrap().mode(), Some(phone));
        assert_eq!(kwin.output(NAME).unwrap().modes().count(), 3);
    }
    // Turned, primary, and pictured as a person would see it.
    let size = kwin.output(NAME).unwrap().mode().unwrap();
    kwin.turn(NAME, Orientation::Portrait).unwrap();
    assert_eq!(
        kwin.output(NAME).unwrap().orientation,
        Orientation::Portrait
    );
    let first = kwin.primary().unwrap().to_string();
    kwin.make_primary(NAME).unwrap();
    assert_eq!(kwin.primary(), Some(NAME));
    let picture = capture(NAME).unwrap().expect("it lets us take one");
    assert_eq!((picture.width, picture.height), (size.height, size.width));
    let pixels = picture.width as usize * picture.height as usize;
    assert_eq!(picture.rgba.len(), pixels * 4);
    assert!(picture.rgba.chunks(4).all(|pixel| pixel[3] == 255));
    kwin.make_primary(&first).unwrap();
    kwin.turn(NAME, Orientation::Landscape).unwrap();
    kwin.remove("Test-1", stream).unwrap();
    assert!(kwin.output(NAME).is_none());

    // The same name again: KWin puts back the mode it had, where it takes any.
    let stream = kwin.add("Test-1", "Test display", (1280, 720)).unwrap();
    let expected = if takes_modes {
        phone
    } else {
        mode(1280, 720, 60)
    };
    kwin.refresh().unwrap();
    assert_eq!(kwin.output(NAME).unwrap().mode(), Some(expected));
    kwin.remove("Test-1", stream).unwrap();
    assert_eq!(kwin.outputs().count(), monitors);
}

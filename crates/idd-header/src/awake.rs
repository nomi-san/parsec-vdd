//! The header's wait for the refresh of the displays it's to keep awake, on a
//! refresh made up for it.

use core::ffi::{CStr, c_char, c_int, c_void};
use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use parsec_idd_proto::modes::Mode;
use windows_sys::Win32::Foundation::LUID;

use super::desktop;
use super::driver::{self, Readers};
use super::header::{Driver, Said};
use super::scenes::{LAST_SLOT, monitor};

/// The targets of these tests' monitors begin here, each test's its own: the
/// waits are threads' of the header's, which know no more of whose they are.
/// To them any other display is off the desktop.
const TARGETS: u32 = 5000;
/// From here on a display can't be waited for, and from there it's said at
/// once to have refreshed.
const REFUSING: u32 = 6000;
const IDLE: u32 = 7000;

/// How often a monitor was looked for on the desktop, and waited for.
#[derive(Debug, Clone, Copy, Default)]
struct Waits {
    looks: u32,
    waits: u32,
}

static WAITS: Mutex<BTreeMap<u32, Waits>> = Mutex::new(BTreeMap::new());

fn count(target: u32, add: impl FnOnce(&mut Waits)) -> Waits {
    let mut waits = WAITS.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = waits.entry(target).or_default();
    add(entry);
    *entry
}

fn waits(target: u32) -> Waits {
    count(target, |_| {})
}

/// `pidd__source_of`: a monitor's picture has its target's number.
#[unsafe(no_mangle)]
unsafe extern "C" fn test_source_of(_adapter: LUID, target: u32, source: *mut u32) -> c_int {
    if target < TARGETS {
        return 0;
    }
    count(target, |waits| waits.looks += 1);
    // SAFETY: the header's number, to be written.
    unsafe { *source = target };
    1
}

const ADAPTER: u32 = 77;

/// `D3DKMT_OPENADAPTERFROMLUID` and `D3DKMT_WAITFORVERTICALBLANKEVENT`.
#[repr(C)]
struct Opened {
    luid: LUID,
    adapter: u32,
}

#[repr(C)]
struct Refresh {
    adapter: u32,
    device: u32,
    source: u32,
}

unsafe extern "system" fn open(opened: *mut Opened) -> i32 {
    // SAFETY: the header's structure, to be filled in.
    unsafe { (*opened).adapter = ADAPTER };
    0
}

unsafe extern "system" fn wait(refresh: *const Refresh) -> i32 {
    // SAFETY: the header's structure.
    let refresh = unsafe { &*refresh };
    if (refresh.adapter, refresh.device) != (ADAPTER, 0) {
        return -1;
    }
    count(refresh.source, |waits| waits.waits += 1);
    match refresh.source {
        IDLE.. => 0,
        REFUSING.. => -1,
        _ => {
            std::thread::sleep(Duration::from_millis(2));
            0
        }
    }
}

unsafe extern "system" fn close(adapter: *const u32) -> i32 {
    // SAFETY: the header's number.
    if unsafe { *adapter } == ADAPTER {
        0
    } else {
        -1
    }
}

/// gdi32's call of that name.
#[unsafe(no_mangle)]
unsafe extern "C" fn test_kernel_call(name: *const c_char) -> *const c_void {
    // SAFETY: a name of the header's own.
    match unsafe { CStr::from_ptr(name) }.to_bytes() {
        b"D3DKMTOpenAdapterFromLuid" => open as *const c_void,
        b"D3DKMTWaitForVerticalBlankEvent" => wait as *const c_void,
        b"D3DKMTCloseAdapter" => close as *const c_void,
        _ => std::ptr::null(),
    }
}

/// Whether the display is waited for, refresh after refresh.
fn is_awake(target: u32) -> bool {
    let (start, before) = (Instant::now(), waits(target).waits);
    while waits(target).waits < before + 3 {
        if start.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Whether nothing waits for it any more, which is so once a call that ends
/// the wait has returned.
fn is_let_sleep(target: u32) -> bool {
    let before = waits(target).waits;
    std::thread::sleep(Duration::from_millis(15));
    before > 0 && waits(target).waits == before
}

const PHONE: Mode = Mode::new(2340, 1080, 120);

#[test]
fn a_display_is_kept_awake_till_it_goes() {
    let driver = desktop::numbering(TARGETS);
    let display = driver.add(PHONE, None, 0, 0).unwrap();
    assert_eq!(display.target, TARGETS + 1);
    assert!(is_awake(TARGETS + 1));
    // A mode it lists is another refresh of the same display's.
    driver.set_mode(0, Mode::new(1920, 1080, 60)).unwrap();
    assert!(is_awake(TARGETS + 1));
    // One it doesn't makes it another monitor.
    let display = driver.set_mode(0, Mode::new(2560, 1600, 90)).unwrap();
    assert_eq!(display.target, TARGETS + 2);
    assert!(is_let_sleep(TARGETS + 1));
    assert!(is_awake(TARGETS + 2));
    let second = driver.add(PHONE, None, 0, 0).unwrap();
    assert!(is_awake(second.target), "each of them");
    assert_eq!(driver.remove(0), Said::Ok);
    assert!(is_let_sleep(TARGETS + 2));
    assert!(is_awake(second.target));
    drop(driver);
    assert!(is_let_sleep(second.target), "with the driver's handle");
}

/// Who only changes another's display doesn't keep it.
#[test]
fn a_display_of_anothers_is_left_to_it() {
    let targets = TARGETS + 100;
    let host = desktop::numbering(targets);
    host.add(PHONE, None, 0, 0).unwrap();
    assert!(is_awake(targets + 1));
    let other = desktop::another();
    let display = other.set_mode(0, Mode::new(2560, 1600, 90)).unwrap();
    assert_eq!(display.target, targets + 2);
    std::thread::sleep(Duration::from_millis(15));
    assert_eq!(waits(targets + 2).looks, 0);
}

#[test]
fn a_display_is_kept_awake_while_its_frames_are_read() {
    let _turn = LAST_SLOT.lock();
    let target = TARGETS + 200;
    let channel = driver::ask(15, &monitor(17), Readers::Users).unwrap();
    let driver = Driver::with_frames_of(&channel, 3, target);
    let frames = driver.frames(3, None).unwrap();
    // The driver may be closed meanwhile.
    drop(driver);
    assert!(is_awake(target));
    drop(frames);
    assert!(is_let_sleep(target));
}

/// Off, or in between two modes, a display is looked for again a while later,
/// and not asked for on and on.
#[test]
fn a_display_that_is_off_is_tried_again() {
    let refusing = desktop::numbering(REFUSING);
    refusing.add(PHONE, None, 0, 0).unwrap();
    let start = Instant::now();
    while waits(REFUSING + 1).looks < 3 {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    // It's looked for, then waited for: no more of the one than the other.
    assert!(waits(REFUSING + 1).waits <= waits(REFUSING + 1).looks);
    drop(refusing);
    let idle = desktop::numbering(IDLE);
    idle.add(PHONE, None, 0, 0).unwrap();
    let start = Instant::now();
    while waits(IDLE + 1).looks < 3 {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(waits(IDLE + 1).waits <= waits(IDLE + 1).looks * 16);
}

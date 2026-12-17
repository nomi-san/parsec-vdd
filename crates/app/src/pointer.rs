//! Taking the pointer from a mirror to the display it shows and back. Only
//! the pointer moves: what the mouse and the keyboard then do goes to the
//! display's own windows, whatever rights they run with.

use std::ptr::null_mut;
use std::time::{Duration, Instant};

use log::{info, warn};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_F1, VK_HOME, VK_INSERT, VK_LEFT,
    VK_LMENU, VK_NEXT, VK_PAUSE, VK_PRIOR, VK_RIGHT, VK_RMENU, VK_SPACE, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetCursorPos, HWND_MESSAGE, SetCursorPos, WM_HOTKEY,
};
use winit::event_loop::EventLoopProxy;

use crate::app::UserEvent;
use crate::wide::wide;

/// How soon to look whether the pointer is where it was sent.
const LOOK: Duration = Duration::from_millis(5);
/// How many times it's sent, some 300 ms in all.
const TRIES: u32 = 60;
/// The hotkey's own number, and its window's subclass.
const ID: usize = 1;

/// A place on the desktop, in its pixels.
pub type Point = (i32, i32);

/// Where the pointer is; none behind an elevation prompt.
pub fn position() -> Option<Point> {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: `at` takes the answer.
    (unsafe { GetCursorPos(&mut at) } != 0).then_some((at.x, at.y))
}

/// A part of the desktop, in its pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl From<RECT> for Area {
    fn from(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        }
    }
}

impl Area {
    pub fn contains(&self, (x, y): Point) -> bool {
        (self.left..self.left + self.width).contains(&x)
            && (self.top..self.top + self.height).contains(&y)
    }

    /// The pixel of `other` that shows what the one at `at` does, where both
    /// show the same picture; none when `at` isn't on this one.
    pub fn across(&self, at: Point, other: &Self) -> Option<Point> {
        if !self.contains(at) || other.width <= 0 || other.height <= 0 {
            return None;
        }
        // By the pixels' middles.
        let scaled = |from: i32, size: i32, wanted: i32| {
            let at = (i64::from(from) * 2 + 1) * i64::from(wanted) / (i64::from(size) * 2);
            at as i32
        };
        Some((
            other.left + scaled(at.0 - self.left, self.width, other.width),
            other.top + scaled(at.1 - self.top, self.height, other.height),
        ))
    }
}

/// The pointer on its way. Windows refuses to move it until the mirror is the
/// active window, where one with more rights was, and mouse movement it's
/// still working through can put it back: so it's looked for, and sent again.
#[derive(Debug)]
pub struct Jump {
    from: Point,
    to: Point,
    sent: u32,
    next: Instant,
}

impl Jump {
    pub fn new(from: Point, to: Point) -> Self {
        Self {
            from,
            to,
            sent: 0,
            next: Instant::now(),
        }
    }

    /// When to take the next step.
    pub fn due(&self) -> Instant {
        self.next
    }

    /// Send the pointer, or see that it's there; true once it's over.
    pub fn step(&mut self) -> bool {
        if self.sent > 0 && position().is_some_and(|at| self.is_there(at)) {
            return true;
        }
        if self.sent == TRIES {
            warn!("Windows didn't let the pointer move to {:?}", self.to);
            return true;
        }
        // SAFETY: a plain call.
        unsafe { SetCursorPos(self.to.0, self.to.1) };
        self.sent += 1;
        self.next = Instant::now() + LOOK;
        false
    }

    /// Nearer where it was sent than where it was: the mouse may have moved
    /// it on already.
    fn is_there(&self, at: Point) -> bool {
        let far = |from: Point| {
            let (x, y) = (
                i64::from(at.0) - i64::from(from.0),
                i64::from(at.1) - i64::from(from.1),
            );
            x * x + y * y
        };
        far(self.to) <= far(self.from)
    }
}

/// A hotkey's keys, such as `Ctrl+Alt+Z`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    modifiers: u32,
    key: u16,
    /// As a person reads them.
    pub name: String,
}

impl Default for Keys {
    /// For one hand, the left.
    fn default() -> Self {
        Self {
            modifiers: MOD_CONTROL | MOD_ALT,
            key: u16::from(b'Z'),
            name: "Ctrl+Alt+Z".into(),
        }
    }
}

impl Keys {
    /// Keys by their names, at least one of them a modifier.
    pub fn parse(text: &str) -> Option<Self> {
        let mut words: Vec<&str> = text.split('+').map(str::trim).collect();
        let (key, key_name) = key(words.pop()?)?;
        let mut modifiers = 0;
        for word in words {
            modifiers |= MODIFIERS
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(word))?
                .1;
        }
        if modifiers == 0 {
            return None;
        }
        let name = MODIFIERS
            .iter()
            .filter(|(_, bit)| modifiers & bit != 0)
            .map(|(name, _)| *name)
            .chain([key_name.as_str()])
            .collect::<Vec<_>>()
            .join("+");
        Some(Self {
            modifiers,
            key,
            name,
        })
    }
}

/// In the order they're said.
const MODIFIERS: [(&str, u32); 4] = [
    ("Ctrl", MOD_CONTROL),
    ("Alt", MOD_ALT),
    ("Shift", MOD_SHIFT),
    ("Win", MOD_WIN),
];

const NAMED: [(&str, u16); 13] = [
    ("Backspace", VK_BACK),
    ("Delete", VK_DELETE),
    ("Down", VK_DOWN),
    ("End", VK_END),
    ("Home", VK_HOME),
    ("Insert", VK_INSERT),
    ("Left", VK_LEFT),
    ("PageDown", VK_NEXT),
    ("PageUp", VK_PRIOR),
    ("Pause", VK_PAUSE),
    ("Right", VK_RIGHT),
    ("Space", VK_SPACE),
    ("Up", VK_UP),
];

/// A key's code and its name: a letter, a digit, F1 to F24 or one of [`NAMED`].
fn key(name: &str) -> Option<(u16, String)> {
    if let [only] = name.as_bytes()
        && only.is_ascii_alphanumeric()
    {
        // A letter's or digit's code is its capital's.
        let capital = only.to_ascii_uppercase();
        return Some((u16::from(capital), char::from(capital).to_string()));
    }
    if let Some((known, code)) = NAMED
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
    {
        return Some((*code, known.to_string()));
    }
    let number: u16 = name.strip_prefix(['F', 'f'])?.parse().ok()?;
    (1..=24)
        .contains(&number)
        .then(|| (VK_F1 + number - 1, format!("F{number}")))
}

/// The hotkey, heard whatever window is active, for as long as this lives.
/// Not a keyboard hook: with one every key typed anywhere waits for this
/// program, and Windows drops a hook that answers late without a word.
pub struct Hotkey {
    /// A window of its own: one hotkey serves every mirror, and messages for
    /// no window are lost while a menu is open or a window is dragged.
    window: HWND,
    /// Where the window sends it; freed with it.
    proxy: *mut EventLoopProxy<UserEvent>,
}

impl Hotkey {
    /// None when another program has the keys.
    pub fn register(keys: &Keys, proxy: EventLoopProxy<UserEvent>) -> Option<Self> {
        let class = wide("STATIC");
        // SAFETY: a system class and a message-only window, never shown.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if window.is_null() {
            warn!("No window to hear {} with", keys.name);
            return None;
        }
        let proxy = Box::into_raw(Box::new(proxy));
        let hotkey = Self { window, proxy };
        // SAFETY: a live window of this thread; `proxy` lives until the hook
        // is taken off, in `drop`.
        let registered = unsafe {
            SetWindowSubclass(window, Some(on_message), ID, proxy as usize);
            RegisterHotKey(
                window,
                ID as i32,
                keys.modifiers | MOD_NOREPEAT,
                u32::from(keys.key),
            )
        } != 0;
        if !registered {
            let error = std::io::Error::last_os_error();
            warn!("Can't have {} for the mirrors ({error})", keys.name);
            return None;
        }
        info!("{} brings the pointer back to its mirror", keys.name);
        Some(hotkey)
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        // SAFETY: the window made in `register`, on the app's one thread;
        // its hook goes before what the hook uses.
        unsafe {
            UnregisterHotKey(self.window, ID as i32);
            RemoveWindowSubclass(self.window, Some(on_message), ID);
            DestroyWindow(self.window);
            drop(Box::from_raw(self.proxy));
        }
    }
}

unsafe extern "system" fn on_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    if message == WM_HOTKEY && wparam == ID && !is_alt_gr() {
        // SAFETY: the proxy `register` gave the hook, alive while it's on.
        let proxy = unsafe { &*(data as *const EventLoopProxy<UserEvent>) };
        let _ = proxy.send_event(UserEvent::PointerBack);
    }
    // SAFETY: passing the message on, as a subclass must.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// Alt is the right one alone. Where a layout makes it AltGr, Windows holds
/// Ctrl down with it, and someone typing a character isn't asking for this.
fn is_alt_gr() -> bool {
    // SAFETY: plain queries.
    let down = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) } < 0;
    down(VK_RMENU) && !down(VK_LMENU)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: Area = Area {
        left: 2560,
        top: -200,
        width: 1920,
        height: 1080,
    };

    #[test]
    fn goes_across_and_back_to_the_same_pixel() {
        for (width, height) in [(960, 540), (1920, 1080), (701, 394), (1, 1)] {
            let mirror = Area {
                left: -300,
                top: 40,
                width,
                height,
            };
            for x in (0..width).step_by(7).chain([width - 1]) {
                for y in (0..height).step_by(7).chain([height - 1]) {
                    let at = (mirror.left + x, mirror.top + y);
                    let there = mirror.across(at, &DISPLAY).unwrap();
                    assert!(DISPLAY.contains(there), "{at:?} to {there:?}");
                    assert_eq!(DISPLAY.across(there, &mirror), Some(at), "{width} wide");
                }
            }
        }
    }

    #[test]
    fn goes_from_the_picture_alone() {
        let mirror = Area {
            left: 100,
            top: 100,
            width: 960,
            height: 540,
        };
        assert_eq!(mirror.across((99, 100), &DISPLAY), None);
        assert_eq!(mirror.across((1060, 100), &DISPLAY), None);
        assert_eq!(mirror.across((100, 640), &DISPLAY), None);
        // Enlarged, the corners stay on the display.
        let large = Area {
            width: 3840,
            height: 2160,
            ..mirror
        };
        assert_eq!(large.across((100, 100), &DISPLAY), Some((2560, -200)));
        assert_eq!(large.across((3939, 2259), &DISPLAY), Some((4479, 879)));
        // A display just gone has no size.
        let gone = Area {
            width: 0,
            height: 0,
            ..DISPLAY
        };
        assert_eq!(mirror.across((100, 100), &gone), None);
        assert_eq!(gone.across((2560, -200), &mirror), None);
    }

    #[test]
    fn is_there_once_nearer_there() {
        let jump = Jump::new((100, 100), (3000, 500));
        assert!(jump.is_there((3000, 500)));
        // The mouse moved on by itself.
        assert!(jump.is_there((2920, 560)));
        assert!(!jump.is_there((100, 100)));
        assert!(!jump.is_there((140, 90)));
    }

    #[test]
    fn reads_keys() {
        assert_eq!(Keys::parse("Ctrl+Alt+Z"), Some(Keys::default()));
        assert_eq!(Keys::parse(" alt + ctrl + z"), Some(Keys::default()));
        let keys = Keys::parse("shift+win+f12").unwrap();
        assert_eq!(keys.name, "Shift+Win+F12");
        assert_eq!(keys.modifiers, MOD_SHIFT | MOD_WIN);
        assert_eq!(keys.key, 0x7B);
        assert_eq!(Keys::parse("Ctrl+Alt+home").unwrap().name, "Ctrl+Alt+Home");
        // A key alone would be taken from every program.
        for text in [
            "", "Z", "F12", "Ctrl", "Ctrl+Alt", "Ctrl+F25", "Ctrl+ZZ", "Meta+Z",
        ] {
            assert_eq!(Keys::parse(text), None, "{text}");
        }
    }
}

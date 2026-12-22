//! A mirror: a window that shows a display's picture as it changes, the
//! pointer with it. The window is on the app's event loop; what it shows is
//! drawn by a thread of its own, on the GPU the display is on, so nothing
//! the app waits for holds the picture up.
//!
//! It takes no input for the display: a double click takes the pointer there,
//! and a hotkey brings it back (`pointer`). A right click opens its menu:
//! how many pictures a second to draw, and for our own driver's displays,
//! where they come from.

use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use log::{debug, info};
use parsec_idd::frames::NoFrames;
use vdd_core::{DriverKind, VirtualDisplay};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, GetWindowRect, SM_CXDOUBLECLK, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SetForegroundWindow, SetWindowPos, WM_DISPLAYCHANGE, WM_NCDESTROY,
};
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::platform::windows::IconExtWindows;
use winit::window::{Fullscreen, Icon, Window, WindowId};

use crate::app::{self, UserEvent};
use crate::capture::{self, Output, Screen};
use crate::gfx::Gfx;
use crate::menus::Target;
use crate::painter::{self, Painter};
use crate::pointer::{self, Area, Jump, Point};
use crate::{prefs, screenshot, view};

/// The window's longer side, in points, as v1's was.
const LONGER: f32 = 960.0;
/// How far down and right of the one before each window opens, in points, so
/// none hides another.
const STEP: f32 = 32.0;
/// How long a mirror has to show its first picture.
const OPENING: Duration = Duration::from_secs(3);
/// How soon to ask again for a display that can't be watched now, as behind
/// an elevation prompt or while its mode changes.
const AGAIN: Duration = Duration::from_millis(250);
/// And for one that's gone, as through a sleep.
const GONE: Duration = Duration::from_secs(1);
/// How long a still display is waited on at a time, in milliseconds: the
/// window's own changes are heard in between.
const STILL: u32 = 100;
/// The same while the window is being resized, for this long after.
const RESIZING: (u32, Duration) = (8, Duration::from_millis(500));
/// How long the window has to take a frame. A covered one takes none, and
/// Windows loses some while displays change: it's then drawn again, or the
/// mirror would wait for good.
const TAKEN: Duration = Duration::from_millis(500);
/// The window subclass that hears display changes.
const HOOK_ID: usize = 1;

/// What the window asks of its thread.
enum Ask {
    /// The window has this size, in pixels: none while it's minimized.
    Size(u32, u32),
    /// Save what the display shows to this file.
    Shot(PathBuf),
    /// The least time from one picture to the next, from now on.
    Gap(Duration),
    /// Take the pictures from the driver where it can be, or never.
    Directly(bool),
    /// The displays changed.
    Look,
    Stop,
}

/// What a mirror's thread tells the app.
#[derive(Debug)]
pub enum News {
    /// The first picture is drawn, so the window can show.
    Drawn,
    /// The display came back under this name.
    Named(String),
    /// Where the pictures come from now.
    From(Origin),
    /// The thread is done with the window; why, when it never had a picture.
    Ended(Option<String>),
}

/// Where a mirror's pictures come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// Straight from the driver, else desktop duplication.
    pub direct: bool,
    /// Why the driver's can't be had, once they couldn't.
    pub refused: Option<NoFrames>,
}

/// What a window event asks of the app.
pub enum Answer {
    Nothing,
    Close,
    /// Take the pointer to the display.
    Jump(Jump),
    /// Open the window's menu.
    Menu,
}

pub struct Mirror {
    pub target: Target,
    /// The display's name, `\\.\DISPLAYn`.
    name: String,
    /// Where its pictures come from, once it's watched.
    origin: Option<Origin>,
    /// How to bring the pointer back, for the title.
    hint: String,
    window: Window,
    asks: Sender<Ask>,
    thread: JoinHandle<()>,
    /// Hidden, until its thread is done with the window.
    closing: bool,
    pointer: PhysicalPosition<f64>,
    /// When and where the left button last went down.
    pressed: Option<(Instant, PhysicalPosition<f64>)>,
    /// The button is down for the second time of a double click.
    second: bool,
}

impl Mirror {
    pub fn open(
        event_loop: &ActiveEventLoop,
        proxy: EventLoopProxy<UserEvent>,
        target: Target,
        display: &VirtualDisplay,
        others: usize,
    ) -> Result<Self, String> {
        let mode = display.mode.unwrap_or_default();
        let screen = screen_for(&display.device_name).ok_or("there is no screen to show it on")?;
        let work = screen.work;
        let room = (work.right - work.left, work.bottom - work.top);
        let (width, height) = window_size((mode.width, mode.height), screen.scale, room);
        let window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_inner_size(PhysicalSize::new(width, height))
                    .with_min_inner_size(LogicalSize::new(160.0, 90.0))
                    .with_position(PhysicalPosition::new(work.left, work.top))
                    .with_visible(false)
                    .with_window_icon(Icon::from_resource(1, None).ok()),
            )
            .map_err(|error| error.to_string())?;
        let (asks, heard) = mpsc::channel();
        // The hook's own way to the thread, which it lets go of at its end.
        let hook = Box::into_raw(Box::new(asks.clone())) as usize;
        // SAFETY: a live window of this thread; the hook's data as it takes it.
        unsafe { SetWindowSubclass(view::hwnd(&window), Some(on_message), HOOK_ID, hook) };
        let outer = window.outer_size();
        let step = ((others % 8) as f32 * STEP * screen.scale) as i32;
        window.set_outer_position(PhysicalPosition::new(
            work.left + (room.0 - outer.width as i32) / 2 + step,
            work.top + (room.1 - outer.height as i32) / 2 + step,
        ));

        let name = display.device_name.clone();
        let (id, hwnd) = (window.id(), view::hwnd(&window) as usize);
        let size = window.inner_size();
        let thread = thread::Builder::new()
            .name("mirror".into())
            .spawn(move || {
                let now = Instant::now();
                Worker {
                    target,
                    name,
                    id,
                    hwnd,
                    proxy,
                    asks: heard,
                    size: (size.width, size.height),
                    sized_at: now,
                    gap: gap(prefs::mirroring_fps()),
                    directly: prefs::mirrors_directly(),
                    origin: None,
                    live: None,
                    stale: false,
                    shown: false,
                    drawn: 0,
                    drawn_at: now,
                    counted: (0, now),
                    look_at: now,
                    trouble: "the display gave no picture".into(),
                }
                .run();
            })
            .map_err(|error| error.to_string())?;
        info!("Mirroring {}", display.device_name);
        Ok(Self {
            target,
            name: display.device_name.clone(),
            origin: None,
            hint: String::new(),
            window,
            asks,
            thread,
            closing: false,
            pointer: PhysicalPosition::default(),
            pressed: None,
            second: false,
        })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    /// The window, for its menu.
    pub fn hwnd(&self) -> HWND {
        view::hwnd(&self.window)
    }

    /// Draw at most `fps` pictures a second from now on; as many as the
    /// display has with none.
    pub fn set_fps(&self, fps: Option<u32>) {
        let _ = self.asks.send(Ask::Gap(gap(fps)));
    }

    /// Take the pictures from the driver where it can be, or never.
    pub fn set_directly(&self, directly: bool) {
        let _ = self.asks.send(Ask::Directly(directly));
    }

    /// Still shows the display, and isn't on its way out.
    pub fn shows(&self, target: Target) -> bool {
        self.target == target && !self.closing
    }

    pub fn show(&self) {
        if !self.closing {
            self.window.set_visible(true);
            self.focus();
        }
    }

    pub fn focus(&self) {
        self.window.set_minimized(false);
        self.window.focus_window();
    }

    /// The display came back under this name.
    pub fn rename(&mut self, device_name: String) {
        self.name = device_name;
        self.retitle();
    }

    /// How to bring the pointer back, as the title says it.
    pub fn set_hint(&mut self, hint: String) {
        self.hint = hint;
        self.retitle();
    }

    /// Where its pictures come from now.
    pub fn set_origin(&mut self, origin: Origin) {
        self.origin = Some(origin);
        self.retitle();
    }

    pub fn origin(&self) -> Option<&Origin> {
        self.origin.as_ref()
    }

    fn retitle(&self) {
        let direct = self.origin.as_ref().is_some_and(|origin| origin.direct);
        self.window
            .set_title(&title(&self.name, direct, &self.hint));
    }

    /// The way back for a pointer at `at`, when that's on the display: to
    /// where the mirror shows it. The mirror becomes the active window, as
    /// Windows lets no program move the pointer while one with more rights
    /// is, and a game may be holding it in its own.
    pub fn bring_back(&self, at: Point) -> Option<Jump> {
        // Hidden until its first picture, and on its way out.
        if self.closing || self.window.is_visible() == Some(false) {
            return None;
        }
        let display = self.display()?;
        if !display.contains(at) {
            return None;
        }
        self.window.set_minimized(false);
        let to = display.across(at, &self.picture(&display)?)?;
        // Not winit's: it presses Alt to be let, and the hotkey is being held.
        // SAFETY: a live window; Windows lets the program whose hotkey was
        // pressed do it.
        unsafe { SetForegroundWindow(view::hwnd(&self.window)) };
        Some(Jump::new(at, to))
    }

    /// The other way, from the picture to the display.
    fn jump(&self) -> Option<Jump> {
        let at = pointer::position()?;
        let display = self.display()?;
        let to = self.picture(&display)?.across(at, &display)?;
        Some(Jump::new(at, to))
    }

    /// The display's place on the desktop.
    fn display(&self) -> Option<Area> {
        view::screen(&self.name).map(|screen| screen.area.into())
    }

    /// Where on the desktop the window shows the display, without the black
    /// round it.
    fn picture(&self, display: &Area) -> Option<Area> {
        let (corner, size) = (self.window.inner_position().ok()?, self.window.inner_size());
        if size.width == 0 || size.height == 0 {
            return None;
        }
        let (x, y, width, height) = painter::fit(
            (display.width as u32, display.height as u32),
            (size.width, size.height),
        );
        Some(Area {
            left: corner.x + x as i32,
            top: corner.y + y as i32,
            width: width as i32,
            height: height as i32,
        })
    }

    /// Save what the display shows to `path`; a [`UserEvent::Shot`] follows.
    pub fn shoot(&self, path: PathBuf) {
        let _ = self.asks.send(Ask::Shot(path));
    }

    /// Hide the window and stop its thread, which says when it's done with
    /// the window: true when it already is, and the window can go.
    pub fn close(&mut self) -> bool {
        self.closing = true;
        self.window.set_visible(false);
        self.asks.send(Ask::Stop).is_err()
    }

    pub fn is_running(&self) -> bool {
        !self.thread.is_finished()
    }

    pub fn on_event(&mut self, event: &WindowEvent) -> Answer {
        match event {
            WindowEvent::CloseRequested => return Answer::Close,
            WindowEvent::Resized(size) => {
                let _ = self.asks.send(Ask::Size(size.width, size.height));
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                match &event.logical_key {
                    Key::Named(NamedKey::F11) if !event.repeat => self.toggle_full_screen(),
                    Key::Character(key) if !event.repeat && key.eq_ignore_ascii_case("f") => {
                        self.toggle_full_screen();
                    }
                    Key::Named(NamedKey::Escape) => self.window.set_fullscreen(None),
                    _ => {}
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.pointer = *position,
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => self.second = self.is_second_click(),
                // Not before: the button would come up on the display.
                ElementState::Released if std::mem::take(&mut self.second) => {
                    return self.jump().map_or(Answer::Nothing, Answer::Jump);
                }
                ElementState::Released => {}
            },
            // As Windows' own context menus, when the button comes up.
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Right,
                ..
            } => return Answer::Menu,
            _ => {}
        }
        Answer::Nothing
    }

    fn toggle_full_screen(&self) {
        self.window.set_fullscreen(match self.window.fullscreen() {
            Some(_) => None,
            None => Some(Fullscreen::Borderless(None)),
        });
    }

    /// This press and the one before it make a double click, by Windows' own
    /// time and distance for one.
    fn is_second_click(&mut self) -> bool {
        // SAFETY: plain queries.
        let (time, reach) = unsafe {
            (
                GetDoubleClickTime(),
                f64::from(GetSystemMetrics(SM_CXDOUBLECLK)),
            )
        };
        let (now, here) = (Instant::now(), self.pointer);
        let second = self.pressed.is_some_and(|(at, there)| {
            now - at <= Duration::from_millis(u64::from(time))
                && (here.x - there.x).abs() <= reach
                && (here.y - there.y).abs() <= reach
        });
        // A third press starts another pair.
        self.pressed = (!second).then_some((now, here));
        second
    }
}

/// The mirror's thread hears here that displays changed, `data` being the
/// [`Sender`] it's told by.
///
/// Windows 10 loses where the picture goes in a window whenever they do, and
/// draws it from the frame's corner, cut off. Moving the window puts it right,
/// and a pixel over and back at once goes unseen.
unsafe extern "system" fn on_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let asks = data as *mut Sender<Ask>;
    let mut at = RECT::default();
    // SAFETY: the window this message is for; `at` takes its place; `asks` is
    // `Mirror::open`'s, alive until the window's last message.
    unsafe {
        if message == WM_DISPLAYCHANGE {
            let _ = (*asks).send(Ask::Look);
            if GetWindowRect(hwnd, &mut at) != 0 {
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                for left in [at.left + 1, at.left] {
                    SetWindowPos(hwnd, null_mut(), left, at.top, 0, 0, flags);
                }
            }
        }
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(on_message), HOOK_ID);
            drop(Box::from_raw(asks));
        }
    }
    // SAFETY: passing the message on, as a subclass must.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// The screen a mirror of `device_name` opens on: the one under the pointer,
/// or where that's the display itself, another, the primary one first.
fn screen_for(device_name: &str) -> Option<view::Place> {
    let under = view::place(view::cursor_monitor());
    let is_other = |place: &view::Place| place.name != device_name;
    if under.as_ref().is_some_and(is_other) {
        return under;
    }
    std::iter::once(view::primary_monitor())
        .chain(view::monitors())
        .filter_map(view::place)
        .find(is_other)
        .or(under)
}

/// v1's title, whether the pictures come straight from the driver, and how to
/// bring the pointer back. In English but for the last, as v1's was.
fn title(name: &str, direct: bool, hint: &str) -> String {
    let source = if direct { " [Direct frames]" } else { "" };
    format!("Mirror - {name}{source} - {hint}")
}

/// The size a mirror's window opens with, in pixels: the display's shape,
/// [`LONGER`] on its longer side, and within nine tenths of the screen.
fn window_size(display: (u32, u32), scale: f32, room: (i32, i32)) -> (u32, u32) {
    let (width, height) = match display {
        (0, _) | (_, 0) => (16.0, 9.0),
        (width, height) => (width as f32, height as f32),
    };
    let by = (LONGER * scale / width.max(height))
        .min(room.0 as f32 * 0.9 / width)
        .min(room.1 as f32 * 0.9 / height);
    (
        (width * by).round().max(1.0) as u32,
        (height * by).round().max(1.0) as u32,
    )
}

/// The least time from one picture to the next, for at most `fps` a second;
/// none with no most.
fn gap(fps: Option<u32>) -> Duration {
    fps.filter(|fps| *fps > 0)
        .map_or(Duration::ZERO, |fps| Duration::from_secs(1) / fps)
}

/// The thread's side: it watches the display and draws on the window.
struct Worker {
    target: Target,
    /// The display's name when last watched, `\\.\DISPLAYn`.
    name: String,
    id: WindowId,
    hwnd: usize,
    proxy: EventLoopProxy<UserEvent>,
    asks: Receiver<Ask>,
    /// The window's size, none while it's minimized.
    size: (u32, u32),
    sized_at: Instant,
    /// The least time from one picture to the next.
    gap: Duration,
    /// Take the pictures from the driver where it can be.
    directly: bool,
    /// Where they come from, as last told.
    origin: Option<Origin>,
    live: Option<Live>,
    /// The window doesn't show what's known of the display.
    stale: bool,
    /// The window has had a picture.
    shown: bool,
    drawn: u64,
    drawn_at: Instant,
    /// The pictures drawn by the last change of the gap, and when.
    counted: (u64, Instant),
    /// When to look for the display again, while it isn't watched.
    look_at: Instant,
    /// Why it last couldn't be.
    trouble: String,
}

/// The display being watched and the window's buffers, on one device.
struct Live {
    screen: Screen,
    painter: Painter,
    gfx: Gfx,
    /// The window takes another frame.
    turn: bool,
}

impl Live {
    /// On the output's GPU, in place of `old` on another. Its device comes
    /// first, as it can take a second: until then the window keeps its picture.
    fn new(output: &Output, hwnd: usize, old: Option<Self>) -> Result<Self, String> {
        let failed = |error| capture::why(&error);
        let screen = Screen::open(output).map_err(failed)?;
        let painter = Painter::new(&screen.device).map_err(failed)?;
        if let Some(old) = old {
            old.gfx.close();
        }
        let hwnd = windows::Win32::Foundation::HWND(hwnd as _);
        let gfx = Gfx::paced(screen.device.clone(), screen.context.clone(), hwnd)?;
        Ok(Self {
            screen,
            painter,
            gfx,
            turn: false,
        })
    }

    /// Wait for the window to take another frame, once for each.
    fn take_turn(&mut self) -> bool {
        self.turn = self.turn || self.gfx.wait(STILL);
        self.turn
    }
}

impl Worker {
    fn run(mut self) {
        let opened = Instant::now();
        let why = self.follow_until_stopped(opened);
        if why.is_none() {
            let seconds = opened.elapsed().as_secs_f32();
            let (name, drawn) = (&self.name, self.drawn);
            info!("The mirror of {name} closed: {drawn} pictures in {seconds:.1} s");
        }
        // Off the window before the app lets it go.
        self.live = None;
        self.tell(News::Ended(why));
    }

    /// Until the window stops it, or there's no first picture: then why.
    fn follow_until_stopped(&mut self, opened: Instant) -> Option<String> {
        loop {
            let rest = self.rest();
            match self.asks.recv_timeout(rest) {
                Ok(Ask::Stop) | Err(RecvTimeoutError::Disconnected) => return None,
                Ok(Ask::Size(width, height)) => {
                    self.resize((width, height));
                    continue;
                }
                Ok(Ask::Shot(path)) => {
                    self.shoot(path);
                    continue;
                }
                Ok(Ask::Gap(gap)) => {
                    let (drawn, since) = self.counted;
                    let seconds = since.elapsed().as_secs_f32();
                    info!(
                        "The mirror of {} drew {:.1} pictures a second in {seconds:.1} s; \
                         now at most one each {} ms",
                        self.name,
                        (self.drawn - drawn) as f32 / seconds.max(0.001),
                        gap.as_millis()
                    );
                    self.counted = (self.drawn, Instant::now());
                    self.gap = gap;
                    continue;
                }
                Ok(Ask::Directly(directly)) => {
                    self.directly = directly;
                    // Watched anew, the driver asked again where it refused.
                    if let Some(live) = &mut self.live {
                        live.screen.refused = None;
                        live.screen.disconnect();
                    }
                    self.look_at = Instant::now();
                    continue;
                }
                Ok(Ask::Look) => {
                    self.look_again();
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !self.shown && opened.elapsed() > OPENING {
                return Some(std::mem::take(&mut self.trouble));
            }
            if !self.is_minimized() {
                self.connect();
                self.follow();
                self.draw();
            }
        }
    }

    fn tell(&self, news: News) {
        let _ = self.proxy.send_event(UserEvent::Mirror(self.id, news));
    }

    fn is_minimized(&self) -> bool {
        self.size.0 == 0 || self.size.1 == 0
    }

    /// The display, while it's being watched.
    fn watched(&mut self) -> Option<&mut Live> {
        self.live.as_mut().filter(|live| live.screen.is_connected())
    }

    /// How long there's nothing to do but hear the window.
    fn rest(&mut self) -> Duration {
        if self.is_minimized() {
            return Duration::MAX;
        }
        let now = Instant::now();
        if self.stale && self.live.is_some() {
            Duration::ZERO
        } else if self.watched().is_none() {
            self.look_at.saturating_duration_since(now)
        } else {
            (self.drawn_at + self.gap).saturating_duration_since(now)
        }
    }

    fn resize(&mut self, size: (u32, u32)) {
        self.size = size;
        self.sized_at = Instant::now();
        self.stale = true;
        self.look_at = self.sized_at;
        // Minimized, it watches nothing and costs nothing.
        if self.is_minimized()
            && let Some(live) = &mut self.live
        {
            live.screen.disconnect();
        }
    }

    /// Watch the display, where it isn't being watched and it's time to look.
    fn connect(&mut self) {
        let now = Instant::now();
        if self.watched().is_some() || now < self.look_at {
            return;
        }
        self.look_at = now + AGAIN;
        let Some((name, output)) = self.find() else {
            self.trouble = "the display is not on the desktop".into();
            self.look_at = now + GONE;
            if let Some(live) = &mut self.live {
                // The driver may be another by the time it's back.
                live.screen.refused = None;
                // Black until then.
                if live.screen.picture.take().is_some() {
                    info!("{} is gone", self.name);
                    self.stale = true;
                }
            }
            return;
        };
        if let Err(why) = self.watch(&output) {
            if self.trouble != why {
                info!("Can't watch {name} now ({why})");
            }
            self.trouble = why;
            return;
        }
        self.rename(name);
    }

    /// The display's name and output while it's on the desktop, by its driver
    /// and index: it can come back under another name.
    fn find(&self) -> Option<(String, Output)> {
        let display = app::find(self.target)?;
        let output = Output::find(&display.device_name)?;
        Some((display.device_name, output))
    }

    fn rename(&mut self, name: String) {
        if self.name != name {
            self.tell(News::Named(name.clone()));
            self.name = name;
        }
    }

    /// The displays changed. Duplication ends where this one did, and it's
    /// then looked for anew; the driver's pictures go on through that, so it
    /// is here.
    fn look_again(&mut self) {
        if !self.watched().is_some_and(|live| live.screen.is_direct()) {
            return;
        }
        let found = self.find();
        let Some(live) = &mut self.live else {
            return;
        };
        match found {
            Some((name, output)) if output.gpu == live.screen.gpu => {
                self.stale |= live.screen.watch_as(output);
                self.rename(name);
            }
            // Off the desktop, or on another GPU.
            _ => {
                live.screen.disconnect();
                self.look_at = Instant::now();
            }
        }
    }

    fn watch(&mut self, output: &Output) -> Result<(), String> {
        // All of it is one GPU's: on another, or after a reset, it starts over.
        let old = self
            .live
            .take_if(|live| live.screen.gpu != output.gpu || live.screen.is_lost());
        let live = match &mut self.live {
            Some(live) => live,
            none => {
                // Black at once: new buffers are blank till drawn on.
                self.stale = true;
                none.insert(Live::new(output, self.hwnd, old)?)
            }
        };
        if self.directly && self.target.driver == DriverKind::Idd && live.screen.refused.is_none() {
            let connected = live.screen.connect_driver(output, self.target.index);
            if connected == Err(NoFrames::Gone) {
                return Err("the display is changing".into());
            }
        }
        if !live.screen.is_connected() {
            live.screen
                .connect(output)
                .map_err(|error| capture::why(&error))?;
        }
        let origin = Origin {
            direct: live.screen.is_direct(),
            refused: live.screen.refused.clone(),
        };
        if self.origin.as_ref() != Some(&origin) {
            info!(
                "The pictures of {} come {}{}",
                self.name,
                if origin.direct {
                    "from the driver"
                } else {
                    "by desktop duplication"
                },
                origin
                    .refused
                    .as_ref()
                    .map(|why| format!(", the driver's not to be had ({why:?})"))
                    .unwrap_or_default()
            );
            self.tell(News::From(origin.clone()));
            self.origin = Some(origin);
        }
        Ok(())
    }

    /// Take in what changed on the display, waiting a moment for it.
    fn follow(&mut self) {
        let lost = self.drawn_at.elapsed() > TAKEN;
        let resizing = self.sized_at.elapsed() < RESIZING.1;
        let Some(live) = self.live.as_mut().filter(|live| live.screen.is_connected()) else {
            return;
        };
        // The window's turn first, so what's then drawn is the newest there is.
        if !live.take_turn() {
            if !lost {
                return;
            }
            self.stale = true;
        }
        let timeout = match (self.stale, resizing) {
            (true, _) => 0,
            (_, true) => RESIZING.0,
            _ => STILL,
        };
        match live.screen.next(timeout) {
            Ok(changed) => self.stale |= changed,
            // Looked for again at once, or a moment after the last look:
            // while a mode changes it's lost several times in a row.
            Err(error) => {
                live.screen.disconnect();
                debug!("Lost sight of {} ({})", self.name, error.message());
            }
        }
    }

    fn draw(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        let Some(live) = &mut self.live else {
            return;
        };
        let drawn = live.screen.picture.is_some();
        // The window shows with its first picture, and nothing before it.
        if !drawn && !self.shown {
            return;
        }
        live.take_turn();
        if live.gfx.size() != self.size {
            live.gfx.resize(self.size.0, self.size.1);
        }
        let Some(target) = live.gfx.target() else {
            return;
        };
        live.painter.draw(
            &live.screen.context,
            target,
            live.gfx.size(),
            live.screen.picture.as_ref(),
            Some(&live.screen.pointer),
        );
        // Refused with no room for it, as when covered: drawn again later.
        let presented = live.gfx.present();
        live.turn = false;
        self.drawn += u64::from(presented);
        self.drawn_at = Instant::now();
        if drawn && presented && !self.shown {
            self.shown = true;
            self.tell(News::Drawn);
        }
    }

    /// Windows lets a process watch a display once, so while it's mirrored,
    /// its screenshots are the mirror's to take.
    fn shoot(&mut self, path: PathBuf) {
        let shot = self.develop();
        let proxy = self.proxy.clone();
        // Packing a PNG takes longer than a frame.
        thread::spawn(move || {
            let saved = shot
                .and_then(|(width, height, rgba)| screenshot::save(&path, width, height, &rgba))
                .map(|()| path);
            let _ = proxy.send_event(UserEvent::Shot(saved));
        });
    }

    fn develop(&mut self) -> Result<(u32, u32, Vec<u8>), String> {
        // Minimized, it wasn't watching.
        self.look_at = Instant::now();
        self.connect();
        let minimized = self.is_minimized();
        let trouble = self.trouble.clone();
        let live = self.watched().ok_or(trouble)?;
        let shot = live
            .screen
            .settle()
            .and_then(|()| screenshot::develop(&live.screen, &live.painter));
        if minimized {
            live.screen.disconnect();
        }
        self.stale = true;
        shot
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_in_the_displays_shape() {
        let room = (1920, 1040);
        // v1's size, then at 150%.
        assert_eq!(window_size((1920, 1080), 1.0, room), (960, 540));
        assert_eq!(window_size((2560, 1440), 1.5, room), (1440, 810));
        assert_eq!(window_size((3440, 1440), 1.0, room), (960, 402));
        // Upright, its height is the longer side, and the screen's bounds it.
        assert_eq!(window_size((1080, 1920), 1.0, room), (527, 936));
        assert_eq!(window_size((1080, 1920), 1.0, (2560, 1400)), (540, 960));
        // A mode not known yet.
        assert_eq!(window_size((0, 0), 1.0, room), (960, 540));
    }

    #[test]
    fn the_title_says_when_the_frames_are_direct() {
        let hint = "Ctrl+Alt+Z brings the cursor back";
        assert_eq!(
            title(r"\\.\DISPLAY5", false, hint),
            r"Mirror - \\.\DISPLAY5 - Ctrl+Alt+Z brings the cursor back"
        );
        assert_eq!(
            title(r"\\.\DISPLAY5", true, hint),
            r"Mirror - \\.\DISPLAY5 [Direct frames] - Ctrl+Alt+Z brings the cursor back"
        );
    }

    #[test]
    fn paces_pictures_by_the_most_a_second() {
        assert_eq!(gap(None), Duration::ZERO);
        assert_eq!(gap(Some(0)), Duration::ZERO);
        assert_eq!(gap(Some(60)), Duration::from_secs(1) / 60);
        assert_eq!(gap(Some(30)), Duration::from_secs(1) / 30);
    }
}

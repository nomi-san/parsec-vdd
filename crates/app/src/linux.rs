//! The app on Linux, for KDE Plasma's own virtual displays: one event loop
//! for the life of the process, holding the window while it's open, and a
//! thread beside it with the tray ([`desk`]). The displays are the background
//! `vdd`'s to keep, never the app's.

mod desk;
mod fonts;
mod menus;
mod notice;
mod popup;
mod prefs;
mod shot;
mod view;

use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};
use vdd_core::settings::Settings;
use vdd_core::{Driver, Error, ModeChange, VirtualDisplay};
use vdd_kwin::{Kwin, LONGEST_NAME, modes, valid_name};
use vdd_session::{Picture, logfile};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::startup_notify::{EventLoopExtStartupNotify, reset_activation_token_env};
use winit::window::WindowId;

use crate::ask::{Ask, AskAction, Words};
use crate::home::{self, Action, Adder, Model};
use crate::i18n::{self, t, t1};
use desk::{Desk, News, Order};
use menus::{Pick, Standing, TrayPick};
use popup::{Outcome, Popup};
use view::View;

const TITLE: &str = concat!("ParsecDisplay v", env!("CARGO_PKG_VERSION"));
/// The app's name to the desktop and on its bus: that of its `.desktop` file.
const APP: &str = "io.github.nomi_san.ParsecDisplay";
const REPOSITORY: &str = "https://github.com/nomi-san/parsec-vdd";
/// How long KWin may take to be back after a crash.
const KWIN_WITHIN: Duration = Duration::from_secs(10);
/// The most characters a mode has: `7680x4320@480`, and some spaces.
const LONGEST_MODE: usize = 20;

#[derive(Debug)]
enum UserEvent {
    News(News),
    /// Something a person asked for ended.
    Done(What, Result<(), String>),
}

/// What was asked for, by what comes after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Added,
    Removed,
    /// From a menu.
    Changed,
    /// From the box, which closes when it's done.
    Asked,
    Pictured,
}

pub fn run() -> i32 {
    let silent = std::env::args().any(|arg| arg == "-silent");
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
    let bus = match desk::claim(token.as_deref()) {
        Ok(Some(bus)) => bus,
        Ok(None) => return 0,
        Err(fault) => {
            eprintln!("ParsecDisplay needs a desktop: {fault}.");
            return 1;
        }
    };
    logfile::install("app.log");
    info!("{TITLE}");
    i18n::set(prefs::language());
    prefs::refresh_run_on_startup();

    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("ParsecDisplay needs a desktop on Wayland: {error}.");
            return 1;
        }
    };
    let proxy = event_loop.create_proxy();
    let tell = proxy.clone();
    let desk = Desk::start(bus, TITLE, icon(), move |news| {
        let _ = tell.send_event(UserEvent::News(news));
    });
    let desk = match desk {
        Ok(desk) => desk,
        Err(error) => {
            eprintln!("ParsecDisplay can't start: {error}.");
            return 1;
        }
    };
    let mut app = App::new(proxy, desk, !silent);
    let ended = event_loop.run_app(&mut app);
    let Err(error) = ended else {
        info!("ParsecDisplay exits");
        return 0;
    };
    // KWin took the window's connection with it. It comes back by itself after
    // a crash, and so does the app.
    warn!("The desktop is gone ({error})");
    let open = app.view.is_some();
    drop(app);
    again(open)
}

/// Start this program anew once there is a KWin again, its window too where
/// one was open; not when the person signed out.
fn again(open: bool) -> i32 {
    use std::os::unix::process::CommandExt;
    let deadline = Instant::now() + KWIN_WITHIN;
    while vdd_kwin::KWin::connect().is_err() {
        if Instant::now() > deadline {
            info!("The session is over");
            return 0;
        }
        thread::sleep(Duration::from_millis(250));
    }
    info!("The desktop is back: starting again");
    let program = std::env::current_exe().unwrap_or_else(|_| "ParsecDisplay".into());
    let silent = (!open).then_some("-silent");
    let error = Command::new(program).args(silent).exec();
    warn!("Can't start again: {error}");
    1
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    desk: Desk,
    open_at_start: bool,
    /// KWin's version, which stays while it runs.
    version: Option<String>,
    model: Model,
    /// What the tray's menu last showed.
    standing: Option<Standing>,
    /// Adding a display, or removing one from the tray: the first one takes a
    /// moment.
    busy: bool,
    view: Option<View>,
    /// A display's menu, while it's open.
    popup: Option<(VirtualDisplay, Popup<Pick>)>,
    /// A box that asks for a name or a mode, likewise.
    asking: Option<(VirtualDisplay, Asked, Ask)>,
    /// A message, until it's read.
    notice: Option<String>,
}

/// What the box asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Name,
    /// With the display's one rate, where it has no other.
    Mode {
        only_rate: Option<u32>,
    },
}

impl App {
    fn new(proxy: EventLoopProxy<UserEvent>, desk: Desk, open_at_start: bool) -> Self {
        Self {
            proxy,
            desk,
            open_at_start,
            version: None,
            model: Model::default(),
            standing: None,
            busy: false,
            view: None,
            popup: None,
            asking: None,
            notice: None,
        }
    }

    /// Open the window. One that is open is closed first: a new one comes to
    /// the front, which no window can do by itself.
    fn show(&mut self, event_loop: &ActiveEventLoop, token: Option<String>) {
        self.view = None;
        self.popup = None;
        match View::new(event_loop, token) {
            Ok(view) => self.view = Some(view),
            Err(error) => {
                warn!("Can't open the window ({error})");
                self.desk.ask(Order::Say(error));
            }
        }
    }

    fn close(&mut self) {
        self.view = None;
        self.popup = None;
        self.asking = None;
        self.notice = None;
    }

    /// Tell the person: in the window, or by the desktop where there is none.
    fn say(&mut self, words: String) {
        if self.view.is_some() {
            self.notice = Some(words);
            self.redraw();
        } else {
            self.desk.ask(Order::Say(words));
        }
    }

    fn redraw(&self) {
        if let Some(view) = &self.view {
            view.request_redraw();
        }
    }

    /// Look at KWin's displays and the settings again; the window and the
    /// tray's menu follow.
    fn refresh(&mut self) {
        let displays = Kwin.displays();
        let adds = displays.is_ok();
        if self.version.is_none() || !adds {
            self.version = Kwin.status().version;
        }
        let hint = match &displays {
            Ok(_) => "t_hint_add_display_first".into(),
            Err(error) => error.to_string().into(),
        };
        let model = Model {
            displays: displays.unwrap_or_default(),
            label: match &self.version {
                Some(version) => format!("KWin {version}"),
                None => "KWin".into(),
            },
            adder: Adder {
                words: "t_add_display",
                action: (adds && !self.busy).then_some(Action::Add),
                why_not: None,
                hint,
            },
        };
        let settings = Settings::load();
        let standing = Standing {
            adds: adds && !self.busy,
            any: !model.displays.is_empty() && !self.busy,
            startup: prefs::run_on_startup(),
            restore: settings.restore,
            fallback: settings.fallback,
            keep_screen_on: prefs::keep_screen_on(),
        };
        if self.standing != Some(standing) {
            self.standing = Some(standing);
            self.desk.ask(Order::Menu(menus::tray(standing)));
        }
        if self.model != model {
            self.model = model;
            // What they are about may be gone.
            let there = |display: &VirtualDisplay| {
                let mut all = self.model.displays.iter();
                all.any(|one| one.index == display.index)
            };
            if self.popup.as_ref().is_some_and(|(one, _)| !there(one)) {
                self.popup = None;
            }
            if self.asking.as_ref().is_some_and(|(one, ..)| !there(one)) {
                self.asking = None;
            }
            self.redraw();
        }
    }

    /// Do something of KWin's or `vdd`'s on a thread of its own, as it may
    /// take a moment.
    fn work(&self, what: What, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            let _ = proxy.send_event(UserEvent::Done(what, job()));
        });
    }

    fn done(&mut self, what: What, ended: Result<(), String>) {
        if matches!(what, What::Added | What::Removed) {
            self.busy = false;
        }
        if what == What::Asked
            && let Some((_, _, ask)) = &mut self.asking
        {
            ask.busy = false;
            if ended.is_ok() {
                self.asking = None;
            }
        }
        if let Err(why) = ended {
            warn!("{what:?}: {why}");
            let key = match what {
                What::Added => "t_msg_failed_to_add_display",
                What::Removed => "t_msg_failed_to_remove_display",
                What::Changed | What::Asked => "t_msg_not_changed",
                What::Pictured => "t_msg_no_screenshot",
            };
            let words = t1(key, &why);
            // Some say what failed, and not why.
            let words = if words.contains(&why) {
                words
            } else {
                format!("{words}\n\n{why}")
            };
            self.say(words);
        }
        self.refresh();
        self.redraw();
    }

    fn add(&mut self) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.refresh();
        self.work(What::Added, || {
            let number = Kwin.add(None).map_err(|error| match error {
                Error::Full(limit) => t1("t_msg_exceeded_display_limit", limit),
                error => words(error),
            })?;
            info!("Added display {number}");
            // So that it's back after the next sign-in.
            prefs::serve();
            Ok(())
        });
    }

    fn remove_last(&mut self) {
        let Some(last) = self.model.displays.last().cloned() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.refresh();
        self.work(What::Removed, move || {
            Kwin.remove(last.index).map_err(words)
        });
    }

    /// What the page asked for.
    fn on_action(&mut self, action: Action) {
        match action {
            // What lies over the page first, then the window.
            Action::Close => {
                let over = self.notice.take().is_some() || self.asking.take().is_some();
                if !over {
                    self.close();
                }
                self.redraw();
            }
            Action::Drag => {
                if let Some(view) = &mut self.view {
                    view.drag();
                }
            }
            Action::Tile(at) => self.open_menu(at),
            Action::DriverInfo => {
                let status = Kwin.status();
                let version = status.version.as_deref().unwrap_or("?");
                let status = format!("KWin {version}\n\n{}: {}", t("t_status"), status.state);
                self.say(status);
            }
            Action::Repository => open(Path::new(REPOSITORY)),
            Action::DisplaySettings => {
                let mut settings = Command::new("systemsettings");
                if let Err(error) = settings.arg("kcm_kscreen").stdin(Stdio::null()).spawn() {
                    warn!("Can't open System Settings ({error})");
                }
            }
            Action::Sync => self.refresh(),
            Action::Add => self.add(),
        }
    }

    fn open_menu(&mut self, at: usize) {
        let Some(display) = self.model.displays.get(at).cloned() else {
            return;
        };
        let offer = match Kwin.offer(&display) {
            Ok(offer) => offer,
            Err(error) => return self.say(error.to_string()),
        };
        let tile = home::tile_rects(self.model.displays.len())[at].center();
        let pointer = self.view.as_ref().and_then(View::pointer);
        let menu = menus::display(&display, &offer);
        self.popup = Some((display, Popup::new(menu, pointer.unwrap_or(tile))));
        self.redraw();
    }

    /// A pick in a display's menu.
    fn on_pick(&mut self, display: VirtualDisplay, pick: Pick) {
        let mode = |size, hz| ModeChange { size, hz };
        match pick {
            Pick::Size(width, height) => self.set_mode(display, mode(Some((width, height)), None)),
            Pick::Rate(hz) => self.set_mode(display, mode(None, Some(hz))),
            Pick::Turn(to) => self.work(What::Changed, move || {
                Kwin.turn(&display, to).map_err(words)
            }),
            Pick::Primary => self.work(What::Changed, move || {
                Kwin.make_primary(&display).map_err(words)
            }),
            Pick::Screenshot => self.work(What::Pictured, move || {
                let path = shot::take(&display)?;
                info!("Saved {}", path.display());
                Ok(())
            }),
            Pick::Remove => self.work(What::Removed, move || {
                Kwin.remove(display.index).map_err(words)
            }),
            Pick::Rename => {
                let name = display.monitor_name.clone().unwrap_or_default();
                let ask = Ask::new(&name, LONGEST_NAME, true);
                self.asking = Some((display, Asked::Name, ask));
            }
            Pick::Custom => {
                let only_rate = Kwin.offer(&display).ok().and_then(|offer| offer.only_rate);
                let mode = display.mode.unwrap_or(modes::FIRST);
                let size = format!("{}x{}", mode.width, mode.height);
                let text = match only_rate {
                    Some(_) => size,
                    None => format!("{size}@{}", mode.hz),
                };
                let ask = Ask::new(&text, LONGEST_MODE, true);
                self.asking = Some((display, Asked::Mode { only_rate }, ask));
            }
        }
        self.redraw();
    }

    fn set_mode(&self, display: VirtualDisplay, change: ModeChange) {
        self.work(What::Changed, move || {
            Kwin.set_mode(&display, change).map_err(words)
        });
    }

    /// Do what the box asked for.
    fn apply(&mut self) {
        let Some((display, asked, ask)) = &mut self.asking else {
            return;
        };
        if ask.busy {
            return;
        }
        let display = display.clone();
        let job: Box<dyn FnOnce() -> Result<(), Error> + Send> = match asked {
            Asked::Name => {
                let Ok(name) = typed_name(&ask.text) else {
                    return;
                };
                Box::new(move || Kwin.rename(&display, name.as_deref()))
            }
            Asked::Mode { only_rate } => {
                let Some(change) = typed_mode(&ask.text, &display, *only_rate) else {
                    return;
                };
                Box::new(move || Kwin.set_mode(&display, change))
            }
        };
        ask.busy = true;
        self.work(What::Asked, move || job().map_err(words));
        self.redraw();
    }

    fn on_tray(&mut self, event_loop: &ActiveEventLoop, pick: TrayPick) {
        let settings = Settings::load();
        match pick {
            TrayPick::Title => self.show(event_loop, None),
            TrayPick::Add => self.add(),
            TrayPick::RemoveLast => self.remove_last(),
            TrayPick::Startup => prefs::set_run_on_startup(!prefs::run_on_startup()),
            TrayPick::Restore => self.set("restore", !settings.restore),
            TrayPick::Fallback => self.set("fallback", !settings.fallback),
            TrayPick::KeepScreenOn => {
                let on = !prefs::keep_screen_on();
                prefs::set_keep_screen_on(on);
                self.desk.ask(Order::KeepScreenOn(on));
            }
            TrayPick::Language(code) => {
                i18n::set(code);
                prefs::set_language(code);
                if let Some(view) = &self.view {
                    view.refresh_fonts();
                }
                // Every word in the tray's menu is another now.
                self.standing = None;
            }
            TrayPick::Exit => event_loop.exit(),
        }
        self.refresh();
    }

    /// Set one of `vdd`'s settings, and see to a `vdd` that acts on it.
    fn set(&self, key: &str, on: bool) {
        prefs::set(key, on);
        if on {
            thread::spawn(prefs::serve);
        }
    }

    fn draw(&mut self) {
        let Some(mut view) = self.view.take() else {
            return;
        };
        let mut actions = Vec::new();
        let mut asked = Vec::new();
        let mut picked = Outcome::Open;
        let mut read = false;
        let (model, popup) = (&self.model, &mut self.popup);
        let (asking, notice) = (&mut self.asking, &self.notice);
        view.draw(|ui, textures| {
            let covered = asking.is_some() || notice.is_some();
            home::show(ui, textures, model, covered, &mut actions);
            if let Some((display, what, ask)) = asking {
                let words = what.words(display, &ask.text);
                ask.show(ui, words, &mut asked);
            }
            if let Some((_, popup)) = popup {
                picked = popup.show(ui);
            }
            if let Some(notice) = notice {
                read |= notice::show(ui, notice);
            }
            home::close(ui, &mut actions);
        });
        self.view = Some(view);
        if read {
            self.notice = None;
            self.redraw();
        }
        match picked {
            Outcome::Open => {}
            Outcome::Closed => {
                self.popup = None;
                self.redraw();
            }
            Outcome::Picked(pick) => {
                if let Some((display, _)) = self.popup.take() {
                    self.on_pick(display, pick);
                }
            }
        }
        for action in asked {
            match action {
                AskAction::Apply => self.apply(),
                AskAction::Cancel => {
                    self.asking = None;
                    self.redraw();
                }
            }
        }
        for action in actions {
            self.on_action(action);
        }
    }
}

impl Asked {
    fn words(self, display: &VirtualDisplay, typed: &str) -> Words {
        let number = display.number;
        match self {
            Self::Name => Words {
                title: t1("t_rename_title", number),
                hint: t("t_rename_hint_kde"),
                wrong: typed_name(typed).is_err().then(|| t("t_name_invalid_kde")),
            },
            Self::Mode { only_rate } => Words {
                title: t1("t_mode_title", number),
                hint: t(match only_rate {
                    Some(_) => "t_mode_hint_60",
                    None => "t_mode_hint",
                }),
                wrong: typed_mode(typed, display, only_rate)
                    .is_none()
                    .then(|| t("t_mode_invalid")),
            },
        }
    }
}

/// The name typed, spaces around it dropped: none for the display's own.
fn typed_name(text: &str) -> Result<Option<String>, ()> {
    let text = text.trim();
    match text {
        "" => Ok(None),
        name if valid_name(name) => Ok(Some(name.to_string())),
        _ => Err(()),
    }
}

/// The mode typed: a size, a rate or both, as `vdd set` takes them.
fn typed_mode(text: &str, display: &VirtualDisplay, only_rate: Option<u32>) -> Option<ModeChange> {
    let change = ModeChange::parse(text)?;
    let mode = change.apply(display.mode.unwrap_or(modes::FIRST));
    let rate = only_rate.is_none_or(|rate| mode.hz == rate);
    (rate && modes::valid(mode)).then_some(change)
}

fn words(error: Error) -> String {
    error.to_string()
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if cause != StartCause::Init {
            return;
        }
        self.refresh();
        if prefs::keep_screen_on() {
            self.desk.ask(Order::KeepScreenOn(true));
        }
        if self.open_at_start {
            let token = event_loop.read_token_from_env();
            // Not for what this app starts.
            reset_activation_token_env();
            self.show(event_loop, token.map(|token| token.into_raw()));
        }
    }

    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::News(News::Show { token }) => self.show(event_loop, token),
            UserEvent::News(News::Tray(pick)) => self.on_tray(event_loop, pick),
            UserEvent::News(News::Changed) => self.refresh(),
            UserEvent::News(News::Gone) => event_loop.exit(),
            UserEvent::Done(what, ended) => self.done(what, ended),
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(view) = self.view.as_mut().filter(|view| view.id() == id) else {
            return;
        };
        if matches!(event, WindowEvent::RedrawRequested) {
            self.draw();
        } else if view.on_event(&event) {
            self.close();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let at = self.view.as_ref().and_then(View::repaint_at);
        event_loop.set_control_flow(match at {
            Some(at) if at <= Instant::now() => {
                self.redraw();
                ControlFlow::Wait
            }
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }
}

/// Open a file or an address with the person's own program for it.
fn open(what: &Path) {
    let mut open = Command::new("xdg-open");
    if let Err(error) = open.arg(what).stdin(Stdio::null()).spawn() {
        warn!("Can't open {} ({error})", what.display());
    }
}

/// The app's icon for the tray, at two sizes: panels draw it at some 22 to 48
/// pixels.
fn icon() -> Vec<Picture> {
    let image = crate::assets::icon();
    let [width, height] = image.resolution();
    let halved = |picture: &Picture| {
        let (width, height) = (picture.width / 2, picture.height / 2);
        let at = |x: u32, y: u32, part: u32| {
            u32::from(picture.rgba[((y * picture.width + x) * 4 + part) as usize])
        };
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (2 * x, 2 * y)))
            .flat_map(|(x, y)| {
                (0..4).map(move |part| {
                    let four = at(x, y, part)
                        + at(x + 1, y, part)
                        + at(x, y + 1, part)
                        + at(x + 1, y + 1, part);
                    (four / 4) as u8
                })
            })
            .collect();
        Picture {
            width,
            height,
            rgba,
        }
    };
    let whole = Picture {
        width: width as u32,
        height: height as u32,
        rgba: image
            .pixels()
            .iter()
            .flat_map(|pixel| pixel.to_srgba_unmultiplied())
            .collect(),
    };
    // From 256 pixels.
    let half = halved(&halved(&whole));
    let quarter = halved(&half);
    vec![half, quarter]
}

#[cfg(test)]
mod tests {
    use super::*;
    use vdd_core::{DriverKind, Mode, Orientation};

    fn display() -> VirtualDisplay {
        VirtualDisplay {
            driver: DriverKind::Kwin,
            index: 1,
            device_name: "Virtual-ParsecDisplay-1".into(),
            number: 1,
            monitor_id: String::new(),
            active: true,
            primary: false,
            mode: Some(Mode {
                width: 1920,
                height: 1080,
                hz: 60,
            }),
            orientation: Orientation::Landscape,
            hdr: None,
            restore: None,
            monitor_name: None,
        }
    }

    #[test]
    fn reads_what_is_typed_as_a_name() {
        assert_eq!(typed_name("  "), Ok(None), "its own");
        assert_eq!(
            typed_name(" Ph\u{f2}ng kh\u{e1}ch "),
            Ok(Some("Ph\u{f2}ng kh\u{e1}ch".into()))
        );
        assert_eq!(typed_name(&"x".repeat(LONGEST_NAME + 1)), Err(()));
    }

    #[test]
    fn reads_what_is_typed_as_a_mode() {
        let one = display();
        let mode = |text: &str, only| {
            typed_mode(text, &one, only).map(|change| change.apply(one.mode.unwrap()).to_string())
        };
        assert_eq!(
            mode("1284x2778@120", None).as_deref(),
            Some("1284 x 2778 @ 120 Hz")
        );
        assert_eq!(mode("@144", None).as_deref(), Some("1920 x 1080 @ 144 Hz"));
        assert_eq!(
            mode("2560x1440", None).as_deref(),
            Some("2560 x 1440 @ 60 Hz")
        );
        for odd in ["", "wide", "100x100", "1920x1080@9999", "1920x"] {
            assert_eq!(mode(odd, None), None, "{odd:?}");
        }
        // Where there's one rate, no other is taken.
        assert!(mode("2560x1440", Some(60)).is_some());
        assert!(mode("2560x1440@60", Some(60)).is_some());
        assert_eq!(mode("2560x1440@120", Some(60)), None);
    }

    #[test]
    fn makes_the_trays_icon_small() {
        let icon = icon();
        let sizes: Vec<_> = icon.iter().map(|one| (one.width, one.height)).collect();
        assert_eq!(sizes, [(64, 64), (32, 32)]);
        for one in icon {
            assert_eq!(one.rgba.len(), (one.width * one.height * 4) as usize);
            assert!(one.rgba.chunks(4).any(|pixel| pixel[3] == 255));
        }
    }
}

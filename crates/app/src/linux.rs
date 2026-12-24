//! The app on Linux, for the desktop's own virtual displays: one event loop
//! for the life of the process, holding the window while it's open, and a
//! thread beside it with the tray ([`desk`]). The displays are the background
//! `vdd`'s to keep, never the app's.

mod desk;
mod desktop_file;
mod fonts;
mod icon;
mod link;
mod menus;
mod notice;
mod popup;
mod prefs;
mod shot;
mod touch;
mod view;

use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};
use vdd_core::settings::Settings;
use vdd_core::{DeviceState, DriverKind, Error, ModeChange, VirtualDisplay};
use vdd_desktop::{About, Desktop, LONGEST_NAME, Watch, modes, valid_name};
use vdd_session::logfile;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::startup_notify::{EventLoopExtStartupNotify, reset_activation_token_env};
use winit::window::WindowId;

use crate::ask::{Ask, AskAction, Words};
use crate::home::{self, Action, Adder, Model};
use crate::i18n::{self, t, t1};
use crate::update::{self, Newer};
use desk::{Desk, News, Order};
use menus::{Pick, Standing, TrayPick};
use popup::{Outcome, Popup};
use view::View;

const TITLE: &str = concat!("ParsecDisplay v", env!("CARGO_PKG_VERSION"));
/// The app's name to the desktop and on its bus: that of its `.desktop` file.
const APP: &str = "io.github.nomi_san.ParsecDisplay";
const REPOSITORY: &str = "https://github.com/nomi-san/parsec-vdd";
/// How long the desktop may take to be back after a crash.
const BACK_WITHIN: Duration = Duration::from_secs(10);
/// A window that is cut off within this of its opening never worked.
const AT_ONCE: Duration = Duration::from_secs(5);
/// Has Mesa draw without the graphics card, where it is set.
const SOFTWARE: &str = "LIBGL_ALWAYS_SOFTWARE";
/// The most characters a mode has: `7680x4320@480`, and some spaces.
const LONGEST_MODE: usize = 20;

#[derive(Debug)]
enum UserEvent {
    News(News),
    /// Something a person asked for ended.
    Done(What, Result<(), String>),
    /// GitHub was asked for a newer version.
    Checked(Result<Option<Newer>, String>),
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
    thread::spawn(|| {
        introduce();
        prefs::refresh_vdd();
    });

    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("ParsecDisplay needs a desktop on Wayland: {error}.");
            return 1;
        }
    };
    let proxy = event_loop.create_proxy();
    let tell = proxy.clone();
    let desk = Desk::start(bus, TITLE, icon::small(), move |news| {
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
    // It took the window's connection with it. KWin comes back by itself after
    // a crash, and so does the app.
    warn!("The desktop is gone ({error})");
    let opened = app.view.as_ref().map(View::opened);
    let at_once = opened.is_some_and(|opened| opened.elapsed() < AT_ONCE);
    drop(app);
    again(opened.is_some(), at_once)
}

/// Have GNOME, and the bars that people have on Hyprland, know the app's name
/// and icon. KDE has them from the window.
fn introduce() {
    let by_file = [DriverKind::Mutter, DriverKind::Hyprland];
    let wanted = Desktop
        .about()
        .is_ok_and(|about| by_file.contains(&about.driver));
    if wanted && let Err(error) = desktop_file::settle() {
        warn!("The desktop won't know the app's name and icon ({error})");
    }
}

/// Start this program anew once there is a desktop again, its window too where
/// one was `open`; not when the person signed out. Where that was cut off
/// `at_once` it may be for the pictures that the graphics driver hands over:
/// Hyprland takes none of VMware's. Then it draws without the graphics card,
/// and what it opens does too.
fn again(open: bool, at_once: bool) -> i32 {
    use std::os::unix::process::CommandExt;
    let deadline = Instant::now() + BACK_WITHIN;
    while Watch::open().is_err() {
        if Instant::now() > deadline {
            info!("The session is over");
            return 0;
        }
        thread::sleep(Duration::from_millis(250));
    }
    let program = vdd_session::program().unwrap_or_else(|_| "ParsecDisplay".into());
    let mut command = Command::new(program);
    command.args((!open).then_some("-silent"));
    if !at_once {
        info!("The desktop is back: starting again");
    } else if std::env::var_os(SOFTWARE).is_none() {
        info!("The window was cut off at once: starting again without the graphics card");
        command.env(SOFTWARE, "1");
    } else {
        warn!("The window was cut off at once without the graphics card too");
        eprintln!("ParsecDisplay can't show its window on this desktop.");
        return 1;
    }
    let error = command.exec();
    warn!("Can't start again: {error}");
    1
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    desk: Desk,
    open_at_start: bool,
    /// Which desktop this is, once that's known.
    about: Option<About>,
    model: Model,
    /// The tray has the app's icon, which is the way back to a window that
    /// was closed.
    in_tray: bool,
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
    notice: Option<Notice>,
    /// GitHub is being asked for a newer version.
    checking: bool,
    /// The one it had.
    newer: Option<Newer>,
}

/// A message over the page.
struct Notice {
    words: String,
    /// It tells of [`App::newer`], and offers to open its page.
    newer: bool,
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
            about: None,
            model: Model::default(),
            in_tray: false,
            standing: None,
            busy: false,
            view: None,
            popup: None,
            asking: None,
            notice: None,
            checking: false,
            newer: None,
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

    /// Close the window. Where there is no tray, as on GNOME by itself, the app
    /// ends with it; the displays stay.
    fn close(&mut self) {
        self.view = None;
        self.popup = None;
        self.asking = None;
        self.notice = None;
        give_back();
        if !self.in_tray {
            let _ = self.proxy.send_event(UserEvent::News(News::Gone));
        }
    }

    /// Tell the person: in the window, or by the desktop where there is none.
    fn say(&mut self, words: String) {
        if self.view.is_some() {
            let newer = false;
            self.notice = Some(Notice { words, newer });
            self.redraw();
        } else {
            self.desk.ask(Order::Say(words));
        }
    }

    /// See whether GitHub has a newer version, or let the person see.
    fn check_update(&mut self) {
        if !update::can_check() {
            open(Path::new(update::RELEASES));
            return;
        }
        if self.checking {
            return;
        }
        self.checking = true;
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            let _ = proxy.send_event(UserEvent::Checked(update::check()));
        });
    }

    /// Show the newer version's page.
    fn open_newer(&self) {
        if let Some(newer) = &self.newer {
            open(Path::new(&newer.page()));
        }
    }

    fn update_checked(&mut self, found: Result<Option<Newer>, String>) {
        self.checking = false;
        match found {
            Ok(Some(newer)) => {
                let words = t1("t_msg_update_available", newer.version());
                self.newer = Some(newer);
                if self.view.is_some() {
                    let newer = true;
                    self.notice = Some(Notice { words, newer });
                    self.redraw();
                } else {
                    self.desk.ask(Order::Offer(words, t("t_open_page")));
                }
            }
            Ok(None) => self.say(t("t_msg_up_to_date")),
            Err(error) => {
                warn!("Checking for an update failed ({error})");
                self.say(format!("Could not check for an update: {error}."));
            }
        }
        // The tray's entry is there again.
        self.refresh();
    }

    fn redraw(&self) {
        if let Some(view) = &self.view {
            view.request_redraw();
        }
    }

    /// Look at the desktop's displays and the settings again; the window and the
    /// tray's menu follow.
    fn refresh(&mut self) {
        let displays = Desktop.displays();
        let adds = displays.is_ok();
        if self.about.is_none() || !adds {
            self.about = Desktop.about().ok();
        }
        let hint = match &displays {
            Ok(_) => "t_hint_add_display_first".into(),
            Err(Error::NotInstalled) => "t_hint_no_desktop".into(),
            Err(error) => error.to_string().into(),
        };
        let on_hyprland = self
            .about
            .as_ref()
            .is_some_and(|about| about.driver == DriverKind::Hyprland);
        let model = Model {
            displays: displays.unwrap_or_default(),
            label: match &self.about {
                Some(about) => about.to_string(),
                None => "Linux".into(),
            },
            adder: Adder {
                words: "t_add_display",
                action: (adds && !self.busy).then_some(Action::Add),
                why_not: None,
                hint,
            },
            no_settings: on_hyprland,
            ..Model::default()
        };
        let settings = Settings::load();
        let standing = Standing {
            adds: adds && !self.busy,
            any: !model.displays.is_empty() && !self.busy,
            startup: (!on_hyprland).then(prefs::run_on_startup),
            restore: settings.restore,
            fallback: settings.fallback,
            keep_screen_on: prefs::keep_screen_on(),
            checking: self.checking,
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

    /// Do something of the desktop's or `vdd`'s on a thread of its own, as it may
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
            let number = Desktop.add(None).map_err(|error| match error {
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
            Desktop.remove(last.index).map_err(words)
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
                let status = match Desktop.about() {
                    Ok(about) => format!("{about}\n\n{}: {}", t("t_status"), DeviceState::Ok),
                    Err(error) => error.to_string(),
                };
                self.say(status);
            }
            Action::Repository => open(Path::new(REPOSITORY)),
            Action::DisplaySettings => {
                let driver = self.about.as_ref().map(|about| about.driver);
                let (program, page) = match driver {
                    Some(DriverKind::Mutter) => ("gnome-control-center", "display"),
                    _ => ("systemsettings", "kcm_kscreen"),
                };
                let mut settings = Command::new(program);
                if let Err(error) = settings.arg(page).stdin(Stdio::null()).spawn() {
                    warn!("Can't open the desktop's settings ({error})");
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
        let offer = match Desktop.offer(&display) {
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
                Desktop.turn(&display, to).map_err(words)
            }),
            Pick::Scale(to) => self.work(What::Changed, move || {
                Desktop.set_scale(&display, to).map(drop).map_err(words)
            }),
            Pick::Primary => self.work(What::Changed, move || {
                Desktop.make_primary(&display).map_err(words)
            }),
            Pick::Screenshot => self.work(What::Pictured, move || {
                let path = shot::take(&display)?;
                info!("Saved {}", path.display());
                Ok(())
            }),
            Pick::Remove => self.work(What::Removed, move || {
                Desktop.remove(display.index).map_err(words)
            }),
            Pick::Rename => {
                let name = display.monitor_name.clone().unwrap_or_default();
                let ask = Ask::new(&name, LONGEST_NAME, true);
                self.asking = Some((display, Asked::Name, ask));
            }
            Pick::Custom => {
                let only_rate = Desktop
                    .offer(&display)
                    .ok()
                    .and_then(|offer| offer.only_rate);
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
            Desktop.set_mode(&display, change).map_err(words)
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
                Box::new(move || Desktop.rename(&display, name.as_deref()))
            }
            Asked::Mode { only_rate } => {
                let Some(change) = typed_mode(&ask.text, &display, *only_rate) else {
                    return;
                };
                Box::new(move || Desktop.set_mode(&display, change))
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
            TrayPick::Update => self.check_update(),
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
        let mut read = notice::Outcome::Unread;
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
                let offer = notice.newer.then(|| t("t_open_page"));
                read = notice::show(ui, &notice.words, offer);
            }
            home::close(ui, &mut actions);
        });
        self.view = Some(view);
        if read != notice::Outcome::Unread {
            self.notice = None;
            self.redraw();
        }
        if read == notice::Outcome::Taken {
            self.open_newer();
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
            Self::Mode { only_rate } => {
                let hint = t(match only_rate {
                    Some(_) => "t_mode_hint_60",
                    None => "t_mode_hint",
                });
                let right = typed_mode(typed, display, only_rate).is_some();
                Words {
                    title: t1("t_mode_title", number),
                    // What it takes is also what's wrong.
                    wrong: (!right).then(|| hint.clone()),
                    hint,
                }
            }
        }
    }
}

/// Give the memory the window had back to the system: the C library would keep
/// it for later.
fn give_back() {
    #[cfg(target_env = "gnu")]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: glibc's own, to be called at any time and by any thread.
        unsafe { malloc_trim(0) };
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
            UserEvent::News(News::InTray(there)) => self.in_tray = there,
            UserEvent::News(News::Changed) => self.refresh(),
            UserEvent::News(News::Taken) => self.open_newer(),
            UserEvent::News(News::Gone) => event_loop.exit(),
            UserEvent::Done(what, ended) => self.done(what, ended),
            UserEvent::Checked(found) => self.update_checked(found),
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
}

//! The app on Linux, for KDE Plasma's own virtual displays. They are the
//! background `vdd`'s to keep, never the app's: they stay when it's closed.

mod fonts;
mod notice;
mod prefs;
mod view;

use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Instant;

use log::{info, warn};
use vdd_core::{Driver, Error};
use vdd_kwin::Kwin;
use vdd_session::logfile;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::startup_notify::{EventLoopExtStartupNotify, reset_activation_token_env};
use winit::window::WindowId;

use crate::home::{self, Action, Adder, Model};
use crate::i18n::{self, t, t1};
use view::View;

const TITLE: &str = concat!("ParsecDisplay v", env!("CARGO_PKG_VERSION"));
/// The app's name to the desktop: that of its `.desktop` file.
const APP: &str = "io.github.nomi_san.ParsecDisplay";
const REPOSITORY: &str = "https://github.com/nomi-san/parsec-vdd";

#[derive(Debug)]
enum UserEvent {
    /// Something a person asked for ended.
    Done(What, Result<(), String>),
}

/// What was asked for, by what comes after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Added,
}

pub fn run() -> i32 {
    logfile::install("app.log");
    info!("{TITLE}");
    i18n::set(prefs::language());
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            eprintln!("ParsecDisplay needs a desktop on Wayland: {error}.");
            return 1;
        }
    };
    let mut app = App::new(event_loop.create_proxy());
    match event_loop.run_app(&mut app) {
        Ok(()) => 0,
        Err(error) => {
            warn!("The desktop is gone ({error})");
            1
        }
    }
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    /// KWin's version, which stays while it runs.
    version: Option<String>,
    model: Model,
    /// Adding a display: the first one takes a moment.
    busy: bool,
    view: Option<View>,
    /// A message, until it's read.
    notice: Option<String>,
}

impl App {
    fn new(proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            proxy,
            version: None,
            model: Model::default(),
            busy: false,
            view: None,
            notice: None,
        }
    }

    /// Open the window; `token` lets it come to the front.
    fn show(&mut self, event_loop: &ActiveEventLoop, token: Option<String>) {
        match View::new(event_loop, token) {
            Ok(view) => self.view = Some(view),
            Err(error) => {
                warn!("Can't open the window ({error})");
                eprintln!("{error}");
                event_loop.exit();
            }
        }
    }

    /// Tell the person, over the page.
    fn say(&mut self, words: String) {
        self.notice = Some(words);
        self.redraw();
    }

    fn redraw(&self) {
        if let Some(view) = &self.view {
            view.request_redraw();
        }
    }

    /// Look at KWin's displays again; the window follows.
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
        if self.model != model {
            self.model = model;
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
        if what == What::Added {
            self.busy = false;
        }
        if let Err(why) = ended {
            warn!("{what:?}: {why}");
            let key = match what {
                What::Added => "t_msg_failed_to_add_display",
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
            Ok(())
        });
    }

    /// What the page asked for.
    fn on_action(&mut self, action: Action) {
        match action {
            // What lies over the page first, then the window.
            Action::Close => {
                if self.notice.take().is_some() {
                    self.redraw();
                } else {
                    self.view = None;
                }
            }
            Action::Drag => {
                if let Some(view) = &self.view {
                    view.drag();
                }
            }
            Action::Tile(_) => {}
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

    fn draw(&mut self) {
        let Some(mut view) = self.view.take() else {
            return;
        };
        let mut actions = Vec::new();
        let mut read = false;
        let (model, notice) = (&self.model, &self.notice);
        view.draw(|ui, textures| {
            home::show(ui, textures, model, notice.is_some(), &mut actions);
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
        for action in actions {
            self.on_action(action);
        }
    }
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
        let token = event_loop.read_token_from_env();
        // Not for what this app starts.
        reset_activation_token_env();
        self.show(event_loop, token.map(|token| token.into_raw()));
    }

    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        match event {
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
            self.view = None;
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_none() {
            info!("ParsecDisplay exits");
            return event_loop.exit();
        }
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

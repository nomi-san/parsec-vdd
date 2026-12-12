//! The app: one event loop for the life of the process, holding the tray,
//! the window while it's open, and the keeper while no service runs.

use std::thread;
use std::time::{Duration, Instant};

use log::{info, warn};
use tray_icon::menu::MenuId;
use tray_icon::{MouseButton, TrayIconEvent};
use vdd_core::settings::{self, Settings};
use vdd_core::{DriverKind, logfile};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use crate::i18n::{t, t1};
use crate::keeping::{self, Keeping};
use crate::tray::{Item, Tray};
use crate::view::View;
use crate::{dialog, drivers, instance, prefs, update};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How often the app asks whether the service runs.
const SERVICE_CHECK: Duration = Duration::from_secs(5);
/// How often the open window looks at the drivers again.
const STATUS_CHECK: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum UserEvent {
    /// Another start asked for the window.
    Show,
    Tray(TrayIconEvent),
    Menu(MenuId),
    Update(Result<Option<String>, String>),
}

pub fn run() -> i32 {
    let open = !std::env::args().any(|arg| arg == "-silent");
    let Some(instance) = instance::claim() else {
        return 0;
    };
    if let Some(folder) = keeping::local_folder() {
        let _ = logfile::install(&folder.join("app.log"), 1 << 20);
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        log::error!("{panic}");
        log::logger().flush();
        default_hook(panic);
    }));
    info!("ParsecDisplay {VERSION}");
    prefs::apply_keep_screen_on();
    prefs::refresh_run_on_startup();
    prefs::carry_over_v1();

    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            dialog::warn(None, &error.to_string());
            return 1;
        }
    };
    let proxy = event_loop.create_proxy();
    let show = proxy.clone();
    instance.listen(move || {
        let _ = show.send_event(UserEvent::Show);
    });
    crate::tray::forward(proxy.clone());
    let mut app = App::new(proxy, open);
    if let Err(error) = event_loop.run_app(&mut app) {
        warn!("The event loop ended ({error})");
    }
    app.keeping.stop(false);
    info!("ParsecDisplay exits");
    0
}

/// What the window shows of the drivers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Status {
    lines: Vec<String>,
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    open_at_start: bool,
    tray: Option<Tray>,
    view: Option<View>,
    keeping: Keeping,
    service_at: Instant,
    status: Status,
    status_at: Instant,
    checking: bool,
}

impl App {
    fn new(proxy: EventLoopProxy<UserEvent>, open_at_start: bool) -> Self {
        Self {
            proxy,
            open_at_start,
            tray: None,
            view: None,
            keeping: Keeping::default(),
            service_at: Instant::now(),
            status: Status::default(),
            status_at: Instant::now(),
            checking: false,
        }
    }

    fn owner(&self) -> Option<windows_sys::Win32::Foundation::HWND> {
        self.view.as_ref().map(View::hwnd)
    }

    fn show(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(view) = &self.view {
            view.focus();
            return;
        }
        match View::new(event_loop) {
            Ok(view) => {
                self.view = Some(view);
                self.refresh_status();
            }
            Err(error) => {
                warn!("Can't open the window ({error})");
                dialog::warn(None, &error);
            }
        }
    }

    /// Look at the drivers again; redraw when it changed.
    fn refresh_status(&mut self) {
        self.status_at = Instant::now() + STATUS_CHECK;
        let status = status(&self.keeping);
        if status != self.status {
            self.status = status;
            if let Some(view) = &self.view {
                view.request_redraw();
            }
        }
    }

    fn act(&mut self, event_loop: &ActiveEventLoop, item: Item) {
        match item {
            Item::Title => {
                self.show(event_loop);
                dialog::info(
                    self.owner(),
                    &format!("ParsecDisplay v{VERSION}"),
                    &driver_info(),
                );
            }
            Item::Add => self.add_display(),
            Item::RemoveLast => self.remove_last_display(),
            Item::Startup => prefs::set_run_on_startup(!prefs::run_on_startup()),
            Item::Restore => toggle("restore", !Settings::load().restore),
            Item::Fallback => toggle("fallback", !Settings::load().fallback),
            Item::KeepScreenOn => prefs::set_keep_screen_on(!prefs::keep_screen_on()),
            Item::Update => self.check_update(),
            Item::Exit => self.exit(event_loop),
        }
        if let Some(tray) = &self.tray {
            tray.refresh();
        }
        self.refresh_status();
    }

    fn add_display(&mut self) {
        let driver = drivers::driver(drivers::preferred());
        match driver.add() {
            Ok(index) => info!("Added {} display {index}", driver.kind().name()),
            Err(error) => dialog::warn(self.owner(), &drivers::message(&*driver, &error, true)),
        }
    }

    fn remove_last_display(&mut self) {
        let driver = drivers::driver(drivers::preferred());
        let Some(last) = driver
            .displays()
            .ok()
            .and_then(|displays| displays.last().cloned())
        else {
            return;
        };
        match driver.remove(last.index) {
            Ok(()) => info!("Removed {} display {}", driver.kind().name(), last.index),
            Err(error) => dialog::warn(self.owner(), &drivers::message(&*driver, &error, false)),
        }
    }

    fn check_update(&mut self) {
        if self.checking {
            return;
        }
        self.checking = true;
        if let Some(tray) = &self.tray {
            tray.set_checking_update(true);
        }
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            let _ = proxy.send_event(UserEvent::Update(update::check()));
        });
    }

    fn update_checked(&mut self, result: Result<Option<String>, String>) {
        self.checking = false;
        if let Some(tray) = &self.tray {
            tray.set_checking_update(false);
        }
        match result {
            Ok(Some(version)) => {
                if dialog::ask(self.owner(), &t1("t_msg_update_available", version), false) {
                    open(update::RELEASES);
                }
            }
            Ok(None) => dialog::info(self.owner(), "ParsecDisplay", &t("t_msg_up_to_date")),
            Err(error) => {
                warn!("Checking for an update failed ({error})");
                dialog::warn(
                    self.owner(),
                    &format!("Could not check for an update: {error}."),
                );
            }
        }
    }

    /// Leave; displays the app keeps go first, newest first, after asking
    /// when nothing would bring them back, as v1 did.
    fn exit(&mut self, event_loop: &ActiveEventLoop) {
        if self.keeping.is_keeping() {
            let parsec = drivers::driver(DriverKind::Parsec)
                .displays()
                .map_or(0, |displays| displays.len());
            if parsec > 0
                && !Settings::load().restore
                && !dialog::ask(self.owner(), &t("t_msg_prompt_leave_all"), true)
            {
                return;
            }
            self.keeping.stop(true);
        }
        self.view = None;
        self.tray = None;
        event_loop.exit();
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(mut view) = self.view.take() else {
            return;
        };
        let mut actions = Vec::new();
        let status = &self.status;
        view.draw(|ui| content(ui, status, &mut actions));
        self.view = Some(view);
        for item in actions {
            self.act(event_loop, item);
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if cause != StartCause::Init {
            return;
        }
        match Tray::new() {
            Ok(tray) => self.tray = Some(tray),
            Err(error) => warn!("No tray icon ({error})"),
        }
        self.keeping.check();
        self.service_at = Instant::now() + SERVICE_CHECK;
        if self.open_at_start {
            self.show(event_loop);
        }
    }

    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Show => self.show(event_loop),
            UserEvent::Tray(TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            }) => self.show(event_loop),
            UserEvent::Tray(_) => {}
            UserEvent::Menu(id) => {
                if let Some(item) = Item::from_id(&id) {
                    self.act(event_loop, item);
                }
            }
            UserEvent::Update(result) => self.update_checked(result),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.view.as_ref().is_none_or(|view| view.id() != id) {
            return;
        }
        // egui-winit answers "repaint" to the redraw itself: drawing is the
        // answer to it, not a reason for another.
        if event == WindowEvent::RedrawRequested {
            self.redraw(event_loop);
            return;
        }
        if self.view.as_mut().is_some_and(|view| view.on_event(&event)) {
            // Closing drops the window, its device and its renderer.
            self.view = None;
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.service_at {
            self.keeping.check();
            self.service_at = now + SERVICE_CHECK;
        }
        let mut wake = self.service_at;
        if self.view.is_some() {
            if now >= self.status_at {
                self.refresh_status();
            }
            wake = wake.min(self.status_at);
        }
        if let Some(view) = &self.view
            && let Some(at) = view.repaint_at()
        {
            if now >= at {
                view.request_redraw();
            } else {
                wake = wake.min(at);
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}

fn toggle(key: &str, on: bool) {
    if let Err(error) = settings::set(key, settings::on_off(on)) {
        warn!("Can't save {key} ({error})");
        dialog::warn(None, &format!("Could not save the setting: {error}."));
    }
}

fn open(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, url) = (crate::wide::wide("open"), crate::wide::wide(url));
    // SAFETY: NUL-terminated strings.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}

/// The drivers' state, as v1's title item showed the driver's.
fn driver_info() -> String {
    DriverKind::ALL
        .into_iter()
        .map(drivers::driver)
        .filter(|driver| drivers::installed(driver.kind()))
        .map(|driver| {
            let status = driver.status();
            format!(
                "{}\n- Version: {}\n- {}: {}",
                driver.adapter_name(),
                status.version.as_deref().unwrap_or("?"),
                t("t_msg_driver_status"),
                status.state
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn status(keeping: &Keeping) -> Status {
    let mut lines = Vec::new();
    for kind in DriverKind::ALL {
        let driver = drivers::driver(kind);
        let status = driver.status();
        let displays = driver.displays().map_or(0, |displays| displays.len());
        lines.push(format!(
            "{}: {} {}, {displays} display(s)",
            kind.name(),
            status.state,
            status.version.unwrap_or_default()
        ));
    }
    lines.push(if keeping::service_running() {
        "Parsec VDD's displays are kept by the service.".into()
    } else if keeping.is_keeping() {
        "Parsec VDD's displays are kept by this app.".into()
    } else {
        "Nothing keeps Parsec VDD's displays.".into()
    });
    Status { lines }
}

/// The window, until milestone 3's next step brings v1's look.
fn content(ui: &mut egui::Ui, status: &Status, actions: &mut Vec<Item>) {
    ui.heading(format!("ParsecDisplay v{VERSION}"));
    for line in &status.lines {
        ui.label(line);
    }
    ui.horizontal(|ui| {
        if ui.button(t("t_add_display")).clicked() {
            actions.push(Item::Add);
        }
        if ui.button(t("t_remove_last_display")).clicked() {
            actions.push(Item::RemoveLast);
        }
    });
}

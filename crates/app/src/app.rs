//! The app: one event loop for the life of the process, holding the tray,
//! the window and the mirrors while they're open. Parsec VDD's displays are
//! the service's to keep, never the app's.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use log::{info, warn};
use tray_icon::menu::MenuId;
use tray_icon::{MouseButton, TrayIconEvent};
use vdd_core::awake::Awake;
use vdd_core::settings::{self, Settings};
use vdd_core::topology::{self, Settled};
use vdd_core::{DeviceState, DriverKind, keeper, logfile, parsec, removal};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

use crate::ask::AskAction;
use crate::drivers::{Adding, Standing};
use crate::elevate::{self, Elevated};
use crate::fallback::Fallback;
use crate::home::{self, Action, Model};
use crate::i18n::{t, t1};
use crate::menus::{self, Pick, Target};
use crate::mirror::{Answer, Mirror, News};
use crate::page::{IddForm, Page, PageAction};
use crate::pointer::{self, Hotkey, Jump};
use crate::rename::Rename;
use crate::tray::{Item, Tray};
use crate::update::Newer;
use crate::view::View;
use crate::{dialog, drivers, instance, prefs, screenshot, update};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How often the app looks at how the drivers stand: whether the service
/// keeps Parsec VDD's displays, so starting it lets a person add one with no
/// restart of the app, whether the fallback display is due, and which virtual
/// displays there are to keep awake.
const SERVICE_CHECK: Duration = Duration::from_secs(5);
/// `vdd driver install` done, and Windows must restart to finish: the code
/// Windows' own installers answer with.
const RESTART_NEEDED: u32 = 3010;
/// How often the open window looks at the drivers again, besides when
/// Windows says displays changed: listing them takes Windows 10 some 20 ms.
const MODEL_CHECK: Duration = Duration::from_secs(10);
/// How long a burst of display changes settles before the window looks.
const SETTLE: Duration = Duration::from_millis(150);
/// How long after an add a monitor that goes off went off for it.
const GOES_DARK: Duration = Duration::from_secs(2);
/// How long leaving waits for the mirrors' threads.
const MIRRORS_END: Duration = Duration::from_secs(1);
const REPOSITORY: &str = "https://github.com/nomi-san/parsec-vdd";

#[derive(Debug)]
pub enum UserEvent {
    /// Another start asked for the window.
    Show,
    Tray(TrayIconEvent),
    Menu(MenuId),
    Update(Result<Option<Newer>, String>),
    /// Windows says displays came, went or changed.
    DisplaysChanged,
    /// `vdd custom`, run as administrator for the settings page, ended.
    /// What `vdd` was run with for the settings page, and how it ended.
    Applied(Vec<String>, Elevated),
    /// `vdd driver install`, run as administrator, ended.
    Installed(Elevated),
    /// `vdd service install`, run as administrator, ended.
    ServiceInstalled(Elevated),
    /// A mirror's thread has news, the mirror named by its window.
    Mirror(WindowId, News),
    /// The hotkey asked for the pointer back in its mirror.
    PointerBack,
    /// A screenshot is saved, or why it isn't.
    Shot(Result<PathBuf, String>),
    /// A display's rename ended, or why it failed.
    Renamed(Result<(), String>),
    /// Windows had turned a monitor off for an added display, and it's on
    /// again.
    LitAgain,
}

pub fn run() -> i32 {
    // Before anything draws.
    vdd_core::gpu::show_true_outputs();
    #[cfg(debug_assertions)]
    {
        let args: Vec<String> = std::env::args().collect();
        if let Some(at) = args.iter().position(|arg| arg == "--snapshot") {
            return crate::snapshot::run(&args[at + 1..]);
        }
    }
    let open = !std::env::args().any(|arg| arg == "-silent");
    let Some(instance) = instance::claim() else {
        return 0;
    };
    if let Some(folder) = local_folder() {
        let _ = logfile::install(&folder.join("app.log"), 1 << 20);
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        log::error!("{panic}");
        log::logger().flush();
        default_hook(panic);
    }));
    info!("ParsecDisplay {VERSION}");
    crate::i18n::set(prefs::language());
    // Before what it carries over is applied.
    prefs::carry_over();
    prefs::apply_keep_screen_on();
    prefs::refresh_run_on_startup();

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
    #[cfg(debug_assertions)]
    pick_by_the_clock(&proxy);
    let mut app = App::new(proxy, open);
    if let Err(error) = event_loop.run_app(&mut app) {
        warn!("The event loop ended ({error})");
    }
    app.fallback.stop();
    info!("ParsecDisplay exits");
    0
}

struct App {
    proxy: EventLoopProxy<UserEvent>,
    open_at_start: bool,
    tray: Option<Tray>,
    view: Option<View>,
    /// Open whether the window is or not.
    mirrors: Vec<Mirror>,
    /// Brings the pointer back to its mirror; held while there are any, and
    /// none when another program has the keys.
    hotkey: Option<Hotkey>,
    /// The pointer, on its way to a display or back.
    jump: Option<Jump>,
    /// parsec-idd's fallback display, run by the app.
    fallback: Fallback,
    /// Without it the whole desktop can stand still for a moment, now and
    /// then, while there's a virtual display.
    awake: Awake,
    /// How the drivers stood at the last look.
    standing: Standing,
    service_at: Instant,
    model: Model,
    model_at: Instant,
    /// The settings page, while it's open.
    page: Option<Page>,
    /// A display's rename box, while it's open.
    renaming: Option<Rename>,
    checking: bool,
    /// The driver an install is running for: ours, or the service for Parsec
    /// VDD.
    installing: Option<DriverKind>,
    settling: Option<Settling>,
}

/// What puts the desktop right after an add.
struct Settling {
    thread: JoinHandle<()>,
    /// The next add is due: no more waiting for a monitor that may go off.
    enough: Arc<AtomicBool>,
}

impl Settling {
    /// Let it end now, what's left to put right included.
    fn finish(self) {
        self.enough.store(true, Ordering::Relaxed);
        let _ = self.thread.join();
    }
}

impl App {
    fn new(proxy: EventLoopProxy<UserEvent>, open_at_start: bool) -> Self {
        Self {
            proxy,
            open_at_start,
            tray: None,
            view: None,
            mirrors: Vec::new(),
            hotkey: None,
            jump: None,
            fallback: Fallback::default(),
            awake: Awake::default(),
            standing: Standing::default(),
            service_at: Instant::now(),
            model: Model::default(),
            model_at: Instant::now(),
            page: None,
            renaming: None,
            checking: false,
            installing: None,
            settling: None,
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
        match View::new(event_loop, self.proxy.clone()) {
            Ok(view) => {
                self.view = Some(view);
                self.model = model(self.installing);
                self.model_at = Instant::now() + MODEL_CHECK;
                // Debug builds only: open the settings page, for screenshots.
                #[cfg(debug_assertions)]
                if let Some(tab) = std::env::var("PARSECDISPLAY_PAGE")
                    .ok()
                    .and_then(|name| DriverKind::parse(&name))
                {
                    self.on_action(event_loop, Action::Custom);
                    if let Some(page) = &mut self.page {
                        page.tab = tab;
                    }
                }
                // The first frame shows the window.
                self.redraw(event_loop);
            }
            Err(error) => {
                warn!("Can't open the window ({error})");
                dialog::warn(None, &error);
            }
        }
    }

    /// Look at the drivers again, while the window is open; redraw when
    /// it changed.
    fn refresh_model(&mut self) {
        self.model_at = Instant::now() + MODEL_CHECK;
        let Some(view) = &self.view else {
            return;
        };
        let model = model(self.installing);
        if model != self.model {
            self.model = model;
            view.request_redraw();
        }
    }

    fn act(&mut self, event_loop: &ActiveEventLoop, item: Item) {
        match item {
            Item::Title => {
                self.show(event_loop);
                self.driver_info();
            }
            Item::Add => {
                let preferred = drivers::preferred();
                match drivers::adding(preferred, self.installing) {
                    Adding::Ready => self.add_display(preferred),
                    Adding::Install | Adding::Update => self.install_driver(),
                    Adding::Service => self.install_service(),
                    // Greyed out; asked all the same, it says why.
                    Adding::NoService => dialog::warn(self.owner(), &t("t_parsec_needs_service")),
                    Adding::Installing => {}
                }
            }
            Item::RemoveLast => self.remove_last_display(),
            Item::Startup => prefs::set_run_on_startup(!prefs::run_on_startup()),
            Item::Restore => {
                let restore = !Settings::load().restore;
                if toggle("restore", restore) {
                    self.restore_ours(restore);
                }
            }
            Item::Fallback => {
                toggle("fallback", !Settings::load().fallback);
                self.check_fallback();
            }
            Item::KeepScreenOn => prefs::set_keep_screen_on(!prefs::keep_screen_on()),
            Item::Language(code) => self.set_language(code),
            Item::Update => self.check_update(),
            Item::Exit => self.exit(event_loop),
        }
        self.standing = drivers::standing(self.installing);
        if let Some(tray) = &self.tray {
            tray.refresh(self.standing);
        }
        self.refresh_model();
    }

    /// Look at how the drivers stand; the tray's menu and the window follow a
    /// change.
    fn look_at_drivers(&mut self) {
        let standing = drivers::standing(self.installing);
        if standing == self.standing {
            return;
        }
        info!("The drivers stand otherwise: {standing:?}");
        self.standing = standing;
        if let Some(tray) = &self.tray {
            tray.refresh(standing);
        }
        self.refresh_model();
    }

    /// What the page asked for.
    fn on_action(&mut self, event_loop: &ActiveEventLoop, action: Action) {
        match action {
            // The rename box or the page first, as v1's close mark did, then
            // the window.
            Action::Close => {
                if self.renaming.take().is_none() && self.page.take().is_none() {
                    self.view = None;
                }
                self.request_redraw();
            }
            Action::Drag => {
                if let Some(view) = &mut self.view {
                    view.drag();
                }
            }
            Action::Tile(at) => {
                let Some(display) = self.model.displays.get(at) else {
                    return;
                };
                match menus::tile(display) {
                    Ok(menu) => self.show_menu(&menu),
                    Err(error) => warn!("Can't make the display's menu ({error})"),
                }
            }
            Action::DriverInfo => self.driver_info(),
            Action::Repository => open(REPOSITORY),
            Action::DisplaySettings => open("ms-settings:display"),
            Action::Sync => self.refresh_model(),
            Action::Custom => {
                self.page = Some(Page::new(self.model.installed(), drivers::preferred()));
                self.request_redraw();
            }
            Action::Add | Action::InstallDriver | Action::InstallService => {
                self.act(event_loop, Item::Add)
            }
            Action::AddMenu => match menus::adders(&self.model.adders) {
                Ok(menu) => self.show_menu(&menu),
                Err(error) => warn!("Can't make the add menu ({error})"),
            },
            Action::Screen { forward } => {
                if let Some(view) = &self.view {
                    view.move_to_screen(forward);
                }
            }
        }
    }

    fn show_menu(&self, menu: &tray_icon::menu::Menu) {
        self.show_menu_at(menu, None);
    }

    fn show_menu_at(&self, menu: &tray_icon::menu::Menu, at: Option<egui::Pos2>) {
        if let Some(hwnd) = self.owner() {
            menus::show(menu, hwnd, at);
        }
    }

    fn request_redraw(&self) {
        if let Some(view) = &self.view {
            view.request_redraw();
        }
    }

    /// What the settings page asked for.
    fn on_page_action(&mut self, action: PageAction) {
        let owner = self.owner();
        let Some(page) = &mut self.page else {
            return;
        };
        let menu = match action {
            PageAction::Tab(kind) => {
                page.tab = kind;
                None
            }
            PageAction::Prefer(kind) => {
                match settings::set("driver", kind.id()) {
                    Ok(()) => {
                        info!("New displays go on {}", kind.name());
                        page.preferred = kind;
                    }
                    Err(error) => {
                        warn!("Can't save the driver ({error})");
                        dialog::warn(owner, &format!("Could not save the setting: {error}."));
                    }
                }
                None
            }
            PageAction::ParentMenu(at) => Some((menus::parent(page.parsec.parent), at)),
            PageAction::GpuMenu(at) => Some((menus::idd_gpu(page.idd.gpu, &page.idd.gpus), at)),
            PageAction::LoadEdid => {
                let filter = [("EDID", "*.bin;*.edid;*.dat;*.raw"), ("*.*", "*.*")];
                if let Some(path) = dialog::open_file(owner, &filter) {
                    match std::fs::read(&path) {
                        Ok(bytes) if parsec_idd::valid_edid(&bytes) => {
                            page.idd.edid = Some(bytes);
                            page.idd.edid_file = path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned());
                        }
                        Ok(_) => dialog::warn(owner, &t("t_msg_not_an_edid")),
                        Err(error) => dialog::warn(owner, &error.to_string()),
                    }
                }
                None
            }
            PageAction::ResetEdid => {
                page.idd.edid = None;
                page.idd.edid_file = None;
                None
            }
            PageAction::Apply => {
                self.apply_page();
                None
            }
        };
        if let Some((menu, at)) = menu {
            match menu {
                Ok(menu) => self.show_menu_at(&menu, Some(at)),
                Err(error) => warn!("Can't make the menu ({error})"),
            }
        }
        if matches!(action, PageAction::Prefer(_)) {
            self.refresh_model();
            self.check_fallback();
        }
        self.request_redraw();
    }

    /// Save what changed on the page: parsec-idd's settings here, at once; who
    /// may read its frames, and Parsec VDD's settings, through `vdd` as
    /// administrator, which answers later. The page closes when all is saved,
    /// as v1's did.
    fn apply_page(&mut self) {
        let owner = self.owner();
        let Some(page) = &mut self.page else {
            return;
        };
        if page.busy {
            return;
        }
        let idd = match page.idd.changes() {
            Ok(changes) => changes,
            Err(slot) => {
                page.tab = DriverKind::Idd;
                dialog::warn(owner, &t1("t_msg_custom_invalid_slot", slot));
                return;
            }
        };
        let parsec = match page.parsec.changes() {
            Ok(changes) => changes,
            Err(slot) => {
                page.tab = DriverKind::Parsec;
                dialog::warn(owner, &t1("t_msg_custom_invalid_slot", slot));
                return;
            }
        };
        let frames = page.idd.frames_words();
        // What programs will then see, before it's so.
        if frames.is_some()
            && page.idd.frames_for_all
            && !dialog::ask(owner, &t("t_msg_frames_for_all"), true)
        {
            return;
        }
        if let Some(settings) = idd {
            if let Err(error) = parsec_idd::change_settings(&settings) {
                warn!("Can't save parsec-idd's settings ({error})");
                dialog::warn(owner, &error.to_string());
                return;
            }
            info!("Saved parsec-idd's settings");
            let for_all = page.idd.frames_for_all;
            page.idd = IddForm::load();
            page.idd.frames_for_all = for_all;
        }
        // An administrator's: `vdd` once for each.
        let runs: Vec<Vec<String>> = parsec.into_iter().chain(frames).collect();
        if runs.is_empty() {
            self.page = None;
            return;
        }
        if !self.complete(&[elevate::VDD]) {
            return;
        }
        if let Some(page) = &mut self.page {
            page.busy = true;
        }
        let proxy = self.proxy.clone();
        let owner = owner.map_or(0, |hwnd| hwnd as usize);
        thread::spawn(move || {
            let mut last = (Vec::new(), Elevated::Ran(0));
            for words in runs {
                info!("Saving settings: vdd {}", words.join(" "));
                let ended = elevate::run_vdd(&words, owner);
                last = (words, ended);
                if !matches!(last.1, Elevated::Ran(0)) {
                    break;
                }
            }
            let _ = proxy.send_event(UserEvent::Applied(last.0, last.1));
        });
    }

    /// `vdd` was run with `words` for the settings page, the last there were
    /// or the first that failed.
    fn applied(&mut self, words: &[String], ended: Elevated) {
        let owner = self.owner();
        if let Some(page) = &mut self.page {
            page.busy = false;
        }
        let frames = words.first().is_some_and(|word| word == "frames");
        match ended {
            // Who may read the frames is saved with 1 as well, and programs
            // that did may see some display still.
            Elevated::Ran(code) if code == 0 || (frames && code == 1) => {
                info!("Saved the settings");
                self.page = None;
                // The mirrors may be allowed the driver's frames now.
                if frames {
                    let directly = prefs::mirrors_directly();
                    for mirror in &self.mirrors {
                        mirror.set_directly(directly);
                    }
                }
                if code == 1 {
                    warn!("vdd {}: some display wasn't renewed", words.join(" "));
                    dialog::warn(owner, &t("t_msg_frames_may_linger"));
                }
            }
            Elevated::Ran(code) => {
                warn!("vdd {} exited with {code}", words.join(" "));
                dialog::warn(owner, &t("t_msg_settings_failed"));
            }
            Elevated::Declined => {
                let custom = words.first().is_some_and(|word| word == "custom");
                dialog::warn(
                    owner,
                    &t(if custom {
                        "t_msg_custom_access_denied"
                    } else {
                        "t_msg_settings_failed"
                    }),
                );
            }
            Elevated::Failed(why) => {
                warn!("Can't run vdd ({why})");
                dialog::warn(owner, &format!("{} ({why})", t("t_msg_settings_failed")));
            }
        }
        self.refresh_model();
        self.request_redraw();
    }

    /// A pick in a tile's menu or the add button's.
    fn pick(&mut self, event_loop: &ActiveEventLoop, pick: Pick) {
        if let Some(page) = &mut self.page {
            match pick {
                Pick::Parent(vendor) => page.parsec.parent = vendor,
                Pick::Gpu(gpu) => page.idd.gpu = gpu,
                _ => {}
            }
        }
        match pick {
            Pick::Parent(_) | Pick::Gpu(_) => {
                self.request_redraw();
                return;
            }
            Pick::MirrorFps(fps) => {
                self.set_mirroring_fps(fps);
                return;
            }
            Pick::MirrorDirectly(directly) => {
                self.set_mirrors_directly(directly);
                return;
            }
            Pick::Rename(target) => {
                self.open_rename(target);
                return;
            }
            Pick::Add(kind) => self.add_display(kind),
            Pick::TurnOn(target) => self.turn_on(target),
            Pick::Install => self.install_driver(),
            Pick::InstallService => self.install_service(),
            Pick::Remove(target) => self.remove_display(target),
            Pick::Screenshot(target) => self.screenshot(target),
            Pick::Mirror(target) => self.mirror(event_loop, target),
            Pick::Size(target, width, height) => {
                if let Some(display) = find(target) {
                    let sets = vdd_core::display::supported(&display.device_name);
                    let current = display.mode.map_or(60, |mode| mode.hz);
                    let hz = menus::rate_for(&sets, (width, height), current);
                    self.changed(
                        &display,
                        vdd_core::display::change(
                            &display.device_name,
                            Some((width, height)),
                            Some(hz),
                            None,
                        ),
                    );
                }
            }
            Pick::Rate(target, hz) => {
                if let Some(display) = find(target) {
                    self.changed(
                        &display,
                        vdd_core::display::change(&display.device_name, None, Some(hz), None),
                    );
                }
            }
            Pick::Turn(target, orientation) => {
                if let Some(display) = find(target) {
                    self.changed(
                        &display,
                        vdd_core::display::change(
                            &display.device_name,
                            None,
                            None,
                            Some(orientation),
                        ),
                    );
                }
            }
            Pick::Hdr(target, on) => {
                if let Some(display) = find(target) {
                    self.changed(
                        &display,
                        vdd_core::display::set_hdr(&display.device_name, on),
                    );
                }
            }
            Pick::Primary(target) => {
                if let Some(display) = find(target) {
                    self.changed(
                        &display,
                        vdd_core::display::set_primary(&display.device_name),
                    );
                }
            }
        }
        self.refresh_model();
    }

    /// Show the display's mirror: the one it has, or a new one.
    fn mirror(&mut self, event_loop: &ActiveEventLoop, target: Target) {
        if let Some(mirror) = self.mirrors.iter().find(|mirror| mirror.shows(target)) {
            mirror.focus();
            return;
        }
        let Some(display) = find(target) else {
            return;
        };
        let others = self.mirrors.len();
        match Mirror::open(event_loop, self.proxy.clone(), target, &display, others) {
            Ok(mirror) => {
                self.mirrors.push(mirror);
                self.hint_mirrors();
            }
            Err(why) => self.cannot("mirror the display", &why),
        }
    }

    /// Have the hotkey while there are mirrors and only then, and say in
    /// their titles how it stands.
    fn hint_mirrors(&mut self) {
        if self.mirrors.is_empty() {
            self.hotkey = None;
            return;
        }
        let keys = prefs::mirror_hotkey();
        if self.hotkey.is_none() {
            self.hotkey = Hotkey::register(&keys, self.proxy.clone());
        }
        let hint = match self.hotkey {
            Some(_) => "t_mirror_cursor_back",
            None => "t_mirror_hotkey_taken",
        };
        for mirror in &mut self.mirrors {
            mirror.set_hint(t1(hint, &keys.name));
        }
    }

    /// Back to the mirror of the display the pointer is on, if it has one.
    fn bring_pointer_back(&mut self) {
        let back = pointer::position()
            .and_then(|at| self.mirrors.iter().find_map(|mirror| mirror.bring_back(at)));
        if back.is_some() {
            self.jump = back;
        }
    }

    fn mirror_news(&mut self, id: WindowId, news: News) {
        let Some(at) = self.mirrors.iter().position(|mirror| mirror.id() == id) else {
            return;
        };
        match news {
            News::Drawn => self.mirrors[at].show(),
            News::Named(device_name) => {
                self.mirrors[at].rename(device_name);
                self.hint_mirrors();
            }
            News::From(origin) => self.mirrors[at].set_origin(origin),
            News::Ended(why) => {
                self.mirrors.remove(at);
                self.hint_mirrors();
                if let Some(why) = why {
                    self.cannot("mirror the display", &why);
                }
            }
        }
    }

    /// A mirror's menu, over its window.
    fn mirror_menu(&self, id: WindowId) {
        let Some(mirror) = self.mirrors.iter().find(|mirror| mirror.id() == id) else {
            return;
        };
        let ours = mirror.target.driver == DriverKind::Idd;
        let origin = mirror.origin().filter(|_| ours);
        match menus::mirror(prefs::mirroring_fps(), origin) {
            Ok(menu) => menus::show(&menu, mirror.hwnd(), None),
            Err(error) => warn!("Can't make the mirror's menu ({error})"),
        }
    }

    /// How many pictures a second the mirrors draw, saved, and taken by the
    /// open ones at once.
    fn set_mirroring_fps(&self, fps: Option<u32>) {
        match fps {
            Some(fps) => info!("Mirrors draw at most {fps} pictures a second"),
            None => info!("Mirrors draw as many pictures a second as their display has"),
        }
        prefs::set_mirroring_fps(fps);
        for mirror in &self.mirrors {
            mirror.set_fps(fps);
        }
    }

    /// Where the mirrors of our own driver's displays take their pictures
    /// from, saved, and heard by the open ones at once.
    fn set_mirrors_directly(&self, directly: bool) {
        info!(
            "Mirrors take their pictures {}",
            if directly {
                "from the driver where they may"
            } else {
                "by desktop duplication"
            }
        );
        prefs::set_mirrors_directly(directly);
        for mirror in &self.mirrors {
            mirror.set_directly(directly);
        }
    }

    /// Our own driver's displays follow the restore setting at once: each
    /// kept one comes back when Windows starts, or none does.
    fn restore_ours(&self, restore: bool) {
        if !drivers::installed(DriverKind::Idd) {
            return;
        }
        match parsec_idd::set_restore(restore) {
            Ok(changed) => info!(
                "Restore {}: {changed} of parsec-idd's displays changed",
                settings::on_off(restore)
            ),
            Err(error) => {
                let why = drivers::message(&parsec_idd::Idd, &error, false);
                self.cannot("change which displays come back", &why);
            }
        }
    }

    /// Close the mirrors `which` names, each gone once its thread is.
    fn close_mirrors(&mut self, which: impl Fn(&Mirror) -> bool) {
        self.mirrors
            .retain_mut(|mirror| !which(mirror) || !mirror.close());
        self.hint_mirrors();
    }

    /// Save what the display shows and open it. The display's mirror takes
    /// it where there is one: Windows lets one program watch a display once.
    fn screenshot(&self, target: Target) {
        let Some(display) = find(target) else {
            return;
        };
        let path = screenshot::path(display.number);
        if let Some(mirror) = self.mirrors.iter().find(|mirror| mirror.shows(target)) {
            mirror.shoot(path);
            return;
        }
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            let taken = screenshot::take(&display.device_name, &path).map(|()| path);
            let _ = proxy.send_event(UserEvent::Shot(taken));
        });
    }

    fn shot(&self, taken: Result<PathBuf, String>) {
        match taken {
            Ok(path) => {
                info!("Saved {}", path.display());
                open(&path.to_string_lossy());
            }
            Err(why) => self.cannot("take the screenshot", &why),
        }
    }

    fn cannot(&self, what: &str, why: &str) {
        warn!("Can't {what} ({why})");
        dialog::warn(self.owner(), &format!("Could not {what}: {why}."));
    }

    /// Use a language, save it as v1 did, and say everything in it.
    fn set_language(&mut self, code: &str) {
        info!("Language: {code}");
        prefs::set_language(code);
        crate::i18n::set(code);
        if let Some(tray) = &self.tray {
            tray.retranslate();
        }
        if let Some(view) = &mut self.view {
            view.refresh_fonts();
        }
        self.hint_mirrors();
    }

    /// parsec-idd's fallback display: wanted while the setting is on and
    /// parsec-idd takes new displays; Parsec VDD's is the service's.
    fn check_fallback(&mut self) {
        let wanted = Settings::load().fallback
            && drivers::preferred() == DriverKind::Idd
            && drivers::installed(DriverKind::Idd);
        self.fallback.check(wanted);
    }

    fn driver_info(&self) {
        dialog::info(
            self.owner(),
            &format!("ParsecDisplay v{VERSION}"),
            &driver_info(),
        );
    }

    fn add_display(&mut self, kind: DriverKind) {
        let driver = drivers::driver(kind);
        // What Windows made of the last add isn't someone's choice: let it be
        // put right first.
        if let Some(settling) = self.settling.take() {
            settling.finish();
        }
        let before = topology::before_add();
        match driver.add(None) {
            Ok(index) => {
                info!("Added {} display {index}", driver.kind().name());
                let proxy = self.proxy.clone();
                self.settling = before.map(|before| {
                    let enough = Arc::new(AtomicBool::new(false));
                    let told = enough.clone();
                    let thread = thread::spawn(move || {
                        if settle(&before, kind, index, || told.load(Ordering::Relaxed)) {
                            let _ = proxy.send_event(UserEvent::LitAgain);
                        }
                    });
                    Settling { thread, enough }
                });
            }
            Err(error) => dialog::warn(self.owner(), &drivers::message(&*driver, &error, true)),
        }
    }

    /// Turn on a display that's off.
    fn turn_on(&self, target: Target) {
        let driver = drivers::driver(target.driver);
        let displays = driver.displays().unwrap_or_default();
        let Some(display) = displays
            .into_iter()
            .find(|display| display.index == target.index)
        else {
            return;
        };
        match driver.turn_on(&display) {
            Ok(()) => info!(
                "Turned on {} display {}",
                driver.kind().name(),
                target.index
            ),
            Err(error) => {
                warn!("Can't turn on display {} ({error})", target.index);
                let why = match error {
                    vdd_core::Error::NoDesktop => t("t_msg_no_desktop"),
                    _ => t1("t_msg_not_changed", error),
                };
                dialog::warn(self.owner(), &why);
            }
        }
    }

    /// A change asked of Windows was `done`, or says that it wasn't.
    fn changed(&self, display: &vdd_core::VirtualDisplay, done: bool) {
        if !done {
            warn!("{} refused the change", display.device_name);
            let why = t1("t_msg_not_changed", t("t_windows_refused"));
            dialog::warn(self.owner(), &why);
        }
    }

    /// Open the rename box for a display, over the home page, starting with
    /// the name it shows now.
    fn open_rename(&mut self, target: Target) {
        let Some(display) = self
            .model
            .displays
            .iter()
            .find(|display| display.driver == target.driver && display.index == target.index)
        else {
            return;
        };
        self.page = None;
        self.renaming = Some(Rename::new(
            target,
            display.number,
            display.monitor_name.as_deref().unwrap_or_default(),
        ));
        self.request_redraw();
    }

    /// Give the display the name in the box, on a thread of its own: the
    /// display is plugged again and put back, which takes a second or so.
    /// The name it shows already closes the box.
    fn rename(&mut self) {
        let Some(rename) = &mut self.renaming else {
            return;
        };
        let Ok(name) = rename.name() else {
            return;
        };
        if rename.ask.busy {
            return;
        }
        let shown = (!rename.shown.is_empty()).then(|| rename.shown.clone());
        if name.is_some() && name == shown {
            self.renaming = None;
            self.request_redraw();
            return;
        }
        let Some(display) = find(rename.target) else {
            self.renaming = None;
            self.request_redraw();
            return;
        };
        rename.ask.busy = true;
        info!(
            "Renaming {} display {} to {}",
            display.driver.name(),
            display.index,
            name.as_deref().unwrap_or("its own name")
        );
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            let ended = drivers::driver(display.driver).rename(&display, name.as_deref());
            let _ = proxy.send_event(UserEvent::Renamed(ended.map_err(|error| error.to_string())));
        });
        self.request_redraw();
    }

    /// A rename ended: the box closes, or stays to try again after the reason.
    fn renamed(&mut self, ended: Result<(), String>) {
        match ended {
            Ok(()) => {
                info!("Renamed");
                self.renaming = None;
            }
            Err(why) => {
                warn!("Can't rename ({why})");
                if let Some(rename) = &mut self.renaming {
                    rename.ask.busy = false;
                }
                dialog::warn(self.owner(), &t1("t_msg_rename_failed", why));
            }
        }
        self.refresh_model();
        self.request_redraw();
    }

    /// Whether `parts` are beside the app, for `vdd` to do its work; where one
    /// isn't, says what to do about it.
    fn complete(&self, parts: &[&'static str]) -> bool {
        let Some(missing) = elevate::missing(parts) else {
            return true;
        };
        warn!("No {missing} beside the app");
        dialog::warn(self.owner(), &t1("t_msg_copy_incomplete", missing));
        false
    }

    /// Install our own driver: `vdd driver install` as administrator, which
    /// answers later.
    fn install_driver(&mut self) {
        if self.installing.is_some() || !self.complete(&[elevate::VDD, elevate::DRIVER]) {
            return;
        }
        // Windows asks before a driver it doesn't know the publisher of: say
        // so first.
        if !dialog::ask(self.owner(), &t("t_msg_driver_prompt_ahead"), false) {
            return;
        }
        self.installing = Some(DriverKind::Idd);
        self.look_at_drivers();
        info!("Installing parsec-idd: vdd driver install");
        let proxy = self.proxy.clone();
        let owner = self.owner().map_or(0, |hwnd| hwnd as usize);
        thread::spawn(move || {
            let words = ["driver".to_string(), "install".to_string()];
            let _ = proxy.send_event(UserEvent::Installed(elevate::run_vdd(&words, owner)));
        });
    }

    /// `vdd driver install` ended: its exit code says how.
    fn driver_installed(&mut self, ended: Elevated) {
        self.installing = None;
        let owner = self.owner();
        match ended {
            Elevated::Ran(0) => info!("Installed parsec-idd"),
            Elevated::Ran(RESTART_NEEDED) => {
                info!("Installed parsec-idd; Windows must restart to finish");
                dialog::warn(owner, &t("t_msg_must_restart_pc"));
            }
            Elevated::Ran(code) => {
                warn!("vdd driver install exited with {code:#x}");
                dialog::warn(owner, &t1("t_msg_install_failed", windows_words(code)));
            }
            Elevated::Declined => dialog::warn(owner, &t("t_msg_install_declined")),
            Elevated::Failed(why) => {
                warn!("Can't run vdd driver install ({why})");
                dialog::warn(owner, &t1("t_msg_install_failed", why));
            }
        }
        self.look_at_drivers();
        self.check_fallback();
        self.refresh_model();
        self.request_redraw();
    }

    /// Parsec VDD has no service: install it, as administrator.
    fn install_service(&mut self) {
        if self.installing.is_some() || !self.complete(&[elevate::VDD]) {
            return;
        }
        self.installing = Some(DriverKind::Parsec);
        self.look_at_drivers();
        info!("Installing the service: vdd service install");
        let proxy = self.proxy.clone();
        let owner = self.owner().map_or(0, |hwnd| hwnd as usize);
        thread::spawn(move || {
            let words = ["service".to_string(), "install".to_string()];
            let ended = elevate::run_vdd(&words, owner);
            let _ = proxy.send_event(UserEvent::ServiceInstalled(ended));
        });
    }

    /// `vdd service install` ended: 0 when the service runs.
    fn service_installed(&mut self, ended: Elevated) {
        self.installing = None;
        let owner = self.owner();
        match ended {
            Elevated::Ran(0) => info!("Installed the service"),
            Elevated::Ran(code) => {
                warn!("vdd service install exited with {code:#x}");
                dialog::warn(
                    owner,
                    &t1("t_msg_service_install_failed", code.cast_signed()),
                );
            }
            Elevated::Declined => dialog::warn(owner, &t("t_msg_service_install_declined")),
            Elevated::Failed(why) => {
                warn!("Can't run vdd service install ({why})");
                dialog::warn(owner, &t1("t_msg_service_install_failed", why));
            }
        }
        // The service's start shows at the next look; look now.
        self.service_at = Instant::now();
        self.refresh_model();
        self.request_redraw();
    }

    fn remove_display(&mut self, target: Target) {
        let driver = drivers::driver(target.driver);
        if let Some(settling) = self.settling.take() {
            settling.finish();
        }
        // The others stay as they are, which Windows alone doesn't see to.
        let drivers = DriverKind::ALL.map(drivers::driver);
        match removal::remove(&*driver, target.index, &drivers) {
            Ok(()) => {
                info!("Removed {} display {}", driver.kind().name(), target.index);
                self.close_mirrors(|mirror| mirror.target == target);
            }
            Err(error) => dialog::warn(self.owner(), &drivers::message(&*driver, &error, false)),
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
        self.remove_display(Target {
            driver: driver.kind(),
            index: last.index,
        });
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

    fn update_checked(&mut self, result: Result<Option<Newer>, String>) {
        self.checking = false;
        if let Some(tray) = &self.tray {
            tray.set_checking_update(false);
        }
        match result {
            Ok(Some(newer)) => {
                let words = t1("t_msg_update_available", newer.version());
                if dialog::ask(self.owner(), &words, false) {
                    open(&newer.page());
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

    /// Leave. The fallback display, which is the app's, goes with it; every
    /// other display stays, kept by its driver or by the service.
    fn exit(&mut self, event_loop: &ActiveEventLoop) {
        self.fallback.stop();
        // The mirrors' threads draw on their windows until they end.
        self.close_mirrors(|_| true);
        let until = Instant::now() + MIRRORS_END;
        while self.mirrors.iter().any(Mirror::is_running) && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        self.mirrors.clear();
        self.view = None;
        self.tray = None;
        event_loop.exit();
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        let Some(mut view) = self.view.take() else {
            return;
        };
        let mut actions = Vec::new();
        let mut page_actions = Vec::new();
        let mut rename_actions = Vec::new();
        let model = &self.model;
        let page = &mut self.page;
        let renaming = &mut self.renaming;
        view.draw(|ui, textures| {
            let covered = page.is_some() || renaming.is_some();
            home::show(ui, textures, model, covered, &mut actions);
            if let Some(page) = page.as_mut() {
                page.show(ui, textures, &mut page_actions);
            }
            if let Some(rename) = renaming.as_mut() {
                rename.show(ui, &mut rename_actions);
            }
            home::close(ui, &mut actions);
        });
        self.view = Some(view);
        for action in page_actions {
            self.on_page_action(action);
        }
        for action in rename_actions {
            match action {
                AskAction::Apply => self.rename(),
                AskAction::Cancel => {
                    self.renaming = None;
                    self.request_redraw();
                }
            }
        }
        for action in actions {
            self.on_action(event_loop, action);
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
        self.standing = drivers::standing(self.installing);
        if let Some(tray) = &self.tray {
            tray.refresh(self.standing);
        }
        if self.standing.adding == Adding::NoService {
            info!("Parsec VDD has no service to keep its displays: none can be added on it");
        }
        self.check_fallback();
        self.awake.look();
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
                } else if let Some(pick) = Pick::from_id(&id) {
                    self.pick(event_loop, pick);
                }
            }
            UserEvent::Update(result) => self.update_checked(result),
            UserEvent::DisplaysChanged => {
                self.model_at = self.model_at.min(Instant::now() + SETTLE);
            }
            UserEvent::Applied(words, ended) => self.applied(&words, ended),
            UserEvent::Installed(ended) => self.driver_installed(ended),
            UserEvent::ServiceInstalled(ended) => self.service_installed(ended),
            UserEvent::Mirror(id, news) => self.mirror_news(id, news),
            UserEvent::PointerBack => self.bring_pointer_back(),
            UserEvent::Shot(taken) => self.shot(taken),
            UserEvent::Renamed(result) => self.renamed(result),
            UserEvent::LitAgain => {
                // Nothing is drawn behind the words: have the new display there.
                self.refresh_model();
                self.redraw(event_loop);
                dialog::info(self.owner(), "ParsecDisplay", &t("t_msg_monitor_back"));
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(mirror) = self.mirrors.iter_mut().find(|mirror| mirror.id() == id) {
            match mirror.on_event(&event) {
                Answer::Nothing => {}
                Answer::Close => self.close_mirrors(|mirror| mirror.id() == id),
                Answer::Jump(jump) => self.jump = Some(jump),
                Answer::Menu => self.mirror_menu(id),
            }
            return;
        }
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
            self.page = None;
            self.renaming = None;
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Leaving takes a while, and a check due by then would plug the
        // fallback display back.
        if event_loop.exiting() {
            return;
        }
        let now = Instant::now();
        if now >= self.service_at {
            self.look_at_drivers();
            self.check_fallback();
            self.awake.look();
            self.service_at = now + SERVICE_CHECK;
        }
        let mut wake = self.service_at;
        if let Some(jump) = &mut self.jump {
            if now >= jump.due() && jump.step() {
                self.jump = None;
            } else {
                wake = wake.min(jump.due());
            }
        }
        if self.view.is_some() {
            if now >= self.model_at {
                self.refresh_model();
            }
            wake = wake.min(self.model_at);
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

/// Save a setting `on` or off: false, said, where it can't be.
fn toggle(key: &str, on: bool) -> bool {
    match settings::set(key, settings::on_off(on)) {
        Ok(()) => true,
        Err(error) => {
            warn!("Can't save {key} ({error})");
            dialog::warn(None, &format!("Could not save the setting: {error}."));
            false
        }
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

/// What the page shows: both drivers' displays by their number, the
/// preferred driver's label, and what adding a display comes to.
pub(crate) fn model(installing: Option<DriverKind>) -> Model {
    model_for(None, installing)
}

/// The same with new displays going on `chosen`, whatever the settings say:
/// for a picture of a state this machine isn't in.
pub(crate) fn model_for(chosen: Option<DriverKind>, installing: Option<DriverKind>) -> Model {
    let kept = keeper::running();
    let preferred = chosen.unwrap_or_else(drivers::preferred);
    let mut model = Model::default();
    for kind in DriverKind::ALL {
        let driver = drivers::driver(kind);
        let status = driver.status();
        let installed = status.state != DeviceState::NotInstalled;
        let displays = driver.displays();
        // Ours older than the app, which then can't list its displays.
        let outdated = matches!(displays, Err(vdd_core::Error::Outdated));
        let adding =
            Adding::of(kind, installed, kept, outdated, drivers::servable()).amid(installing, kind);
        // Each installed driver, and ours to install where it's missing.
        if installed || matches!(adding, Adding::Install | Adding::Installing) {
            model.adders.push((kind, adding));
        }
        if let Ok(displays) = displays {
            model.displays.extend(displays);
        }
        if kind == preferred {
            model.adder = adding.adder();
            let name = driver.adapter_name().trim_end_matches(" Adapter");
            model.label = match status.version {
                Some(version) => format!("{name} v{version}"),
                None => name.to_string(),
            };
        }
    }
    // Numbered displays in their order, then any this desktop doesn't show.
    model
        .displays
        .sort_by_key(|display| (display.number == 0, display.number));
    model.scales = model.displays.iter().map(scale).collect();
    model.elsewhere = !topology::on_the_screens();
    model.adders.sort_by_key(|(kind, _)| *kind != preferred);
    model
}

/// How large a display shows text and windows, in percent; 100 where it isn't
/// on this desktop.
fn scale(display: &vdd_core::VirtualDisplay) -> u32 {
    crate::view::screen(&display.device_name)
        .map_or(100, |place| (place.scale * 100.0).round() as u32)
}

/// The app's own folder, `%LOCALAPPDATA%\ParsecDisplay`, for its log.
fn local_folder() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("ParsecDisplay");
    std::fs::create_dir_all(&folder).ok()?;
    Some(folder)
}

/// Windows' own words for one of its errors, where it has any: its plain
/// errors do, the setup's and the signature's come as their number.
fn windows_words(code: u32) -> String {
    match i32::try_from(code) {
        Ok(plain) if code < 0x1_0000 => std::io::Error::from_raw_os_error(plain).to_string(),
        _ => format!("{code:#010x}"),
    }
}

/// The display a menu was made for, as it is now.
pub(crate) fn find(target: Target) -> Option<vdd_core::VirtualDisplay> {
    drivers::driver(target.driver)
        .displays()
        .ok()?
        .into_iter()
        .find(|display| display.index == target.index && !display.device_name.is_empty())
}

/// Have the display just added on, beside every monitor there was before it:
/// true where Windows had turned one of those off, and it's on again. The
/// person who adds a display here sits at that monitor, and would be left with
/// a dark one. Once `enough` says so, it waits no longer for one to go off.
fn settle(
    before: &topology::Before,
    kind: DriverKind,
    index: u32,
    enough: impl Fn() -> bool,
) -> bool {
    // Our own driver's controller sees to it itself.
    if kind == DriverKind::Parsec {
        match parsec::settle(before, index) {
            Ok(Settled::AsItCame) => {}
            Ok(Settled::TurnedOn) => info!("The display came up off: turned it on"),
            Ok(Settled::Extended) => {
                info!("The add made a monitor a copy of another: extended the desktop");
            }
            Err(error) => warn!("Can't turn it on or extend the desktop ({error})"),
        }
    }
    if !before.goes_dark(GOES_DARK, enough) {
        return false;
    }
    match before.light_again() {
        Ok(()) => {
            info!("Windows turned a monitor off for the display, as it remembered: on again");
            true
        }
        Err(error) => {
            warn!("Can't turn a monitor on again ({error})");
            false
        }
    }
}

/// Debug builds only: menu picks by the clock, in seconds, to check what they
/// do: `PARSECDISPLAY_PICKS=0 tile/parsec/0/mirror;5 tile/parsec/0/screenshot`.
#[cfg(debug_assertions)]
fn pick_by_the_clock(proxy: &EventLoopProxy<UserEvent>) {
    for pick in std::env::var("PARSECDISPLAY_PICKS")
        .iter()
        .flat_map(|picks| picks.split(';'))
    {
        let Some((at, id)) = pick.split_once(' ') else {
            continue;
        };
        let (Ok(at), id) = (at.parse(), MenuId::new(id)) else {
            continue;
        };
        let proxy = proxy.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs_f32(at));
            let _ = proxy.send_event(UserEvent::Menu(id));
        });
    }
}

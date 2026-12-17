//! The window: made when opened and dropped, device and renderer with it,
//! when closed. It draws only when egui asks.
//!
//! Like v1's, it has no frame of its own: the page draws its close mark,
//! and dragging the page moves it.

use std::time::Instant;

use egui_directx11::Renderer;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DBT_DEVNODES_CHANGED, GetCursorPos, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    WM_DEVICECHANGE, WM_DISPLAYCHANGE,
};
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::platform::windows::IconExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowId};

use crate::app::UserEvent;
use crate::assets::Textures;
use crate::gfx::Gfx;
use crate::home::{SEMIBOLD, SIZE};

/// The window subclass that hears display changes.
const HOOK_ID: usize = 1;

pub struct View {
    window: Window,
    state: egui_winit::State,
    gfx: Gfx,
    renderer: Renderer,
    textures: Textures,
    /// When egui wants the next frame, if it does.
    repaint_at: Option<Instant>,
    /// Shown once its first frame is drawn.
    shown: bool,
    /// Where the hook sends display changes; freed with the hook.
    hook: *mut EventLoopProxy<UserEvent>,
}

impl View {
    pub fn new(
        event_loop: &ActiveEventLoop,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self, String> {
        let mut attributes = Window::default_attributes()
            .with_title("ParsecDisplay")
            .with_inner_size(LogicalSize::new(SIZE.x, SIZE.y))
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_window_icon(Icon::from_resource(1, None).ok());
        // As v1's: centered on the screen under the pointer.
        if let Some((x, y, ..)) = centered(cursor_monitor()) {
            attributes = attributes.with_position(PhysicalPosition::new(x, y));
        }
        let window = event_loop
            .create_window(attributes)
            .map_err(|error| error.to_string())?;
        drop_shadow(hwnd(&window));
        let gfx = Gfx::new(windows::Win32::Foundation::HWND(hwnd(&window)))?;
        let renderer = Renderer::new(&gfx.device).map_err(|error| error.to_string())?;
        let ctx = egui::Context::default();
        ctx.set_fonts(system_fonts());
        let textures = Textures::load(&ctx);
        let state = egui_winit::State::new(
            ctx,
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(16384),
        );
        let hook = Box::into_raw(Box::new(proxy));
        // SAFETY: a live window of this thread; `hook` lives until the hook
        // is taken off, in `drop`.
        unsafe { SetWindowSubclass(hwnd(&window), Some(on_message), HOOK_ID, hook as usize) };
        Ok(Self {
            window,
            state,
            gfx,
            renderer,
            textures,
            repaint_at: None,
            shown: false,
            hook,
        })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn hwnd(&self) -> HWND {
        hwnd(&self.window)
    }

    pub fn focus(&self) {
        self.window.set_minimized(false);
        self.window.focus_window();
    }

    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    /// The fonts again, for the language now in use.
    pub fn refresh_fonts(&mut self) {
        self.state.egui_ctx().set_fonts(system_fonts());
        self.window.request_redraw();
    }

    pub fn repaint_at(&self) -> Option<Instant> {
        self.repaint_at
    }

    /// Move the window with the pointer, the left button held. winit hands
    /// the button's release back when the move ends.
    pub fn drag(&mut self) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_LBUTTON};
        // Only while the button is down: a move asked for after it's up
        // never starts, and winit then refuses every later one.
        // SAFETY: a plain query of this thread's input state.
        if unsafe { GetKeyState(i32::from(VK_LBUTTON)) } < 0 {
            let _ = self.window.drag_window();
        }
    }

    /// Center the window on the next screen, or the one before, as v1's
    /// Shift and arrow keys did.
    pub fn move_to_screen(&self, forward: bool) {
        let monitors = monitors();
        // SAFETY: a live window.
        let here = unsafe { MonitorFromWindow(self.hwnd(), MONITOR_DEFAULTTONEAREST) };
        let Some(at) = monitors.iter().position(|monitor| *monitor == here) else {
            return;
        };
        let count = monitors.len();
        let next = if forward {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        };
        if next == at {
            return;
        }
        if let Some((x, y, width, height)) = centered(monitors[next]) {
            // SAFETY: a live window.
            unsafe {
                SetWindowPos(
                    self.hwnd(),
                    std::ptr::null_mut(),
                    x,
                    y,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        }
    }

    /// A window event other than a redraw; true when the window is to close.
    pub fn on_event(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::CloseRequested => return true,
            WindowEvent::Resized(size) => {
                self.gfx.resize(size.width, size.height);
                self.window.request_redraw();
            }
            _ => {}
        }
        if self.state.on_window_event(&self.window, event).repaint {
            self.window.request_redraw();
        }
        false
    }

    /// Draw a frame of `ui`; the first one shows the window.
    pub fn draw(&mut self, mut ui: impl FnMut(&mut egui::Ui, &Textures)) {
        let input = self.state.take_egui_input(&self.window);
        let ctx = self.state.egui_ctx().clone();
        let textures = &self.textures;
        let output = ctx.run_ui(input, |root| ui(root, textures));
        let (output, platform, viewports) = egui_directx11::split_output(output);
        self.state.handle_platform_output(&self.window, platform);
        self.repaint_at = viewports
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
        // The buffers take the window's size: made before the window took
        // its own, they can be a row off, and Windows would stretch them.
        let inner = self.window.inner_size();
        if self.gfx.size() != (inner.width, inner.height) {
            self.gfx.resize(inner.width, inner.height);
        }
        let Some(target) = self.gfx.target().cloned() else {
            return;
        };
        self.gfx.clear([0.0, 0.0, 0.0, 1.0]);
        if let Err(error) = self
            .renderer
            .render(&self.gfx.context, &target, &ctx, output)
        {
            log::warn!("Drawing failed ({error})");
        }
        self.gfx.present();
        if !self.shown {
            self.shown = true;
            self.window.set_visible(true);
            self.window.focus_window();
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the window is still alive: its fields drop after this.
        unsafe { RemoveWindowSubclass(self.hwnd(), Some(on_message), HOOK_ID) };
        // SAFETY: made by `Box::into_raw` in `new`, and the hook that used
        // it is off.
        drop(unsafe { Box::from_raw(self.hook) });
    }
}

/// Tell the app when displays come, go or change, as v1 heard it.
unsafe extern "system" fn on_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    if message == WM_DISPLAYCHANGE
        || (message == WM_DEVICECHANGE && wparam == DBT_DEVNODES_CHANGED as usize)
    {
        // SAFETY: the proxy `View::new` gave the hook, alive while it's on.
        let proxy = unsafe { &*(data as *const EventLoopProxy<UserEvent>) };
        let _ = proxy.send_event(UserEvent::DisplaysChanged);
    }
    // SAFETY: passing the message on, as a subclass must.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// v1's shadow: the window manager's frame, one row of it over the window's
/// top. winit's own moves the picture a row down and cuts its last row.
fn drop_shadow(hwnd: HWND) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMNCRP_ENABLED, DWMWA_NCRENDERING_POLICY, DwmExtendFrameIntoClientArea,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Controls::MARGINS;
    let policy = DWMNCRP_ENABLED;
    let margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: 1,
        cyBottomHeight: 0,
    };
    // SAFETY: a live window; the policy and margins are read during the calls.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY as u32,
            (&raw const policy).cast(),
            size_of::<i32>() as u32,
        );
        DwmExtendFrameIntoClientArea(hwnd, &margins);
    }
}

pub(crate) fn hwnd(window: &Window) -> HWND {
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as _,
        _ => std::ptr::null_mut(),
    }
}

pub(crate) fn primary_monitor() -> HMONITOR {
    // SAFETY: a plain query; the primary screen is at the origin.
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

pub(crate) fn cursor_monitor() -> HMONITOR {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: `point` takes the answer.
    unsafe {
        GetCursorPos(&mut point);
        MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST)
    }
}

/// The screens, in the order Windows lists them.
pub(crate) fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        // SAFETY: the list `monitors` passed, alive for the call.
        unsafe { (*(data as *mut Vec<HMONITOR>)).push(monitor) };
        1
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    // SAFETY: `each` only adds to `list`, which outlives the call.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(each),
            &mut list as *mut _ as LPARAM,
        )
    };
    list
}

/// A screen a window can open on.
pub(crate) struct Place {
    /// `\\.\DISPLAYn`.
    pub name: String,
    /// The whole screen, in the desktop's pixels.
    pub area: RECT,
    /// The screen without its taskbar.
    pub work: RECT,
    /// 1 at 100%.
    pub scale: f32,
}

pub(crate) fn place(monitor: HMONITOR) -> Option<Place> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let (mut dpi_x, mut dpi_y) = (96, 96);
    // SAFETY: `info` has its size set; the DPIs take the answer.
    unsafe {
        if GetMonitorInfoW(monitor, (&raw mut info).cast()) == 0 {
            return None;
        }
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    }
    let end = info.szDevice.iter().position(|unit| *unit == 0);
    Some(Place {
        name: String::from_utf16_lossy(&info.szDevice[..end.unwrap_or(info.szDevice.len())]),
        area: info.monitorInfo.rcMonitor,
        work: info.monitorInfo.rcWork,
        scale: dpi_x as f32 / 96.0,
    })
}

/// The screen of this name, `\\.\DISPLAYn`, while it's on the desktop.
pub(crate) fn screen(name: &str) -> Option<Place> {
    monitors()
        .into_iter()
        .filter_map(place)
        .find(|place| place.name == name)
}

/// The window's place and size, in pixels, centered in a screen's work
/// area at the screen's scale.
fn centered(monitor: HMONITOR) -> Option<(i32, i32, i32, i32)> {
    let Place { work, scale, .. } = place(monitor)?;
    let (width, height) = (
        (SIZE.x * scale).round() as i32,
        (SIZE.y * scale).round() as i32,
    );
    Some((
        work.left + (work.right - work.left - width) / 2,
        work.top + (work.bottom - work.top - height) / 2,
        width,
        height,
    ))
}

/// Segoe UI from Windows' fonts, egui bundles none; and its semibold, for
/// the tiles' numbers. In Chinese, Microsoft YaHei UI after them, as WPF
/// fell back to it: 20 MB, so only then, and only while the window is open.
pub(crate) fn system_fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::empty();
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    let folder = std::path::Path::new(&windows).join("Fonts");
    let mut load = |name: &str, file: &str| {
        let bytes = std::fs::read(folder.join(file)).ok()?;
        fonts.font_data.insert(
            name.into(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        Some(name.to_string())
    };
    let mut regular: Vec<String> = load("Segoe UI", "segoeui.ttf").into_iter().collect();
    let mut semibold: Vec<String> = load("Segoe UI Semibold", "seguisb.ttf")
        .into_iter()
        .chain(regular.iter().cloned())
        .collect();
    if crate::i18n::current() == "zh" {
        // The collection's second face is Microsoft YaHei UI.
        if let Ok(bytes) = std::fs::read(folder.join("msyh.ttc")) {
            let mut data = egui::FontData::from_owned(bytes);
            data.index = 1;
            fonts
                .font_data
                .insert("Microsoft YaHei UI".into(), std::sync::Arc::new(data));
            regular.push("Microsoft YaHei UI".into());
            semibold.push("Microsoft YaHei UI".into());
        }
    }
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.insert(family, regular.clone());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name(SEMIBOLD.into()), semibold);
    fonts
}

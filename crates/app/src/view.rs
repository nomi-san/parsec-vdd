//! The window: made when opened and dropped, device and renderer with it,
//! when closed. It draws only when egui asks.

use std::time::Instant;

use egui_directx11::Renderer;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::platform::windows::IconExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowId};

use crate::gfx::Gfx;

pub struct View {
    window: Window,
    state: egui_winit::State,
    gfx: Gfx,
    renderer: Renderer,
    /// When egui wants the next frame, if it does.
    repaint_at: Option<Instant>,
}

impl View {
    pub fn new(event_loop: &ActiveEventLoop) -> Result<Self, String> {
        let window = event_loop
            .create_window(
                Window::default_attributes()
                    .with_title("ParsecDisplay")
                    .with_inner_size(LogicalSize::new(800.0, 450.0))
                    .with_window_icon(Icon::from_resource(1, None).ok()),
            )
            .map_err(|error| error.to_string())?;
        let gfx = Gfx::new(windows::Win32::Foundation::HWND(hwnd(&window)))?;
        let renderer = Renderer::new(&gfx.device).map_err(|error| error.to_string())?;
        let ctx = egui::Context::default();
        ctx.set_fonts(system_fonts());
        let state = egui_winit::State::new(
            ctx,
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(16384),
        );
        window.request_redraw();
        Ok(Self {
            window,
            state,
            gfx,
            renderer,
            repaint_at: None,
        })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn hwnd(&self) -> windows_sys::Win32::Foundation::HWND {
        hwnd(&self.window)
    }

    pub fn focus(&self) {
        self.window.set_minimized(false);
        self.window.focus_window();
    }

    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    pub fn repaint_at(&self) -> Option<Instant> {
        self.repaint_at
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

    /// Draw a frame of `ui`.
    pub fn draw(&mut self, ui: impl FnMut(&mut egui::Ui)) {
        let input = self.state.take_egui_input(&self.window);
        let ctx = self.state.egui_ctx().clone();
        let output = ctx.run_ui(input, ui);
        let (output, platform, viewports) = egui_directx11::split_output(output);
        self.state.handle_platform_output(&self.window, platform);
        self.repaint_at = viewports
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
        let Some(target) = self.gfx.target().cloned() else {
            return;
        };
        self.gfx.clear([0.08, 0.08, 0.1, 1.0]);
        if let Err(error) = self
            .renderer
            .render(&self.gfx.context, &target, &ctx, output)
        {
            log::warn!("Drawing failed ({error})");
        }
        self.gfx.present();
    }
}

fn hwnd(window: &Window) -> windows_sys::Win32::Foundation::HWND {
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as _,
        _ => std::ptr::null_mut(),
    }
}

/// Segoe UI from Windows' fonts: egui bundles none.
fn system_fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::empty();
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    let path = std::path::Path::new(&windows).join(r"Fonts\segoeui.ttf");
    if let Ok(bytes) = std::fs::read(path) {
        fonts.font_data.insert(
            "Segoe UI".into(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts.families.insert(family, vec!["Segoe UI".into()]);
        }
    }
    fonts
}

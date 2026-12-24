//! The window, on Wayland: made when opened and dropped when closed, as a
//! Wayland window can't be hidden. It draws with OpenGL, and only when egui
//! asks. Closed, it leaves nothing behind, in this program or on the GPU.
//!
//! Like Windows', it has no frame of its own: the page draws its close mark,
//! and dragging the page moves it. Where it opens is KWin's to say.

use std::ffi::CStr;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Instant;

use egui_glow::{Painter, glow};
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, PossiblyCurrentContext};
use glutin::display::{Display, DisplayApiPreference};
use glutin::prelude::*;
use glutin::surface::{Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use log::warn;
use winit::dpi::LogicalSize;
use winit::event::{DeviceId, ElementState, MouseButton, Touch, TouchPhase, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{ActivationToken, Window, WindowId};

use super::touch::Touches;
use super::{APP, fonts, icon};
use crate::assets::Textures;
use crate::home::SIZE;

pub struct View {
    state: egui_winit::State,
    painter: Painter,
    textures: Textures,
    /// When egui wants the next frame, if it does.
    repaint_at: Option<Instant>,
    opened: Instant,
    size: (u32, u32),
    /// The finger that is the pointer to the page: the first one down.
    finger: Option<Touch>,
    touches: Option<Touches>,
    // In the order they are to be dropped.
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    _driver: Driver,
    window: Window,
}

impl View {
    /// Open it; `token` lets it come to the front.
    pub fn new(event_loop: &ActiveEventLoop, token: Option<String>) -> Result<Self, String> {
        let mut attributes = Window::default_attributes()
            .with_title("ParsecDisplay")
            .with_inner_size(LogicalSize::new(SIZE.x, SIZE.y))
            .with_decorations(false)
            .with_resizable(false)
            // By this name the desktop finds its `.desktop` file.
            .with_name(APP, "");
        if let Some(token) = token {
            attributes = attributes.with_activation_token(ActivationToken::from_raw(token));
        }
        let window = event_loop
            .create_window(attributes)
            .map_err(|error| error.to_string())?;
        if let Err(error) = icon::give(&window) {
            warn!("The window has no icon of its own ({error})");
        }
        let touches = Touches::of(&window);
        if let Err(error) = &touches {
            warn!("No finger can move the window ({error})");
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts::system()?);
        let textures = Textures::load(&ctx);
        let size = size(&window);
        let (surface, context, driver, gl) = open_gl(&window, size)
            .map_err(|error| format!("This desktop gives no OpenGL to draw with: {error}."))?;
        let painter =
            Painter::new(Arc::new(gl), "", None, false).map_err(|error| error.to_string())?;
        let state = egui_winit::State::new(
            ctx,
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(painter.max_texture_side()),
        );
        window.request_redraw();
        Ok(Self {
            state,
            painter,
            textures,
            repaint_at: None,
            opened: Instant::now(),
            size,
            finger: None,
            touches: touches.ok(),
            surface,
            context,
            _driver: driver,
            window,
        })
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    pub fn request_redraw(&self) {
        self.window.request_redraw();
    }

    pub fn repaint_at(&self) -> Option<Instant> {
        self.repaint_at
    }

    pub fn opened(&self) -> Instant {
        self.opened
    }

    /// Where the pointer is, or was last, on the page.
    pub fn pointer(&self) -> Option<egui::Pos2> {
        let ctx = self.state.egui_ctx();
        ctx.input(|input| input.pointer.latest_pos())
    }

    /// The fonts again, for the language now in use.
    pub fn refresh_fonts(&self) {
        match fonts::system() {
            Ok(fonts) => self.state.egui_ctx().set_fonts(fonts),
            Err(error) => warn!("{error}"),
        }
        self.window.request_redraw();
    }

    /// Move the window with what pressed on the page, the mouse or a finger. The
    /// desktop has it from then on, and tells no one when it is let go: as far
    /// as the page knows, it is now.
    pub fn drag(&mut self) {
        let let_go = if let Some(finger) = self.finger {
            let touches = self.touches.as_mut();
            touches
                .is_some_and(|touches| touches.move_window(finger.id))
                .then_some(WindowEvent::Touch(Touch {
                    phase: TouchPhase::Ended,
                    ..finger
                }))
        } else {
            let moves = self.window.drag_window().is_ok();
            moves.then_some(WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state: ElementState::Released,
                button: MouseButton::Left,
            })
        };
        if let Some(let_go) = let_go {
            self.on_event(&let_go);
        }
    }

    /// A window event other than a redraw; true when the window is to close.
    pub fn on_event(&mut self, event: &WindowEvent) -> bool {
        if matches!(event, WindowEvent::CloseRequested) {
            return true;
        }
        if let Some(touches) = &mut self.touches {
            touches.listen();
        }
        if let WindowEvent::Touch(touch) = event {
            match touch.phase {
                TouchPhase::Started => {
                    self.finger.get_or_insert(*touch);
                }
                TouchPhase::Moved => {}
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    self.finger = self.finger.filter(|finger| finger.id != touch.id);
                }
            }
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
        let mut output = ctx.run_ui(input, |root| ui(root, textures));
        self.state
            .handle_platform_output(&self.window, output.platform_output);
        self.repaint_at = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
        let size = size(&self.window);
        if self.size != size {
            self.size = size;
            let (width, height) = (nonzero(size.0), nonzero(size.1));
            self.surface.resize(&self.context, width, height);
        }
        let shapes = ctx.tessellate(output.shapes, output.pixels_per_point);
        self.painter.clear(size.into(), [0.0, 0.0, 0.0, 1.0]);
        self.painter.paint_and_update_textures(
            size.into(),
            output.pixels_per_point,
            &shapes,
            &mut output.textures_delta,
        );
        self.window.pre_present_notify();
        if let Err(error) = self.surface.swap_buffers(&self.context) {
            warn!("Drawing failed ({error})");
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // While its context is still there.
        self.painter.destroy();
        // One in use would outlive the window.
        if let Err(error) = self.context.make_not_current_in_place() {
            warn!("The GPU may keep what the window had ({error})");
        }
    }
}

/// The link to the GPU's driver, cut when dropped. Nothing else does that, and
/// the driver would keep its threads and tens of megabytes for it.
struct Driver(Display);

impl Drop for Driver {
    fn drop(&mut self) {
        let Display::Egl(display) = &self.0;
        // SAFETY: only the window drew with it, and what it had is gone.
        unsafe { display.clone().terminate() };
    }
}

type Drawing = (
    Surface<WindowSurface>,
    PossiblyCurrentContext,
    Driver,
    glow::Context,
);

fn open_gl(window: &Window, size: (u32, u32)) -> Result<Drawing, Box<dyn std::error::Error>> {
    let display = window.display_handle()?.as_raw();
    let handle = window.window_handle()?.as_raw();
    // SAFETY: the event loop's connection to the desktop, which outlives the
    // window and all that is made here.
    let display = unsafe { Display::new(display, DisplayApiPreference::Egl)? };
    // egui draws flat, back to front: it uses neither depth nor stencil.
    let template = ConfigTemplateBuilder::new()
        .compatible_with_native_window(handle)
        .with_depth_size(0)
        .with_stencil_size(0)
        .build();
    // SAFETY: the template names a live window.
    let config = unsafe { display.find_configs(template)? }
        .min_by_key(|config| config.num_samples())
        .ok_or("no format of pixels fits")?;
    let desktop = ContextAttributesBuilder::new().build(Some(handle));
    let embedded = ContextAttributesBuilder::new()
        .with_context_api(ContextApi::Gles(None))
        .build(Some(handle));
    let (width, height) = (nonzero(size.0), nonzero(size.1));
    let attributes = SurfaceAttributesBuilder::<WindowSurface>::new().build(handle, width, height);
    // SAFETY: a live window, dropped after the context and the surface.
    let (context, surface) = unsafe {
        let context = display
            .create_context(&config, &desktop)
            .or_else(|_| display.create_context(&config, &embedded))?;
        (
            context,
            display.create_window_surface(&config, &attributes)?,
        )
    };
    let context = context.make_current(&surface)?;
    // The desktop says when to draw; waiting here too would hold up the app
    // while nobody sees the window.
    if let Err(error) = surface.set_swap_interval(&context, SwapInterval::DontWait) {
        warn!("Drawing may wait for the screen ({error})");
    }
    let load = |name: &CStr| display.get_proc_address(name);
    // SAFETY: the context is current, and these are its functions.
    let gl = unsafe { glow::Context::from_loader_function_cstr(load) };
    Ok((surface, context, Driver(display), gl))
}

fn size(window: &Window) -> (u32, u32) {
    let size = window.inner_size();
    (size.width.max(1), size.height.max(1))
}

fn nonzero(length: u32) -> NonZeroU32 {
    NonZeroU32::new(length).unwrap_or(NonZeroU32::MIN)
}

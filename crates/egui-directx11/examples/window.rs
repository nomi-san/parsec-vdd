//! A window on winit and egui-winit, rendered through this crate on a
//! hardware Direct3D 11 device, or on WARP when there is none or
//! `EGUI_D3D11_WARP=1`. It draws only when egui asks: idle, it draws nothing.
//!
//! `cargo run -p egui-directx11 --example window [-- --quit-after SECONDS]`
//! prints how many frames were drawn when it quits.

#[cfg(windows)]
fn main() {
    let quit_after = std::env::args()
        .skip_while(|arg| arg != "--quit-after")
        .nth(1)
        .and_then(|seconds| seconds.parse().ok())
        .map(std::time::Duration::from_secs_f64);
    let event_loop = winit::event_loop::EventLoop::new().unwrap();
    let mut app = app::App::new(quit_after);
    event_loop.run_app(&mut app).unwrap();
    println!("frames drawn: {}", app.frames);
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod app {
    use std::time::{Duration, Instant};

    use egui_directx11::Renderer;
    use windows::Win32::Foundation::{HMODULE, HWND};
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
        D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
        ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView,
        ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
        DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
        DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice,
        IDXGIFactory2, IDXGISwapChain1,
    };
    use windows::core::Interface;
    use winit::application::ApplicationHandler;
    use winit::dpi::LogicalSize;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, ControlFlow};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::{Window, WindowId};

    pub struct App {
        quit_after: Option<Duration>,
        started: Instant,
        pub frames: u64,
        clicks: u32,
        text: String,
        value: f32,
        view: Option<View>,
    }

    /// The window and everything drawn into it, made together and dropped
    /// together.
    struct View {
        window: Window,
        state: egui_winit::State,
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        swap_chain: IDXGISwapChain1,
        target: Option<ID3D11RenderTargetView>,
        renderer: Renderer,
        adapter: String,
        /// When egui wants the next frame, if it does.
        repaint_at: Option<Instant>,
    }

    impl App {
        pub fn new(quit_after: Option<Duration>) -> Self {
            Self {
                quit_after,
                started: Instant::now(),
                frames: 0,
                clicks: 0,
                text: "Type here".into(),
                value: 60.0,
                view: None,
            }
        }

        fn draw(&mut self) {
            let Some(view) = self.view.as_mut() else {
                return;
            };
            let input = view.state.take_egui_input(&view.window);
            let ctx = view.state.egui_ctx().clone();
            let frames = self.frames + 1;
            let adapter = view.adapter.clone();
            let (clicks, text, value) =
                (&mut self.clicks, &mut self.text, &mut self.value);
            let output = ctx.run_ui(input, |ui| {
                ui.heading("egui on Direct3D 11");
                ui.label(format!("Adapter: {adapter}"));
                if ui.button(format!("Clicked {clicks} times")).clicked() {
                    *clicks += 1;
                }
                ui.add(egui::Slider::new(value, 24.0..=240.0).text("Hz"));
                ui.text_edit_singleline(text);
                ui.label("Idle, this window draws nothing.");
            });
            let (output, platform, viewports) =
                egui_directx11::split_output(output);
            view.state.handle_platform_output(&view.window, platform);
            view.repaint_at =
                viewports.get(&egui::ViewportId::ROOT).and_then(|viewport| {
                    Instant::now().checked_add(viewport.repaint_delay)
                });
            if std::env::var_os("EGUI_D3D11_TRACE").is_some() && frames <= 12 {
                let delay = viewports
                    .get(&egui::ViewportId::ROOT)
                    .map(|viewport| viewport.repaint_delay);
                eprintln!("frame {frames}: repaint in {delay:?}");
            }

            let Some(target) = view.target.as_ref() else {
                return;
            };
            // SAFETY: a target of this device's swap chain.
            unsafe {
                view.context
                    .ClearRenderTargetView(target, &[0.08, 0.08, 0.1, 1.0]);
            }
            if let Err(error) =
                view.renderer.render(&view.context, target, &ctx, output)
            {
                eprintln!("render failed: {error}");
            }
            // SAFETY: the window's own swap chain.
            let _ = unsafe { view.swap_chain.Present(1, DXGI_PRESENT(0)) };
            self.frames = frames;
        }
    }

    impl ApplicationHandler for App {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            if self.view.is_none() {
                self.view = Some(View::new(event_loop));
            }
        }

        fn window_event(
            &mut self,
            event_loop: &ActiveEventLoop,
            _: WindowId,
            event: WindowEvent,
        ) {
            let Some(view) = self.view.as_mut() else {
                return;
            };
            // egui-winit answers "repaint" to the redraw itself: drawing is
            // the answer to it, not a reason for another.
            if event == WindowEvent::RedrawRequested {
                self.draw();
                return;
            }
            if view.state.on_window_event(&view.window, &event).repaint {
                view.window.request_redraw();
            }
            match event {
                WindowEvent::CloseRequested => event_loop.exit(),
                WindowEvent::Resized(size) => {
                    view.resize(size.width, size.height)
                },
                _ => {},
            }
        }

        fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
            let quit_at = self.quit_after.map(|after| self.started + after);
            if quit_at.is_some_and(|at| Instant::now() >= at) {
                event_loop.exit();
                return;
            }
            let repaint_at =
                self.view.as_ref().and_then(|view| view.repaint_at);
            if repaint_at.is_some_and(|at| Instant::now() >= at)
                && let Some(view) = self.view.as_mut()
            {
                view.repaint_at = None;
                view.window.request_redraw();
            }
            let wake = [repaint_at, quit_at].into_iter().flatten().min();
            event_loop.set_control_flow(match wake {
                Some(at) => ControlFlow::WaitUntil(at),
                None => ControlFlow::Wait,
            });
        }
    }

    impl View {
        fn new(event_loop: &ActiveEventLoop) -> Self {
            let window = event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("egui-directx11")
                        .with_inner_size(LogicalSize::new(480.0, 280.0)),
                )
                .unwrap();
            let hwnd = match window.window_handle().unwrap().as_raw() {
                RawWindowHandle::Win32(handle) => HWND(handle.hwnd.get() as _),
                _ => unreachable!("a Win32 window"),
            };
            let warp = std::env::var_os("EGUI_D3D11_WARP")
                .is_some_and(|value| value == "1");
            let (device, context) = (!warp)
                .then(|| device(D3D_DRIVER_TYPE_HARDWARE))
                .flatten()
                .or_else(|| device(D3D_DRIVER_TYPE_WARP))
                .expect("no Direct3D 11 device, not even WARP");
            let dxgi: IDXGIDevice = device.cast().unwrap();
            // SAFETY: plain COM calls on live objects.
            let (adapter, swap_chain) = unsafe {
                let adapter: IDXGIAdapter = dxgi.GetAdapter().unwrap();
                let desc = adapter.GetDesc().unwrap();
                let name = String::from_utf16_lossy(&desc.Description)
                    .trim_end_matches('\0')
                    .to_string();
                let factory: IDXGIFactory2 = adapter.GetParent().unwrap();
                let swap_chain = factory
                    .CreateSwapChainForHwnd(
                        &device,
                        hwnd,
                        &DXGI_SWAP_CHAIN_DESC1 {
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                            BufferCount: 2,
                            Scaling: DXGI_SCALING_STRETCH,
                            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                            ..Default::default()
                        },
                        None,
                        None,
                    )
                    .unwrap();
                (name, swap_chain)
            };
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
            let renderer = Renderer::new(&device).unwrap();
            let mut view = Self {
                window,
                state,
                device,
                context,
                swap_chain,
                target: None,
                renderer,
                adapter,
                repaint_at: None,
            };
            view.target = view.target_view();
            view.window.request_redraw();
            view
        }

        fn target_view(&self) -> Option<ID3D11RenderTargetView> {
            // SAFETY: the swap chain's first buffer, a view of it.
            unsafe {
                let buffer: ID3D11Texture2D =
                    self.swap_chain.GetBuffer(0).ok()?;
                let mut view = None;
                self.device
                    .CreateRenderTargetView(&buffer, None, Some(&mut view))
                    .ok()?;
                view
            }
        }

        fn resize(&mut self, width: u32, height: u32) {
            if width == 0 || height == 0 {
                return;
            }
            // The buffers can't be resized while a view of them lives.
            self.target = None;
            // SAFETY: no view of the buffers is left.
            let resized = unsafe {
                self.swap_chain.ResizeBuffers(
                    0,
                    width,
                    height,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
            };
            if resized.is_ok() {
                self.target = self.target_view();
            }
            self.window.request_redraw();
        }
    }

    /// Segoe UI from Windows' fonts: egui bundles no fonts by default.
    fn system_fonts() -> egui::FontDefinitions {
        let mut fonts = egui::FontDefinitions::empty();
        let windows =
            std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
        let path = std::path::Path::new(&windows).join(r"Fonts\segoeui.ttf");
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(
                "Segoe UI".into(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            for family in
                [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
            {
                fonts.families.insert(family, vec!["Segoe UI".into()]);
            }
        }
        fonts
    }

    fn device(
        kind: D3D_DRIVER_TYPE,
    ) -> Option<(ID3D11Device, ID3D11DeviceContext)> {
        let mut device = None;
        let mut context = None;
        // SAFETY: the out parameters take the new device and context.
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[
                    D3D_FEATURE_LEVEL_11_0,
                    D3D_FEATURE_LEVEL_10_1,
                    D3D_FEATURE_LEVEL_10_0,
                ]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ok()?;
        }
        Some((device?, context?))
    }
}

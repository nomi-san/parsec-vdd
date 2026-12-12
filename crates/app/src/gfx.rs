//! The window's Direct3D 11 device and swap chain, on the GPU or, where
//! there's none (a VM, Remote Desktop), on WARP.

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISwapChain1,
};
use windows::core::Interface;

pub struct Gfx {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    target: Option<ID3D11RenderTargetView>,
}

impl Gfx {
    pub fn new(hwnd: HWND) -> Result<Self, String> {
        let (device, context) = device(D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|| device(D3D_DRIVER_TYPE_WARP))
            .ok_or("No Direct3D 11 device, not even WARP")?;
        let failed = |error: windows::core::Error| format!("Direct3D 11: {error}");
        // SAFETY: plain COM calls on live objects.
        let swap_chain = unsafe {
            let dxgi: IDXGIDevice = device.cast().map_err(failed)?;
            let factory: IDXGIFactory2 = dxgi
                .GetAdapter()
                .and_then(|adapter| adapter.GetParent())
                .map_err(failed)?;
            factory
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
                        // Never stretched: the window's shadow takes a row
                        // of its client area, and a stretched picture blurs.
                        Scaling: DXGI_SCALING_NONE,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                        ..Default::default()
                    },
                    None,
                    None,
                )
                .map_err(failed)?
        };
        let mut gfx = Self {
            device,
            context,
            swap_chain,
            target: None,
        };
        gfx.target = gfx.target_view();
        Ok(gfx)
    }

    pub fn target(&self) -> Option<&ID3D11RenderTargetView> {
        self.target.as_ref()
    }

    /// The buffers' size, in pixels.
    pub fn size(&self) -> (u32, u32) {
        // SAFETY: a plain query of the window's own swap chain.
        unsafe { self.swap_chain.GetDesc1() }.map_or((0, 0), |desc| (desc.Width, desc.Height))
    }

    pub fn clear(&self, color: [f32; 4]) {
        if let Some(target) = &self.target {
            // SAFETY: a target of this device's swap chain.
            unsafe { self.context.ClearRenderTargetView(target, &color) };
        }
    }

    pub fn present(&self) {
        // SAFETY: the window's own swap chain.
        let _ = unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) };
    }

    pub fn resize(&mut self, width: u32, height: u32) {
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
    }

    fn target_view(&self) -> Option<ID3D11RenderTargetView> {
        // SAFETY: the swap chain's first buffer, and a view of it.
        unsafe {
            let buffer: ID3D11Texture2D = self.swap_chain.GetBuffer(0).ok()?;
            let mut view = None;
            self.device
                .CreateRenderTargetView(&buffer, None, Some(&mut view))
                .ok()?;
            view
        }
    }
}

fn device(kind: D3D_DRIVER_TYPE) -> Option<(ID3D11Device, ID3D11DeviceContext)> {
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

//! A window's Direct3D 11 buffers: the app's window's on the GPU or, where
//! there's none (a VM, Remote Desktop), on WARP; a mirror's on its display's
//! GPU. And a picture drawn with no window.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_PRESENT_DO_NOT_WAIT, DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISwapChain1, IDXGISwapChain2,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::Interface;

pub struct Gfx {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    flags: DXGI_SWAP_CHAIN_FLAG,
    /// Signals, once a frame, when the window can take the next one.
    turn: Option<HANDLE>,
    target: Option<ID3D11RenderTargetView>,
}

impl Gfx {
    /// The app's window's, on the GPU Windows lists first, else on WARP.
    pub fn new(hwnd: HWND) -> Result<Self, String> {
        let (device, context) = device(D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|| device(D3D_DRIVER_TYPE_WARP))
            .ok_or("No Direct3D 11 device, not even WARP")?;
        Self::build(device, context, hwnd, DXGI_SWAP_CHAIN_FLAG(0))
    }

    /// On a device of the caller's, and one frame at a time: [`Self::wait`]
    /// says when the window can take the next, so what's drawn is the newest
    /// there is and never queues.
    pub fn paced(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        hwnd: HWND,
    ) -> Result<Self, String> {
        let mut gfx = Self::build(
            device,
            context,
            hwnd,
            DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
        )?;
        // SAFETY: the swap chain was made with the flag these calls need.
        unsafe {
            let chain: IDXGISwapChain2 = gfx.swap_chain.cast().map_err(failed)?;
            chain.SetMaximumFrameLatency(1).map_err(failed)?;
            gfx.turn = Some(chain.GetFrameLatencyWaitableObject());
        }
        Ok(gfx)
    }

    fn build(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        hwnd: HWND,
        flags: DXGI_SWAP_CHAIN_FLAG,
    ) -> Result<Self, String> {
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
                        Flags: flags.0 as u32,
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
            flags,
            turn: None,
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

    /// Show the frame; false when it can't be. A paced window never waits
    /// here: it's refused while it has no room for another frame.
    pub fn present(&self) -> bool {
        let flags = match self.turn {
            Some(_) => DXGI_PRESENT_DO_NOT_WAIT,
            None => DXGI_PRESENT(0),
        };
        // SAFETY: the window's own swap chain.
        unsafe { self.swap_chain.Present(1, flags) }.is_ok()
    }

    /// Wait up to `timeout` milliseconds for the window to take another
    /// frame. Each frame presented answers one wait.
    pub fn wait(&self, timeout: u32) -> bool {
        // SAFETY: the swap chain's own handle, open until `self` drops.
        self.turn
            .is_none_or(|turn| unsafe { WaitForSingleObject(turn, timeout) } == WAIT_OBJECT_0)
    }

    /// Let go of the window at once, so buffers on another device can be
    /// made for it: it has room for one set.
    pub fn close(self) {
        let context = self.context.clone();
        drop(self);
        // Windows puts off letting the buffers go until the context is
        // cleared and flushed.
        // SAFETY: a live context.
        unsafe {
            context.ClearState();
            context.Flush();
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        // The buffers can't be resized while a view of them lives.
        self.target = None;
        // SAFETY: no view of the buffers is left.
        let resized = unsafe {
            self.swap_chain
                .ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, self.flags)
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

impl Drop for Gfx {
    fn drop(&mut self) {
        if let Some(turn) = self.turn {
            // SAFETY: the handle the swap chain gave, closed once.
            let _ = unsafe { CloseHandle(turn) };
        }
    }
}

fn failed(error: windows::core::Error) -> String {
    format!("Direct3D 11: {error}")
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
            // No lower: egui's shaders need it, and where a GPU lacks it,
            // WARP has it.
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .ok()?;
    }
    Some((device?, context?))
}

/// A picture drawn with no window: a texture to draw on, and one to read it
/// back from.
pub struct Offscreen {
    #[cfg(any(test, debug_assertions))]
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub target: ID3D11RenderTargetView,
    texture: ID3D11Texture2D,
    staging: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
}

impl Offscreen {
    /// On the GPU Windows lists first, else on WARP: for debug builds'
    /// snapshots of the window.
    #[cfg(debug_assertions)]
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let (device, context) = device(D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|| device(D3D_DRIVER_TYPE_WARP))
            .ok_or("No Direct3D 11 device, not even WARP")?;
        Self::on(device, context, width, height)
    }

    /// On WARP, which every PC has and which draws alike on all.
    #[cfg(test)]
    pub fn on_warp(width: u32, height: u32) -> Result<Self, String> {
        let (device, context) = device(D3D_DRIVER_TYPE_WARP).ok_or("No WARP")?;
        Self::on(device, context, width, height)
    }

    /// On a device of the caller's.
    pub fn on(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut texture, mut staging, mut target) = (None, None, None);
        // SAFETY: plain COM calls with filled-in descriptions.
        unsafe {
            device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .map_err(failed)?;
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .map_err(failed)?;
        }
        let texture = texture.ok_or("No texture")?;
        // SAFETY: a view of the texture just made.
        unsafe {
            device
                .CreateRenderTargetView(&texture, None, Some(&mut target))
                .map_err(failed)?;
        }
        Ok(Self {
            #[cfg(any(test, debug_assertions))]
            device,
            context,
            target: target.ok_or("No target")?,
            texture,
            staging: staging.ok_or("No staging texture")?,
            width,
            height,
        })
    }

    #[cfg(debug_assertions)]
    pub fn clear(&self, color: [f32; 4]) {
        // SAFETY: this device's own target.
        unsafe { self.context.ClearRenderTargetView(&self.target, &color) };
    }

    /// The picture, as RGBA rows.
    pub fn read(&self) -> Result<Vec<u8>, String> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are this device's and the same size; the
        // mapping is read within its row pitch and undone after.
        unsafe {
            self.context.CopyResource(&self.staging, &self.texture);
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(failed)?;
            let row = self.width as usize * 4;
            let mut rgba = Vec::with_capacity(row * self.height as usize);
            for y in 0..self.height as usize {
                let line = std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize),
                    row,
                );
                for [blue, green, red, _] in line.as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[*red, *green, *blue, 255]);
                }
            }
            self.context.Unmap(&self.staging, 0);
            Ok(rgba)
        }
    }
}

//! The GPUs, and which one renders a driver's displays: the GPU that renders
//! an indirect display lists the display's output as its own. DXGI also lists
//! every indirect display adapter as a GPU under its render GPU's name; those
//! are left out, as are software adapters.

/// A GPU that renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    /// Its number in this list, in DXGI's order: the order the drivers search
    /// when they pick a GPU by vendor. DXGI moves a GPU up once it has an
    /// output, so a number holds only until displays move.
    pub index: usize,
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// `HighPart << 32 | LowPart`; changes at every boot.
    pub luid: i64,
    /// A display of the driver asked about is listed under it.
    pub renders: bool,
}

/// Vendor IDs a person may name.
pub mod vendor {
    pub const NVIDIA: u16 = 0x10DE;
    pub const AMD: u16 = 0x1002;
    pub const INTEL: u16 = 0x8086;

    /// `nvidia`, `amd` or `intel`, any case.
    pub fn named(name: &str) -> Option<u16> {
        match name.to_ascii_lowercase().as_str() {
            "nvidia" => Some(NVIDIA),
            "amd" => Some(AMD),
            "intel" => Some(INTEL),
            _ => None,
        }
    }

    /// v1's name for a vendor.
    pub fn name(id: u32) -> Option<&'static str> {
        match u16::try_from(id).ok()? {
            NVIDIA => Some("NVIDIA"),
            AMD => Some("AMD"),
            INTEL => Some("Intel"),
            _ => None,
        }
    }
}

#[cfg(windows)]
pub use list::{Order, in_order, is_indirect, list, show_true_outputs};

#[cfg(windows)]
mod list {
    use std::ffi::c_void;
    use std::mem::{size_of, transmute, zeroed};
    use std::sync::Once;

    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1, IDXGIFactory1, IDXGIFactory6,
    };
    use windows_sys::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::s;

    use super::Gpu;
    use crate::wide::from_wide;

    /// The GPUs that render, in DXGI's order, each marked if a display whose
    /// monitor ID contains `monitor_id` is listed under it.
    pub fn list(monitor_id: &str) -> Vec<Gpu> {
        show_true_outputs();
        let mut gpus = Vec::new();
        // SAFETY: a plain factory, released when dropped.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
            return gpus;
        };
        for index in 0.. {
            // SAFETY: the factory above; the end of the list is an error.
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            if let Some(gpu) = describe(&adapter, gpus.len()) {
                gpus.push(Gpu {
                    renders: lists(&adapter, monitor_id),
                    ..gpu
                });
            }
        }
        gpus
    }

    /// An order Windows lists the GPUs in.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Order {
        /// The fastest first.
        Performance,
        /// The power-saving one first: the integrated GPU where there is one.
        Power,
    }

    /// The GPUs that render, in Windows' own order for `order`; what they list
    /// isn't asked. None before Windows 10 1803, which has no such orders.
    pub fn in_order(order: Order) -> Vec<Gpu> {
        let preference = match order {
            Order::Performance => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
            Order::Power => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        };
        let mut gpus = Vec::new();
        // SAFETY: a plain factory, released when dropped.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory6>() }) else {
            return gpus;
        };
        for index in 0.. {
            // SAFETY: the factory above; the end of the list is an error.
            let Ok(adapter) =
                (unsafe { factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, preference) })
            else {
                break;
            };
            gpus.extend(describe(&adapter, gpus.len()));
        }
        gpus
    }

    /// The adapter as a GPU; none for one that doesn't render.
    fn describe(adapter: &IDXGIAdapter1, index: usize) -> Option<Gpu> {
        // SAFETY: a live adapter.
        let desc = unsafe { adapter.GetDesc1() }.ok()?;
        let luid =
            (i64::from(desc.AdapterLuid.HighPart) << 32) | i64::from(desc.AdapterLuid.LowPart);
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || !renders(luid) {
            return None;
        }
        Some(Gpu {
            index,
            name: from_wide(&desc.Description),
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            luid,
            renders: false,
        })
    }

    /// An output of `adapter` shows a monitor whose ID contains `monitor_id`.
    fn lists(adapter: &IDXGIAdapter1, monitor_id: &str) -> bool {
        let wanted = monitor_id.to_ascii_uppercase();
        for index in 0.. {
            // SAFETY: the adapter listed by `list`; the end is an error.
            let Ok(output) = (unsafe { adapter.EnumOutputs(index) }) else {
                return false;
            };
            // SAFETY: the output just listed.
            let Ok(desc) = (unsafe { output.GetDesc() }) else {
                continue;
            };
            // SAFETY: plain data with its size filled in.
            let mut monitor: DISPLAY_DEVICEW = unsafe { zeroed() };
            monitor.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            // SAFETY: the output's NUL-terminated GDI name; `monitor` is ours.
            let found =
                unsafe { EnumDisplayDevicesW(desc.DeviceName.as_ptr(), 0, &mut monitor, 0) };
            if found != 0
                && from_wide(&monitor.DeviceID)
                    .to_ascii_uppercase()
                    .contains(&wanted)
            {
                return true;
            }
        }
        false
    }

    /// Have DXGI list each output under the GPU it's on, whatever GPU the
    /// person chose for this program in Windows' graphics settings. With a
    /// choice, DXGI lists every output under the chosen GPU instead, which
    /// doesn't render the displays there and can't duplicate them. It counts
    /// only before the process first uses DXGI, so a program that draws calls
    /// it as it starts.
    pub fn show_true_outputs() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            // SAFETY: gdi32 is loaded for as long as the process lives; its
            // export, missing before Windows 10 1803 as the choice is, takes
            // one `D3DKMT_HYBRID_LIST`, as d3dkmthk.h declares it.
            let store: StoreChoice = unsafe {
                match GetProcAddress(
                    GetModuleHandleA(s!("gdi32.dll")),
                    s!("D3DKMTCacheHybridQueryValue"),
                ) {
                    Some(store) => {
                        transmute::<unsafe extern "system" fn() -> isize, StoreChoice>(store)
                    }
                    None => return,
                }
            };
            for kind in [USER_PREFERENCE, DIRECTX_DATABASE] {
                let mut choice = HybridList {
                    state: UNSPECIFIED,
                    luid_low: 0,
                    luid_high: 0,
                    user: i32::from(kind == USER_PREFERENCE),
                    kind,
                };
                // SAFETY: `choice` is ours and alive for the call.
                unsafe { store(&mut choice) };
            }
        });
    }

    type StoreChoice = unsafe extern "system" fn(*mut HybridList) -> i32;

    /// `D3DKMT_HYBRID_LIST`: a process's GPU choice, kept for it by the kernel.
    #[repr(C)]
    struct HybridList {
        state: i32,
        luid_low: u32,
        luid_high: i32,
        /// What older Windows reads in place of `kind`.
        user: i32,
        kind: i32,
    }

    /// `D3DKMT_GPU_PREFERENCE_STATE_UNSPECIFIED`.
    const UNSPECIFIED: i32 = 3;
    /// `D3DKMT_GPU_PREFERENCE_TYPE_DX_DATABASE`.
    const DIRECTX_DATABASE: i32 = 1;
    /// `D3DKMT_GPU_PREFERENCE_TYPE_USER_PREFERENCE`.
    const USER_PREFERENCE: i32 = 2;

    #[repr(C)]
    struct OpenAdapterFromLuid {
        luid_low: u32,
        luid_high: i32,
        adapter: u32,
    }

    #[repr(C)]
    struct QueryAdapterInfo {
        adapter: u32,
        kind: i32,
        data: *mut c_void,
        size: u32,
    }

    #[repr(C)]
    struct CloseAdapter {
        adapter: u32,
    }

    #[link(name = "gdi32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn D3DKMTOpenAdapterFromLuid(open: *mut OpenAdapterFromLuid) -> i32;
        fn D3DKMTQueryAdapterInfo(query: *const QueryAdapterInfo) -> i32;
        fn D3DKMTCloseAdapter(close: *const CloseAdapter) -> i32;
    }

    /// `KMTQAITYPE_ADAPTERTYPE`, answered as `D3DKMT_ADAPTERTYPE`'s bits.
    const ADAPTER_TYPE: i32 = 15;
    const RENDER_SUPPORTED: u32 = 0x1;
    const SOFTWARE_DEVICE: u32 = 0x4;
    const INDIRECT_DISPLAY_DEVICE: u32 = 0x40;

    /// The kernel calls the adapter a GPU that renders, not an indirect display
    /// adapter or a software one. Kept when the kernel can't tell.
    fn renders(luid: i64) -> bool {
        kind(luid).is_none_or(|bits| {
            bits & RENDER_SUPPORTED != 0 && bits & (SOFTWARE_DEVICE | INDIRECT_DISPLAY_DEVICE) == 0
        })
    }

    /// Whether an adapter is an indirect display's, whatever connection its
    /// driver reports; none when the kernel can't tell.
    pub fn is_indirect(luid: i64) -> Option<bool> {
        kind(luid).map(|bits| bits & INDIRECT_DISPLAY_DEVICE != 0)
    }

    /// The kernel's bits for an adapter's kind.
    fn kind(luid: i64) -> Option<u32> {
        let mut open = OpenAdapterFromLuid {
            luid_low: luid as u32,
            luid_high: (luid >> 32) as i32,
            adapter: 0,
        };
        // SAFETY: `open` is ours; the call fills in the handle.
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) } != 0 {
            return None;
        }
        let mut bits = 0u32;
        let query = QueryAdapterInfo {
            adapter: open.adapter,
            kind: ADAPTER_TYPE,
            data: (&raw mut bits).cast(),
            size: size_of::<u32>() as u32,
        };
        // SAFETY: the handle opened above; `bits` takes the answer.
        let known = unsafe { D3DKMTQueryAdapterInfo(&query) } == 0;
        // SAFETY: the handle opened above, closed once.
        unsafe {
            D3DKMTCloseAdapter(&CloseAdapter {
                adapter: open.adapter,
            })
        };
        known.then_some(bits)
    }
}

//! What the driver says of the GPU's memory (Phase 47b), beside what the renderer counts: the
//! process's use of the adapter's own (local) memory and of system memory the GPU reaches, and
//! the budget the operating system gives the process.
//!
//! On Windows the figures come from DXGI's `IDXGIAdapter3::QueryVideoMemoryInfo`, for the DXGI
//! adapter with the wgpu adapter's vendor and device ids, whichever API draws (D3D12 and
//! Vulkan both report through the same kernel driver, so the figures are the same). They are
//! the process's, not the renderer's alone: an editor's thumbnails, a second device and the
//! driver's own allocations are in them. Elsewhere there is no query, and the report says so.

/// The driver's figures for this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceMemory {
    /// The adapter's local memory the process may use before the OS starts to demote its
    /// allocations (DXGI's `Budget`).
    pub local_budget: u64,
    /// What the process uses of it now (`CurrentUsage`).
    pub local_usage: u64,
    /// System memory the GPU reaches that the process uses (the non-local segment).
    pub non_local_usage: u64,
    /// Where the figures came from, for the Profiler to say.
    pub source: &'static str,
}

/// The driver's figures for the adapter `info` describes, if this platform can ask.
pub fn query(info: &wgpu::AdapterInfo) -> Option<DeviceMemory> {
    imp::query(info)
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
        DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
    };
    use windows::core::Interface;

    use super::DeviceMemory;

    pub fn query(info: &wgpu::AdapterInfo) -> Option<DeviceMemory> {
        // A software adapter (WARP, llvmpipe) has no video memory of its own to ask about.
        if info.device_type == wgpu::DeviceType::Cpu {
            return None;
        }
        // SAFETY: plain DXGI factory and adapter queries; every out-parameter is a local that
        // outlives the call.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            let mut index = 0;
            while let Ok(adapter) = factory.EnumAdapters1(index) {
                index += 1;
                let Ok(desc) = adapter.GetDesc1() else {
                    continue;
                };
                if desc.VendorId != info.vendor || desc.DeviceId != info.device {
                    continue;
                }
                let adapter: IDXGIAdapter3 = adapter.cast().ok()?;
                let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                adapter
                    .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local)
                    .ok()?;
                let mut non_local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                adapter
                    .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut non_local)
                    .ok()?;
                return Some(DeviceMemory {
                    local_budget: local.Budget,
                    local_usage: local.CurrentUsage,
                    non_local_usage: non_local.CurrentUsage,
                    source: "DXGI QueryVideoMemoryInfo (this process, the adapter's driver)",
                });
            }
            None
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::DeviceMemory;

    pub fn query(_info: &wgpu::AdapterInfo) -> Option<DeviceMemory> {
        None
    }
}

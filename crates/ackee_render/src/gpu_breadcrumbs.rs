//! GPU crash breadcrumbs (Phase 85e, ADR 0106).
//!
//! On D3D12, `r.gpu_breadcrumbs` turns on DRED (Device Removed Extended Data) before a device
//! is made: auto-breadcrumbs (every command list's operations, and how far the GPU got through
//! them), breadcrumb contexts (the markers wgpu writes for debug groups, which are the render
//! graph's passes) and page-fault reports. When the device is lost, [`read`] turns DRED's
//! output into the crash report's [`GpuBreadcrumbs`]. DRED is part of D3D12: nothing is shipped
//! for it.
//!
//! NVIDIA Nsight Aftermath is not used: its library is NVIDIA's, under NVIDIA's licence, and
//! is never in the repository or a package. [`aftermath_status`] only says whether a
//! `GFSDK_Aftermath_Lib.x64.dll` is beside the executable, for the report; enabling its GPU
//! crash dumps waits for the owner's decision on that licence and a pinned SDK version.
//!
//! On Vulkan, OpenGL and other platforms there are no breadcrumbs yet; the report says so.

use ackee_report::GpuBreadcrumbs;

/// The library Aftermath would be loaded from, beside the executable.
pub const AFTERMATH_LIBRARY: &str = "GFSDK_Aftermath_Lib.x64.dll";

/// Operations listed on each side of the last one a command list completed.
const AROUND: u32 = 4;

/// Turns DRED on for D3D12 devices made from now on, when `r.gpu_breadcrumbs` asks for it.
/// Settings are process-wide and must come before the device; calling it again does nothing.
/// Returns whether DRED is on.
pub fn enable_if_asked() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| ackee_core::cvar::flag("r.gpu_breadcrumbs") && enable_dred())
}

static DRED_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns DRED on for D3D12 devices made from now on, whatever the variable says (tests).
pub fn enable_dred() -> bool {
    #[cfg(windows)]
    let on = windows_dred::enable();
    #[cfg(not(windows))]
    let on = false;
    if on {
        DRED_ON.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    on
}

/// Whether DRED has been turned on in this process.
pub fn dred_on() -> bool {
    DRED_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether Aftermath's library is beside the executable, said for a report.
pub fn aftermath_status() -> String {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(AFTERMATH_LIBRARY)));
    match beside {
        Some(path) if path.is_file() => format!(
            "{AFTERMATH_LIBRARY} is beside the executable; not enabled: NVIDIA's licence is \
             the owner's decision (ADR 0106)"
        ),
        _ => format!("{AFTERMATH_LIBRARY} is not beside the executable"),
    }
}

/// What DRED recorded for `device`, or `None` off D3D12 or with DRED off. Call it once the
/// device is lost: before, DRED has nothing to say.
pub fn read(device: &wgpu::Device) -> Option<GpuBreadcrumbs> {
    #[cfg(windows)]
    {
        windows_dred::read(device)
    }
    #[cfg(not(windows))]
    {
        let _ = device;
        None
    }
}

/// What [`DeviceHealth`](crate::device_health) reads breadcrumbs through when its device is
/// lost: the raw D3D12 device, held only while DRED is on.
#[derive(Default)]
pub(crate) struct Reader {
    #[cfg(windows)]
    raw: Option<windows::Win32::Graphics::Direct3D12::ID3D12Device>,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader").finish_non_exhaustive()
    }
}

impl Reader {
    /// A reader for `device` when DRED is on and it is a D3D12 device; an empty one otherwise.
    pub(crate) fn of(device: &wgpu::Device) -> Self {
        #[cfg(windows)]
        {
            Self {
                raw: (enable_if_asked() || dred_on())
                    .then(|| windows_dred::raw(device))
                    .flatten(),
            }
        }
        #[cfg(not(windows))]
        {
            let _ = device;
            Self::default()
        }
    }

    /// The breadcrumbs, where there are any to read.
    pub(crate) fn read(&self) -> Option<GpuBreadcrumbs> {
        #[cfg(windows)]
        {
            self.raw.as_ref().and_then(windows_dred::read_raw)
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

/// Removes the device as a driver reset would (`ID3D12Device5::RemoveDevice`), for tests of
/// what a lost device leaves. Returns whether it could: only on D3D12.
pub fn simulate_device_removed(device: &wgpu::Device) -> bool {
    #[cfg(windows)]
    {
        windows_dred::remove(device)
    }
    #[cfg(not(windows))]
    {
        let _ = device;
        false
    }
}

/// A breadcrumb operation's name, as D3D12 numbers them.
pub fn operation_name(op: i32) -> &'static str {
    const NAMES: [&str; 49] = [
        "SetMarker",
        "BeginEvent",
        "EndEvent",
        "DrawInstanced",
        "DrawIndexedInstanced",
        "ExecuteIndirect",
        "Dispatch",
        "CopyBufferRegion",
        "CopyTextureRegion",
        "CopyResource",
        "CopyTiles",
        "ResolveSubresource",
        "ClearRenderTargetView",
        "ClearUnorderedAccessView",
        "ClearDepthStencilView",
        "ResourceBarrier",
        "ExecuteBundle",
        "Present",
        "ResolveQueryData",
        "BeginSubmission",
        "EndSubmission",
        "DecodeFrame",
        "ProcessFrames",
        "AtomicCopyBufferUint",
        "AtomicCopyBufferUint64",
        "ResolveSubresourceRegion",
        "WriteBufferImmediate",
        "DecodeFrame1",
        "SetProtectedResourceSession",
        "DecodeFrame2",
        "ProcessFrames1",
        "BuildRaytracingAccelerationStructure",
        "EmitRaytracingAccelerationStructurePostbuildInfo",
        "CopyRaytracingAccelerationStructure",
        "DispatchRays",
        "InitializeMetaCommand",
        "ExecuteMetaCommand",
        "EstimateMotion",
        "ResolveMotionVectorHeap",
        "SetPipelineState1",
        "InitializeExtensionCommand",
        "ExecuteExtensionCommand",
        "DispatchMesh",
        "EncodeFrame",
        "ResolveEncoderOutputMetadata",
        "Barrier",
        "BeginCommandList",
        "DispatchGraph",
        "SetProgram",
    ];
    usize::try_from(op)
        .ok()
        .and_then(|i| NAMES.get(i))
        .copied()
        .unwrap_or("unknown")
}

/// The operations around `completed` of `ops`: `  done X` before, `>> X` for the first one not
/// done, and `   X` after.
pub fn around(ops: &[i32], completed: u32) -> Vec<String> {
    let first = completed.saturating_sub(AROUND) as usize;
    let last = (completed + AROUND).min(ops.len() as u32) as usize;
    (first..last)
        .map(|i| {
            let mark = match (i as u32).cmp(&completed) {
                std::cmp::Ordering::Less => "  done",
                std::cmp::Ordering::Equal => ">> next",
                std::cmp::Ordering::Greater => "      ",
            };
            format!("{mark} {i}: {}", operation_name(ops[i]))
        })
        .collect()
}

#[cfg(windows)]
mod windows_dred {
    use ackee_report::{CommandListBreadcrumbs, GpuBreadcrumbs};
    use wgpu::hal::api::Dx12;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_AUTO_BREADCRUMB_NODE1, D3D12_DRED_ALLOCATION_NODE1, D3D12_DRED_ENABLEMENT_FORCED_ON,
        D3D12GetDebugInterface, ID3D12Device5, ID3D12DeviceRemovedExtendedData1,
        ID3D12DeviceRemovedExtendedDataSettings, ID3D12DeviceRemovedExtendedDataSettings1,
    };
    use windows::core::{Interface, PCWSTR};

    /// The most command lists and markers a report lists.
    const MAX_LISTS: usize = 32;
    const MAX_MARKERS: usize = 64;

    pub(super) fn enable() -> bool {
        let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
        // SAFETY: D3D12GetDebugInterface writes an interface pointer or leaves it null.
        if unsafe { D3D12GetDebugInterface(&mut settings) }.is_err() {
            return false;
        }
        let Some(settings) = settings else {
            return false;
        };
        // SAFETY: settings calls on a live interface, before any device is made with them.
        unsafe {
            settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
        }
        if let Ok(settings1) = settings.cast::<ID3D12DeviceRemovedExtendedDataSettings1>() {
            // SAFETY: as above; DRED 1.2's markers.
            unsafe { settings1.SetBreadcrumbContextEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON) };
        }
        tracing::info!("D3D12 DRED breadcrumbs are on for devices made from now on");
        true
    }

    pub(super) fn raw(
        device: &wgpu::Device,
    ) -> Option<windows::Win32::Graphics::Direct3D12::ID3D12Device> {
        // SAFETY: the raw device is cloned (a COM reference) and only used while it lives.
        let hal = unsafe { device.as_hal::<Dx12>() }?;
        Some(hal.raw_device().clone())
    }

    pub(super) fn remove(device: &wgpu::Device) -> bool {
        let Some(device) = raw(device).and_then(|d| d.cast::<ID3D12Device5>().ok()) else {
            return false;
        };
        // SAFETY: RemoveDevice is D3D12's own way to simulate a removal.
        unsafe { device.RemoveDevice() };
        true
    }

    /// A wide or narrow name, whichever D3D12 gave.
    fn name(wide: PCWSTR, narrow: *const u8) -> String {
        if !wide.is_null() {
            // SAFETY: DRED's strings are NUL-terminated and live as long as its output.
            return unsafe { wide.to_string() }.unwrap_or_default();
        }
        if !narrow.is_null() {
            // SAFETY: as above.
            return unsafe { std::ffi::CStr::from_ptr(narrow.cast()) }
                .to_string_lossy()
                .into_owned();
        }
        String::new()
    }

    pub(super) fn read(device: &wgpu::Device) -> Option<GpuBreadcrumbs> {
        read_raw(&raw(device)?)
    }

    pub(super) fn read_raw(
        device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    ) -> Option<GpuBreadcrumbs> {
        let dred = device.cast::<ID3D12DeviceRemovedExtendedData1>().ok()?;
        let mut report = GpuBreadcrumbs {
            source: "D3D12 DRED".to_owned(),
            aftermath: super::aftermath_status(),
            ..Default::default()
        };
        // SAFETY: DRED's output is valid while the device lives; every node is read here.
        match unsafe { dred.GetAutoBreadcrumbsOutput1() } {
            Ok(output) => {
                let mut node: *const D3D12_AUTO_BREADCRUMB_NODE1 = output.pHeadAutoBreadcrumbNode;
                while !node.is_null() && report.command_lists.len() < MAX_LISTS {
                    // SAFETY: a node of DRED's list, as above.
                    let n = unsafe { &*node };
                    report.command_lists.push(list(n));
                    node = n.pNext;
                }
            }
            Err(error) => {
                report.problem = Some(format!("DRED has no breadcrumbs: {error}"));
            }
        }
        // SAFETY: as above.
        if let Ok(fault) = unsafe { dred.GetPageFaultAllocationOutput1() }
            && fault.PageFaultVA != 0
        {
            let mut names = Vec::new();
            let mut node: *const D3D12_DRED_ALLOCATION_NODE1 = fault.pHeadExistingAllocationNode;
            while !node.is_null() && names.len() < 8 {
                // SAFETY: a node of DRED's list.
                let n = unsafe { &*node };
                names.push(name(n.ObjectNameW, n.ObjectNameA));
                node = n.pNext;
            }
            report.page_fault = Some(format!(
                "page fault at {:#x}; allocations there: {}",
                fault.PageFaultVA,
                if names.is_empty() {
                    "none named".to_owned()
                } else {
                    names.join(", ")
                }
            ));
        }
        Some(report)
    }

    fn list(n: &D3D12_AUTO_BREADCRUMB_NODE1) -> CommandListBreadcrumbs {
        let operations = n.BreadcrumbCount;
        let ops: Vec<i32> = if n.pCommandHistory.is_null() {
            Vec::new()
        } else {
            // SAFETY: `BreadcrumbCount` operations at `pCommandHistory`.
            unsafe { std::slice::from_raw_parts(n.pCommandHistory, operations as usize) }
                .iter()
                .map(|op| op.0)
                .collect()
        };
        let completed = if n.pLastBreadcrumbValue.is_null() {
            0
        } else {
            // SAFETY: DRED's counter of completed operations.
            unsafe { *n.pLastBreadcrumbValue }
        };
        let mut markers = Vec::new();
        if !n.pBreadcrumbContexts.is_null() {
            // SAFETY: `BreadcrumbContextsCount` contexts.
            let contexts = unsafe {
                std::slice::from_raw_parts(
                    n.pBreadcrumbContexts,
                    n.BreadcrumbContextsCount as usize,
                )
            };
            for context in contexts.iter().take(MAX_MARKERS) {
                let text = name(context.pContextString, std::ptr::null());
                let state = if context.BreadcrumbIndex < completed {
                    "done"
                } else {
                    "not done"
                };
                markers.push(format!("{} ({state}): {text}", context.BreadcrumbIndex));
            }
        }
        CommandListBreadcrumbs {
            queue: name(n.pCommandQueueDebugNameW, n.pCommandQueueDebugNameA),
            list: name(n.pCommandListDebugNameW, n.pCommandListDebugNameA),
            completed,
            operations,
            around: super::around(&ops, completed),
            markers,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_are_named_and_the_last_completed_is_marked() {
        assert_eq!(operation_name(0), "SetMarker");
        assert_eq!(operation_name(6), "Dispatch");
        assert_eq!(operation_name(48), "SetProgram");
        assert_eq!(operation_name(99), "unknown");
        let ops = [1, 3, 3, 2, 6, 15, 9];
        let lines = around(&ops, 4);
        assert_eq!(
            lines,
            [
                "  done 0: BeginEvent",
                "  done 1: DrawInstanced",
                "  done 2: DrawInstanced",
                "  done 3: EndEvent",
                ">> next 4: Dispatch",
                "       5: ResourceBarrier",
                "       6: CopyResource",
            ]
        );
        assert!(around(&[], 0).is_empty());
    }
}

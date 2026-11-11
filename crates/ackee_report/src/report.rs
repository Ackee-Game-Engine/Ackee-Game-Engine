//! The report a crash leaves: `report.json`, versioned by [`SCHEMA`].

use serde::{Deserialize, Serialize};

use crate::context::GpuInfo;
use crate::system::SystemInfo;

/// The report format's version. A field added keeps it; a field renamed, removed or given a
/// new meaning raises it.
pub const SCHEMA: u32 = 1;

/// The name of the report in its crash's directory.
pub const REPORT_FILE: &str = "report.json";

/// What ended the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    /// A Rust panic nothing caught.
    Panic,
    /// A native fault: an access violation, a stack overflow, an abort (Phase 29b).
    Native,
    /// The GPU device was lost: a driver reset, a removed GPU, out of GPU memory.
    DeviceLost,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameInfo {
    pub name: String,
    pub version: Option<String>,
    /// The build id `ackee package` stamped into the game (Phase 69d); `None` for a loose run.
    /// A field added: the schema stays 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub version: String,
    pub commit: String,
    /// The scripting ABI's minor version.
    pub abi_minor: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunInfo {
    pub uptime_secs: f64,
    pub frame: u64,
    pub scene: Option<String>,
    pub modules: Vec<String>,
    /// Panics raised and caught earlier in the run: in modules, at the ABI boundary.
    pub caught_panics: u64,
    /// The last few of those, newest last.
    pub recent_panics: Vec<String>,
}

/// The panic that ended the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanicInfo {
    pub message: String,
    /// `file:line:column`, where known.
    pub location: Option<String>,
    pub thread: String,
    pub backtrace: String,
}

/// What the GPU was doing when the device was lost (Phase 85e): D3D12's DRED where the renderer
/// turned it on (`r.gpu_breadcrumbs`). A field added: the schema stays 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuBreadcrumbs {
    /// Where they came from: `D3D12 DRED`.
    pub source: String,
    /// The command lists the GPU had not finished, oldest first.
    pub command_lists: Vec<CommandListBreadcrumbs>,
    /// The allocation a page fault hit, and the address, where there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_fault: Option<String>,
    /// Whether NVIDIA Nsight Aftermath's library was beside the executable. The engine does not
    /// ship it or enable it yet (its licence is the owner's decision, ADR 0106).
    pub aftermath: String,
    /// What could not be read, where something could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// One command list's breadcrumbs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandListBreadcrumbs {
    pub queue: String,
    pub list: String,
    /// Operations the GPU completed, of `operations`.
    pub completed: u32,
    pub operations: u32,
    /// The operations around the last one completed: `done`, then `>>` for the first one not.
    pub around: Vec<String>,
    /// The markers (wgpu's debug groups: the render graph's passes) recorded in the list, with
    /// the operation each stands before.
    pub markers: Vec<String>,
}

/// Everything a crash leaves behind, apart from a minidump.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub schema: u32,
    pub kind: ReportKind,
    /// When it happened, in UTC (RFC 3339).
    pub time: String,
    pub game: GameInfo,
    pub engine: EngineInfo,
    pub run: RunInfo,
    pub system: SystemInfo,
    pub gpu: Option<GpuInfo>,
    pub panic: Option<PanicInfo>,
    /// What else is known: a lost device's reason, a native fault's code.
    pub detail: Option<String>,
    /// The log's last lines, oldest first.
    pub log_tail: Vec<String>,
    /// The GPU's breadcrumbs, for a lost device where they were recorded (Phase 85e).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_breadcrumbs: Option<GpuBreadcrumbs>,
}

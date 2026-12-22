//! GPU paths for the tools (Phase 57): one framework every heavy tool task's GPU path goes
//! through, under Phase 34's rule.
//!
//! - **The CPU is the reference.** It stays the default wherever its output is committed,
//!   hashed or compared between languages.
//! - **A GPU path is held to it:** byte-identical where the algorithm is integer, within a
//!   stated tolerance where it is floating-point ([`Equivalence`]).
//! - **Nothing a game does at run time depends on which one ran.**
//!
//! [`GpuJobs`] is a headless device of the Full tier (grown from `ackee_bake`'s), shared by the
//! cook, the editor and the CLI. [`GpuJobs::run_kernel`] runs a one-dimensional compute kernel
//! over `count` items in dispatches small enough never to come near a driver's timeout, and the
//! same bytes come out however the work is split. [`run`] picks the device a task runs on
//! ([`ToolDevice`]), falls back to the CPU with the reason logged when the GPU can't (no device,
//! a device lost mid-job, a shader that won't build), and with `verify` runs both and holds the
//! GPU's result to the CPU's.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use wgpu::util::DeviceExt;

/// Where a tool task runs: `[tools] device` in `ackee.toml`, `--gpu`/`--cpu` on a command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToolDevice {
    /// The GPU where the machine has one and the task's GPU path gives the CPU's bytes
    /// ([`Equivalence::Identical`]); the CPU otherwise, so a default cook's hashes never
    /// depend on the machine.
    #[default]
    Auto,
    Gpu,
    Cpu,
}

impl ToolDevice {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "auto" => Ok(Self::Auto),
            "gpu" => Ok(Self::Gpu),
            "cpu" => Ok(Self::Cpu),
            other => Err(format!(
                "a tool device is `auto`, `gpu` or `cpu`, not `{other}`"
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gpu => "gpu",
            Self::Cpu => "cpu",
        }
    }
}

/// What a task's GPU path promises against its CPU one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Equivalence {
    /// The same bytes: the algorithm is integer.
    Identical,
    /// Within this much, in the task's own measure (a value's absolute difference, a PSNR).
    Within(f64),
    /// Not yet held to the CPU: `auto` keeps such a task on the CPU.
    Unverified,
}

/// Where a task ran, and why not on the GPU when it didn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    Gpu,
    Cpu { reason: Option<String> },
}

impl Ran {
    pub fn on_gpu(&self) -> bool {
        matches!(self, Self::Gpu)
    }
}

/// How long one dispatch should take: Windows resets a driver that has been busy with one
/// packet of work for two seconds (TDR), and a tenth of a second leaves room for a GPU many
/// times slower than the one a dispatch was sized on. [`GpuJobs::run_kernel`] times every
/// dispatch and sizes the next one of the same kernel to take about this long.
pub const TARGET_DISPATCH_MS: f32 = 100.0;

/// A dispatch that took longer than this is logged: it came within reach of a driver reset.
pub const SLOW_DISPATCH_MS: f32 = 1000.0;

/// The workgroup every kernel is written for.
pub const WORKGROUP: u32 = 64;

/// The most invocations one dispatch is given, however fast the GPU: the most workgroups one
/// dimension of a dispatch may have (65,535 on every device) times the workgroup.
pub const MAX_DISPATCH_ITEMS: u32 = 65_535 * WORKGROUP;

/// The items the first dispatch of a kernel this device has not timed yet is given: a few
/// milliseconds of a light kernel on a slow GPU, and far inside the limit for a heavy one.
pub const FIRST_DISPATCH_ITEMS: u32 = 1 << 14;

/// How many times larger than the last one a dispatch of a kernel may be, however fast the
/// last one ran: a measurement taken on a dispatch too small to time well cannot send the
/// next one past the target by more than this.
pub const DISPATCH_GROWTH: f64 = 8.0;

/// The largest buffer asked for, whatever the adapter allows.
const LARGEST_BUFFER: u64 = 1 << 30;

/// The uniform every kernel reads: which items this dispatch covers. The kernel's item is
/// `offset + global_invocation_id.x`, and it does nothing past `count`.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Slice {
    offset: u32,
    count: u32,
    _pad: [u32; 2],
}

/// Exact IEEE-754 single-precision arithmetic in WGSL's integer operations: `sf_add`, `sf_mul`,
/// `sf_div`, `sf_floor`, the comparisons, the conversions and three-component `sv_*` helpers
/// in glam's order, over floats carried as their bits in `u32`s. A kernel whose result must be
/// the CPU's to the byte (a heightfield's spans, a map quantized to bytes) includes it and
/// does its arithmetic with it, since a GPU's own floats are not the CPU's: drivers fuse
/// multiplies and adds, WGSL's division is allowed 2.5 ulp of error, and subnormals may be
/// flushed. `tests/soft_f32.rs` holds every operation to the CPU's bits.
pub const SOFT_F32: &str = include_str!("soft_f32.wgsl");

/// The declarations every kernel's source starts with: the slice it covers. A kernel's source
/// is this followed by its own bindings (from `@binding(1)`) and an entry point
/// `@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>)` that
/// computes item `slice.offset + id.x` when it is below `slice.count`.
pub const KERNEL_PRELUDE: &str = "struct Slice { offset: u32, count: u32, pad0: u32, pad1: u32 }\n\
@group(0) @binding(0) var<uniform> slice: Slice;\n";

/// A buffer a kernel reads or writes.
#[derive(Debug, Clone, Copy)]
pub enum Binding<'a> {
    /// Read-only storage, uploaded from these bytes.
    Read(&'a [u8]),
    /// A small read-only uniform (the kernel's own parameters).
    Uniform(&'a [u8]),
    /// Read-write storage of this many bytes, zeroed, read back after the job: the output.
    Output(u64),
    /// Read-only storage already on the device ([`GpuJobs::upload`]): an input several jobs
    /// read, uploaded once.
    Resident(&'a wgpu::Buffer),
}

/// What the last job of [`GpuJobs::run_kernel`] did: how it was split and how long it took.
#[derive(Debug, Clone, PartialEq)]
pub struct JobStats {
    pub label: String,
    pub items: u32,
    pub dispatches: u32,
    /// The longest one dispatch took, submission to completion, in milliseconds.
    pub longest_dispatch_ms: f32,
    /// Each dispatch's items, in order.
    pub dispatch_items: Vec<u32>,
    /// Each dispatch's time, submission to completion, in milliseconds.
    pub dispatch_ms: Vec<f32>,
    /// The whole job, from the first upload to the last read back, in milliseconds.
    pub total_ms: f32,
}

/// A headless GPU device for tool jobs.
pub struct GpuJobs {
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    lost: Arc<AtomicBool>,
    /// The most items one dispatch covers.
    items_per_dispatch: u32,
    /// How long a dispatch should take ([`TARGET_DISPATCH_MS`], or the tests' own).
    dispatch_target_ms: f32,
    /// Items a millisecond each kernel ran at, by label, the last time it was timed, and how
    /// many items that dispatch had.
    rates: std::collections::HashMap<String, (f64, u32)>,
    /// What the last kernel job did.
    last_job: Option<JobStats>,
    /// Submissions made so far, for [`Self::lose_device_mid_job_for_test`].
    submissions: u64,
    /// For the tests: destroy the device after this submission, as a driver reset mid-job does.
    lose_after: Option<u64>,
    /// Direct3D 12 with its default shader compiler, FXC, rather than DXC.
    fxc: bool,
    /// What tasks keep with the device between jobs (compiled pipelines), by type.
    kept: std::collections::HashMap<std::any::TypeId, Box<Kept>>,
    /// Compute pipelines built, by a hash of their source (and the source, to be sure).
    pipelines: std::collections::HashMap<u64, (String, wgpu::ComputePipeline)>,
}

/// `Send` on native targets, where the shared device sits behind a `Mutex` in a static, and
/// nothing on wasm32, where wgpu's objects are not `Send` (as `ackee_render`'s `MaybeSend`).
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSend: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + ?Sized> MaybeSend for T {}
/// `Send` on native targets and nothing on wasm32 (see the native definition).
#[cfg(target_arch = "wasm32")]
pub trait MaybeSend {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSend for T {}

#[cfg(not(target_arch = "wasm32"))]
type Kept = dyn std::any::Any + Send;
#[cfg(target_arch = "wasm32")]
type Kept = dyn std::any::Any;

impl std::fmt::Debug for GpuJobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuJobs")
            .field("adapter", &self.adapter_name())
            .finish_non_exhaustive()
    }
}

/// Whether software adapters (llvmpipe, WARP) may run tool jobs: `ACKEE_GPU_SOFTWARE=1` (or the
/// baker's `ACKEE_BAKE_SOFTWARE=1`), for machines and CI containers with no GPU, where it is
/// slow but checks the shaders.
fn software_allowed() -> bool {
    // `tools.gpu_software`, whose old names these are (Phase 85b).
    ackee_core::cvar::flag("tools.gpu_software")
}

/// Whether Windows would find a DLL by its name where `LoadLibrary` looks: beside the
/// executable, in the system folders, the current folder and on `PATH`.
fn dll_found(name: &str) -> bool {
    let mut folders: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Into::into))
    {
        folders.push(dir);
    }
    if let Some(windows) = std::env::var_os("SystemRoot") {
        let windows = std::path::PathBuf::from(windows);
        folders.push(windows.join("System32"));
        folders.push(windows.join("System"));
        folders.push(windows);
    }
    if let Ok(dir) = std::env::current_dir() {
        folders.push(dir);
    }
    if let Some(path) = std::env::var_os("PATH") {
        folders.extend(std::env::split_paths(&path));
    }
    folders.iter().any(|dir| dir.join(name).is_file())
}

fn full_tier(adapter: &wgpu::Adapter, software: bool) -> bool {
    let info = adapter.get_info();
    let limits = adapter.limits();
    (info.device_type != wgpu::DeviceType::Cpu || software)
        && info.backend != wgpu::Backend::Gl
        && adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
        && limits.max_storage_buffers_per_shader_stage >= 8
        && limits.max_compute_workgroup_size_x >= WORKGROUP
}

fn describe(info: &wgpu::AdapterInfo) -> String {
    let backend = match info.backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Dx12 => "Direct3D 12",
        wgpu::Backend::Metal => "Metal",
        _ => "another backend",
    };
    format!("{} ({backend})", info.name)
}

impl GpuJobs {
    /// A headless device on the best GPU of the Full tier: the first of Vulkan, Direct3D 12 and
    /// Metal that has one, a discrete GPU before an integrated one. `WGPU_BACKEND` narrows the
    /// backends tried.
    pub fn new() -> Result<Self, String> {
        pollster::block_on(Self::create(software_allowed()))
    }

    /// The same, letting a software adapter run the jobs: for tests and containers with no
    /// GPU, where it is slow but checks the shaders.
    pub fn new_allowing_software() -> Result<Self, String> {
        pollster::block_on(Self::create(true))
    }

    async fn create(software: bool) -> Result<Self, String> {
        let allowed = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        let mut chosen = None;
        for backend in [
            wgpu::Backends::VULKAN,
            wgpu::Backends::DX12,
            wgpu::Backends::METAL,
        ] {
            if !allowed.contains(backend) {
                continue;
            }
            let descriptor = wgpu::InstanceDescriptor {
                backends: backend,
                ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
            };
            let fxc = backend == wgpu::Backends::DX12
                && match descriptor.backend_options.dx12.shader_compiler {
                    wgpu::Dx12Compiler::Fxc => true,
                    // wgpu's default: DXC where `dxcompiler.dll` loads, FXC where it does not.
                    wgpu::Dx12Compiler::Auto => !dll_found("dxcompiler.dll"),
                    _ => false,
                };
            let instance = wgpu::Instance::new(descriptor);
            let mut adapters: Vec<wgpu::Adapter> = instance
                .enumerate_adapters(backend)
                .await
                .into_iter()
                .filter(|adapter| full_tier(adapter, software))
                .collect();
            adapters.sort_by_key(|adapter| match adapter.get_info().device_type {
                wgpu::DeviceType::DiscreteGpu => 0,
                wgpu::DeviceType::IntegratedGpu => 1,
                wgpu::DeviceType::VirtualGpu => 2,
                _ => 3,
            });
            if let Some(adapter) = adapters.into_iter().next() {
                chosen = Some((adapter, fxc));
                break;
            }
        }
        let Some((adapter, fxc)) = chosen else {
            return Err(
                "no GPU of the Full tier (Vulkan, Direct3D 12 or Metal with compute \
                        shaders)"
                    .to_owned(),
            );
        };
        let info = adapter.get_info();
        let adapter_limits = adapter.limits();
        let mut limits = wgpu::Limits::default();
        limits.max_storage_buffer_binding_size = limits.max_storage_buffer_binding_size.max(
            adapter_limits
                .max_storage_buffer_binding_size
                .min(LARGEST_BUFFER),
        );
        limits.max_buffer_size = limits
            .max_buffer_size
            .max(adapter_limits.max_buffer_size.min(LARGEST_BUFFER));
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("ackee gpu jobs"),
                required_features: wgpu::Features::empty(),
                required_limits: limits,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("cannot open {} for tool jobs: {e}", describe(&info)))?;
        let lost = Arc::new(AtomicBool::new(false));
        {
            let lost = Arc::clone(&lost);
            device.set_device_lost_callback(move |_, _| lost.store(true, Ordering::SeqCst));
        }
        Ok(Self {
            device,
            queue,
            info,
            lost,
            items_per_dispatch: MAX_DISPATCH_ITEMS,
            dispatch_target_ms: TARGET_DISPATCH_MS,
            rates: Default::default(),
            last_job: None,
            submissions: 0,
            lose_after: None,
            fxc,
            kept: Default::default(),
            pipelines: Default::default(),
        })
    }

    /// The tests' device: a GPU, or a software adapter where there is none. Where there is no
    /// device at all the test is skipped with a message, unless `ACKEE_REQUIRE_GPU=1` (as in
    /// CI), which makes that a failure, as every GPU test in the engine does.
    #[doc(hidden)]
    pub fn for_tests() -> Option<GpuJobs> {
        match GpuJobs::new_allowing_software() {
            Ok(jobs) => {
                eprintln!("GPU jobs on {}", jobs.adapter_name());
                Some(jobs)
            }
            Err(reason) if std::env::var_os("ACKEE_REQUIRE_GPU").is_some_and(|v| v == "1") => {
                panic!("ACKEE_REQUIRE_GPU=1, but there is no GPU for the tool jobs: {reason}")
            }
            Err(reason) => {
                eprintln!("skipped: no GPU for the tool jobs ({reason})");
                None
            }
        }
    }

    /// The device every tool shares, made the first time it is asked for. The error is kept:
    /// a machine without a GPU is asked once. On the web, where wgpu's device cannot be held in
    /// a static (it is not `Send`) and a job cannot block on the GPU, there is none.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn shared() -> Result<Arc<Mutex<GpuJobs>>, String> {
        static SHARED: std::sync::OnceLock<Result<Arc<Mutex<GpuJobs>>, String>> =
            std::sync::OnceLock::new();
        SHARED
            .get_or_init(|| GpuJobs::new().map(|jobs| Arc::new(Mutex::new(jobs))))
            .clone()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn shared() -> Result<Arc<Mutex<GpuJobs>>, String> {
        Err("the GPU tool jobs do not run on the web".to_string())
    }

    /// The GPU and backend, for messages: "NVIDIA GeForce RTX 4070 (Vulkan)".
    pub fn adapter_name(&self) -> String {
        describe(&self.info)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Whether this is Direct3D 12 compiling with FXC, its default, rather than DXC
    /// (`WGPU_DX12_COMPILER=dxc` with `dxcompiler.dll` and `dxil.dll` where they load from).
    /// FXC takes minutes over a large compute shader, and rejects some (`block_compression`'s
    /// BC6H encoder), so a task with such a shader falls back to the CPU here at once.
    pub fn compiles_with_fxc(&self) -> bool {
        self.fxc
    }

    /// An error for a task whose kernel is too large for FXC to build in reasonable time (one
    /// with [`SOFT_F32`] in it, or a block encoder): such a task falls back to the CPU at once on
    /// Direct3D 12 without DXC, rather than waiting minutes for the compiler.
    pub fn require_dxc(&self, what: &str) -> Result<(), String> {
        match self.fxc {
            true => Err(format!(
                "{what} needs DXC on {}: FXC takes minutes over its kernel (WGPU_DX12_COMPILER=dxc, with dxcompiler.dll and dxil.dll where they load)",
                self.adapter_name()
            )),
            false => Ok(()),
        }
    }

    /// Whether the device was lost (a driver reset, a GPU removed): its jobs go to the CPU.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Splits every job into dispatches of at most `items`, however fast the GPU. For the
    /// tests: the results are the same bytes however a job is split.
    #[doc(hidden)]
    pub fn split_finely(&mut self, items: u32) {
        self.items_per_dispatch = items.clamp(1, MAX_DISPATCH_ITEMS);
    }

    /// How long each dispatch should take, in milliseconds, instead of
    /// [`TARGET_DISPATCH_MS`]. For the tests, which show that a slow kernel is split by time.
    #[doc(hidden)]
    pub fn set_dispatch_target_ms(&mut self, ms: f32) {
        self.dispatch_target_ms = ms.max(0.01);
        self.rates.clear();
    }

    /// For the tests: destroys the device right after the `submissions`th submission from
    /// now (counting from one), while that work is in flight and before its result is read
    /// back, as a driver reset mid-job does.
    #[doc(hidden)]
    pub fn lose_device_mid_job_for_test(&mut self, submissions: u64) {
        self.lose_after = Some(self.submissions + submissions.max(1));
    }

    /// How the last [`Self::run_kernel`] job was split and how long it took.
    pub fn last_job(&self) -> Option<&JobStats> {
        self.last_job.as_ref()
    }

    /// The largest storage buffer a job may bind on this device: what a task that streams its
    /// input cuts it to.
    pub fn largest_storage_buffer(&self) -> u64 {
        let limits = self.device.limits();
        limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
    }

    /// An error, before anything is made, for a buffer this device cannot hold: the GPU path
    /// then falls back to the CPU with this reason, rather than failing validation (which
    /// panics) or running out of memory.
    pub fn check_buffer(&self, what: &str, bytes: u64, storage: bool) -> Result<(), String> {
        let limits = self.device.limits();
        let largest = match storage {
            true => self.largest_storage_buffer(),
            false => limits.max_buffer_size,
        };
        if bytes > largest {
            return Err(format!(
                "{what} needs a buffer of {bytes} bytes, and the largest {} has is {largest}",
                self.adapter_name()
            ));
        }
        Ok(())
    }

    /// Uploads read-only storage for jobs to bind as [`Binding::Resident`]: checked against
    /// the device's limits and made under error scopes, so a buffer the device cannot hold is
    /// an error rather than a panic.
    pub fn upload(&self, label: &str, bytes: &[u8]) -> Result<wgpu::Buffer, String> {
        self.check_buffer(label, padded_len(bytes.len(), 4), true)?;
        self.scoped(&format!("cannot hold {label}"), |device| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: &padded(bytes),
                usage: wgpu::BufferUsages::STORAGE,
            })
        })
    }

    /// Submits work, counting it (so the tests can lose the device while it is in flight).
    pub fn submit(
        &mut self,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
    ) -> wgpu::SubmissionIndex {
        let index = self.queue.submit(commands);
        self.submissions += 1;
        if self.lose_after == Some(self.submissions) {
            self.lose_after = None;
            self.device.destroy();
        }
        index
    }

    /// Runs `make` with validation, internal and out-of-memory errors caught: a buffer the
    /// driver cannot give, or a shader that won't build, is an error rather than a panic.
    pub fn scoped<R>(
        &self,
        what: &str,
        make: impl FnOnce(&wgpu::Device) -> R,
    ) -> Result<R, String> {
        scoped_on(&self.device, what, make)
    }

    /// The compute pipeline for a kernel's source, built the first time it is asked for and
    /// kept with the device: a large kernel (one with `SOFT_F32` in it) takes the driver
    /// hundreds of milliseconds to build, which a task that runs it per tile must not pay
    /// each time.
    fn pipeline(&mut self, label: &str, source: &str) -> Result<wgpu::ComputePipeline, String> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut hasher);
        let key = hasher.finish();
        if let Some((kept_source, pipeline)) = self.pipelines.get(&key)
            && kept_source == source
        {
            return Ok(pipeline.clone());
        }
        let pipeline = self.scoped(&format!("`{label}` does not build"), |device| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        })?;
        self.pipelines
            .insert(key, (source.to_owned(), pipeline.clone()));
        Ok(pipeline)
    }

    /// The items the next dispatch of `label` covers: what takes about the target time at the
    /// rate it last ran (but never more than [`DISPATCH_GROWTH`] times that dispatch, so one
    /// quick measurement cannot make a dispatch run long), a small first guess before it has
    /// been timed, and never more than the device (or the tests) allow.
    fn next_dispatch_items(&self, label: &str) -> u32 {
        let guess = match self.rates.get(label) {
            Some(&(rate, items)) => (rate * f64::from(self.dispatch_target_ms))
                .clamp(1.0, f64::from(items) * DISPATCH_GROWTH)
                as u32,
            None => FIRST_DISPATCH_ITEMS,
        };
        guess.clamp(
            WORKGROUP.min(self.items_per_dispatch),
            self.items_per_dispatch,
        )
    }

    /// Runs `source` (which starts with [`KERNEL_PRELUDE`]) over `count` items with these
    /// bindings (from `@binding(1)` on, in order), and returns each output buffer's bytes.
    ///
    /// Every buffer is checked against the device's limits before it is made, so a job too
    /// large for the device is an error (and its task falls back to the CPU) rather than a
    /// panic. The items go in dispatches each sized to take about [`TARGET_DISPATCH_MS`] at
    /// the rate the kernel last ran on this device, each submitted alone and waited for.
    pub fn run_kernel(
        &mut self,
        label: &str,
        source: &str,
        count: u32,
        bindings: &[Binding<'_>],
    ) -> Result<Vec<Vec<u8>>, String> {
        ackee_core::profile_scope!(format!("gpu_jobs::{label}"));
        let started = std::time::Instant::now();
        self.begin()?;
        for (i, binding) in bindings.iter().enumerate() {
            let what = format!("`{label}`'s binding {}", i + 1);
            match binding {
                Binding::Read(bytes) => {
                    self.check_buffer(&what, padded_len(bytes.len(), 4), true)?
                }
                Binding::Uniform(bytes) => {
                    self.check_buffer(&what, padded_len(bytes.len(), 16), false)?
                }
                Binding::Output(size) => {
                    self.check_buffer(&what, (*size).max(4).next_multiple_of(4), true)?
                }
                Binding::Resident(_) => {}
            }
        }
        let pipeline = self.pipeline(label, source)?;
        let (slice_buffer, buffers, outputs) =
            self.scoped(&format!("cannot hold `{label}`'s buffers"), |device| {
                let slice_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("slice"),
                    size: std::mem::size_of::<Slice>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let mut buffers = Vec::new();
                let mut outputs = Vec::new();
                for (i, binding) in bindings.iter().enumerate() {
                    let buffer = match binding {
                        Binding::Read(bytes) => {
                            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("input"),
                                contents: &padded(bytes),
                                usage: wgpu::BufferUsages::STORAGE,
                            })
                        }
                        Binding::Resident(buffer) => (*buffer).clone(),
                        Binding::Uniform(bytes) => {
                            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("parameters"),
                                contents: padded_to(bytes, 16).as_slice(),
                                usage: wgpu::BufferUsages::UNIFORM,
                            })
                        }
                        Binding::Output(size) => {
                            outputs.push((i, *size));
                            device.create_buffer(&wgpu::BufferDescriptor {
                                label: Some("output"),
                                size: size.max(&4).next_multiple_of(4),
                                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                                mapped_at_creation: false,
                            })
                        }
                    };
                    buffers.push(buffer);
                }
                (slice_buffer, buffers, outputs)
            })?;
        let layout = pipeline.get_bind_group_layout(0);
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: slice_buffer.as_entire_binding(),
        }];
        for (i, buffer) in buffers.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: i as u32 + 1,
                resource: buffer.as_entire_binding(),
            });
        }
        let bind_group = self.scoped(&format!("`{label}`'s bindings don't match"), |device| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &layout,
                entries: &entries,
            })
        })?;
        // One submission a dispatch, each waited for and timed, so no one packet of work runs
        // long and the slice uniform each reads is the one written for it.
        let mut stats = JobStats {
            label: label.to_owned(),
            items: count,
            dispatches: 0,
            longest_dispatch_ms: 0.0,
            dispatch_items: Vec::new(),
            dispatch_ms: Vec::new(),
            total_ms: 0.0,
        };
        let mut offset = 0u32;
        while offset < count {
            let items = (count - offset).min(self.next_dispatch_items(label));
            self.queue.write_buffer(
                &slice_buffer,
                0,
                bytemuck::bytes_of(&Slice {
                    offset,
                    count,
                    _pad: [0; 2],
                }),
            );
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some(label),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(items.div_ceil(WORKGROUP), 1, 1);
            }
            let dispatched = std::time::Instant::now();
            self.submit([encoder.finish()]);
            self.wait()?;
            let ms = dispatched.elapsed().as_secs_f32() * 1000.0;
            if ms > SLOW_DISPATCH_MS {
                ackee_core::log::warn!(
                    job = label,
                    items,
                    ms,
                    "a dispatch came within reach of a driver reset"
                );
            }
            // The next dispatch of this kernel takes about the target time at this rate.
            self.rates.insert(
                label.to_owned(),
                (f64::from(items) / f64::from(ms.max(0.001)), items),
            );
            stats.dispatches += 1;
            stats.dispatch_items.push(items);
            stats.dispatch_ms.push(ms);
            stats.longest_dispatch_ms = stats.longest_dispatch_ms.max(ms);
            offset += items;
        }
        let read = outputs
            .into_iter()
            .map(|(i, size)| self.read(&buffers[i], size))
            .collect::<Result<Vec<_>, _>>()?;
        stats.total_ms = started.elapsed().as_secs_f32() * 1000.0;
        self.last_job = Some(stats);
        Ok(read)
    }

    /// Starts a job written against the device directly (not through [`Self::run_kernel`]):
    /// an error if the device is gone.
    pub fn begin(&mut self) -> Result<(), String> {
        if self.is_lost() {
            return Err(format!("{} was lost", self.adapter_name()));
        }
        Ok(())
    }

    /// Waits for what has been submitted: an error if the device was lost meanwhile.
    pub fn wait(&self) -> Result<(), String> {
        let polled = self.device.poll(wgpu::PollType::wait_indefinitely());
        if self.is_lost() {
            return Err(format!("{} was lost mid-job", self.adapter_name()));
        }
        polled.map_err(|e| format!("{} stopped: {e}", self.adapter_name()))?;
        Ok(())
    }

    /// What a task keeps with this device between jobs, made the first time it is asked for.
    pub fn kept<T: std::any::Any + MaybeSend>(
        &mut self,
        make: impl FnOnce(&wgpu::Device, &wgpu::Queue) -> T,
    ) -> &mut T {
        let (device, queue) = (&self.device, &self.queue);
        self.kept
            .entry(std::any::TypeId::of::<T>())
            .or_insert_with(|| Box::new(make(device, queue)))
            .downcast_mut()
            .expect("kept by its own type")
    }

    /// The first `size` bytes of a buffer that can be copied from.
    pub fn read_buffer(&self, buffer: &wgpu::Buffer, size: u64) -> Result<Vec<u8>, String> {
        let mut bytes = self.read(buffer, size)?;
        bytes.truncate(size as usize);
        Ok(bytes)
    }

    /// Copies `size` bytes of `buffer` back, to be waited for later without the device.
    pub fn read_later(&mut self, buffer: &wgpu::Buffer, size: u64) -> Result<Pending, String> {
        self.begin()?;
        let padded = size.max(4).next_multiple_of(4);
        self.check_buffer("reading a result back", padded, false)?;
        let staging = self.scoped("cannot read the result back", |device| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("read back"),
                size: padded,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, padded);
        let submission = self.submit([encoder.finish()]);
        Ok(Pending {
            device: self.device.clone(),
            lost: Arc::clone(&self.lost),
            adapter: self.adapter_name(),
            staging,
            submission,
            size: size as usize,
        })
    }

    fn read(&self, buffer: &wgpu::Buffer, size: u64) -> Result<Vec<u8>, String> {
        if self.is_lost() {
            return Err(format!("{} was lost mid-job", self.adapter_name()));
        }
        let size = size.max(4).next_multiple_of(4);
        self.check_buffer("reading a result back", size, false)?;
        let staging = self.scoped("cannot read the result back", |device| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("read back"),
                size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })?;
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, size);
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.wait()?;
        let mapped = receiver.recv().map_err(|e| e.to_string())?;
        if self.is_lost() {
            return Err(format!("{} was lost mid-job", self.adapter_name()));
        }
        mapped.map_err(|e| format!("cannot read the result back: {e}"))?;
        let bytes = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|e| format!("cannot read the result back: {e}"))?
            .to_vec();
        staging.unmap();
        Ok(bytes)
    }
}

/// A result on its way back from the GPU ([`GpuJobs::read_later`]): everything it needs to be
/// waited for without holding the device, so another worker's job is on the GPU meanwhile.
#[derive(Debug)]
pub struct Pending {
    device: wgpu::Device,
    lost: Arc<AtomicBool>,
    adapter: String,
    staging: wgpu::Buffer,
    submission: wgpu::SubmissionIndex,
    size: usize,
}

impl Pending {
    /// Waits for the job and gives its bytes.
    pub fn wait(self) -> Result<Vec<u8>, String> {
        let (sender, receiver) = std::sync::mpsc::channel();
        self.staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        let polled = self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(self.submission),
            timeout: None,
        });
        if self.lost.load(Ordering::SeqCst) {
            return Err(format!("{} was lost mid-job", self.adapter));
        }
        polled.map_err(|e| format!("{} stopped: {e}", self.adapter))?;
        // Another worker's wait may be the one that calls back, a moment after ours returns.
        let mapped = receiver.recv().map_err(|e| e.to_string())?;
        if self.lost.load(Ordering::SeqCst) {
            return Err(format!("{} was lost mid-job", self.adapter));
        }
        mapped.map_err(|e| format!("cannot read the result back: {e}"))?;
        let mut bytes = self
            .staging
            .slice(..)
            .get_mapped_range()
            .map_err(|e| format!("cannot read the result back: {e}"))?
            .to_vec();
        self.staging.unmap();
        bytes.truncate(self.size);
        Ok(bytes)
    }
}

/// How many jobs [`run_in_halves`] has on the GPU or on their way back at once: enough that it
/// always has the next one, few enough that their buffers stay a few hundred megabytes.
const JOBS_IN_FLIGHT: usize = 4;

/// One of [`JOBS_IN_FLIGHT`]'s places, given back when dropped.
struct Place;

static PLACES: (Mutex<usize>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());

impl Place {
    fn take() -> Self {
        let mut taken = PLACES.0.lock().unwrap_or_else(|e| e.into_inner());
        while *taken >= JOBS_IN_FLIGHT {
            taken = PLACES.1.wait(taken).unwrap_or_else(|e| e.into_inner());
        }
        *taken += 1;
        Self
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        *PLACES.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        PLACES.1.notify_one();
    }
}

/// The length [`padded_to`] gives.
fn padded_len(len: usize, multiple: usize) -> u64 {
    len.max(multiple).next_multiple_of(multiple) as u64
}

/// [`GpuJobs::scoped`] on any device: `make` with validation, internal (a shader the
/// backend's compiler rejects) and out-of-memory errors caught and returned, rather than
/// reaching wgpu's handler for uncaught errors, which panics.
pub fn scoped_on<R>(
    device: &wgpu::Device,
    what: &str,
    make: impl FnOnce(&wgpu::Device) -> R,
) -> Result<R, String> {
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let made = make(device);
    let invalid = pollster::block_on(validation.pop());
    let failed = pollster::block_on(internal.pop());
    let out_of_memory = pollster::block_on(memory.pop());
    match invalid.or(failed).or(out_of_memory) {
        Some(error) => Err(format!("{what}: {error}")),
        None => Ok(made),
    }
}

/// Bytes padded to a multiple of four (storage buffers are read as words), never empty:
/// borrowed where they already are.
fn padded(bytes: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    match !bytes.is_empty() && bytes.len().is_multiple_of(4) {
        true => std::borrow::Cow::Borrowed(bytes),
        false => std::borrow::Cow::Owned(padded_to(bytes, 4)),
    }
}

fn padded_to(bytes: &[u8], multiple: usize) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let size = out.len().max(multiple).next_multiple_of(multiple);
    out.resize(size, 0);
    out
}

/// A task with a CPU path and a GPU path, run on the device asked for.
pub struct Task<'a, T> {
    /// What it is, for messages: "mips", "SH projection".
    pub name: &'a str,
    pub equivalence: Equivalence,
    /// Compares the GPU's result with the CPU's against [`Task::equivalence`]; an error says
    /// how far apart they are.
    pub compare: &'a dyn Fn(&T, &T) -> Result<(), String>,
}

impl<T> std::fmt::Debug for Task<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Task")
            .field("name", &self.name)
            .field("equivalence", &self.equivalence)
            .finish_non_exhaustive()
    }
}

/// Runs `cpu` or `gpu` as `device` says: `Auto` takes the GPU only when the task's path is
/// [`Equivalence::Identical`] and a device is there; `Gpu` takes it for any path. A GPU that
/// can't (no device, lost, a job too large for it, a shader that won't build) falls back to
/// the CPU with the reason logged.
///
/// With `verify`, both run and the GPU's result is held to the CPU's; a difference past the
/// task's equivalence is an error, and the CPU's result is the one returned. A verification
/// whose GPU half did not run (no device, or it fell back) is an error too: it compared
/// nothing, and must not read as a pass.
pub fn run<T>(
    device: ToolDevice,
    verify: bool,
    task: &Task<'_, T>,
    gpu: impl FnOnce(&mut GpuJobs) -> Result<T, String>,
    cpu: impl FnOnce() -> T,
) -> Result<(T, Ran), String> {
    run_in_halves(device, verify, task, gpu, Ok, cpu)
}

/// [`run`] with the GPU path in two halves: `submit` puts the work on the device it holds, and
/// `collect` waits for it ([`Pending::wait`]) with the device free for the next worker's. For
/// tasks a cook runs by the thousand, where one job at a time leaves the GPU idle between them.
pub fn run_in_halves<T, S>(
    device: ToolDevice,
    verify: bool,
    task: &Task<'_, T>,
    submit: impl FnOnce(&mut GpuJobs) -> Result<S, String>,
    collect: impl FnOnce(S) -> Result<T, String>,
    cpu: impl FnOnce() -> T,
) -> Result<(T, Ran), String> {
    let wants_gpu = match device {
        ToolDevice::Cpu => false,
        ToolDevice::Gpu => true,
        // A result that is only close goes into a cook's bytes, its hashes and the parity
        // runs only when asked for: `auto` takes the GPU where it gives the same bytes.
        ToolDevice::Auto => task.equivalence == Equivalence::Identical,
    };
    if !wants_gpu && !verify {
        return Ok((cpu(), Ran::Cpu { reason: None }));
    }
    ackee_core::profile_scope!(format!("tool::{}", task.name));
    let shared = match GpuJobs::shared() {
        // A machine without a GPU is the ordinary case for `auto`, not news for every task.
        Err(reason) if device == ToolDevice::Auto && !verify => {
            return Ok((
                cpu(),
                Ran::Cpu {
                    reason: Some(reason),
                },
            ));
        }
        shared => shared,
    };
    let attempted = shared.and_then(|shared| {
        let _place = Place::take();
        let mut jobs = shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if jobs.is_lost() {
            return Err(format!("{} was lost", jobs.adapter_name()));
        }
        // Inline: a worker holding the device that waited on the pool for the job's CPU half
        // could run another queued task asking for the device, and wait on itself (ADR 0161).
        let submitted = ackee_core::tasks::inline(|| submit(&mut jobs))?;
        // The device is the next job's while this one's results come back.
        drop(jobs);
        ackee_core::tasks::inline(|| collect(submitted))
    });
    finish(task, verify, attempted, cpu)
}

/// The same as [`run`] on a device the caller holds (the tests' own, split finely or lost).
pub fn run_on<T>(
    jobs: &mut GpuJobs,
    verify: bool,
    task: &Task<'_, T>,
    gpu: impl FnOnce(&mut GpuJobs) -> Result<T, String>,
    cpu: impl FnOnce() -> T,
) -> Result<(T, Ran), String> {
    let attempted = gpu(jobs);
    finish(task, verify, attempted, cpu)
}

fn finish<T>(
    task: &Task<'_, T>,
    verify: bool,
    attempted: Result<T, String>,
    cpu: impl FnOnce() -> T,
) -> Result<(T, Ran), String> {
    match attempted {
        Ok(on_gpu) if verify => {
            let reference = cpu();
            (task.compare)(&on_gpu, &reference).map_err(|difference| {
                format!(
                    "{}: the GPU's result is not the CPU's ({difference}); the GPU path is \
                     broken on this machine",
                    task.name
                )
            })?;
            Ok((reference, Ran::Gpu))
        }
        Ok(on_gpu) => Ok((on_gpu, Ran::Gpu)),
        Err(reason) if verify => Err(format!(
            "{}: --verify compared nothing: the GPU path did not run ({reason})",
            task.name
        )),
        Err(reason) => {
            ackee_core::log::warn!(task = task.name, %reason, "running on the CPU instead");
            Ok((
                cpu(),
                Ran::Cpu {
                    reason: Some(reason),
                },
            ))
        }
    }
}

/// Compares two byte results for [`Equivalence::Identical`]: the first difference, if any.
pub fn identical(a: &[u8], b: &[u8]) -> Result<(), String> {
    if a.len() != b.len() {
        return Err(format!("{} bytes against {}", a.len(), b.len()));
    }
    match a.iter().zip(b).position(|(x, y)| x != y) {
        None => Ok(()),
        Some(at) => Err(format!("byte {at} differs ({} against {})", a[at], b[at])),
    }
}

/// Compares two float results for [`Equivalence::Within`]: the largest difference, if it is
/// past `tolerance`.
pub fn within(a: &[f32], b: &[f32], tolerance: f64) -> Result<(), String> {
    if a.len() != b.len() {
        return Err(format!("{} values against {}", a.len(), b.len()));
    }
    let worst = a
        .iter()
        .zip(b)
        .map(|(x, y)| (f64::from(*x) - f64::from(*y)).abs())
        .fold(0.0f64, f64::max);
    if worst <= tolerance {
        Ok(())
    } else {
        Err(format!(
            "values differ by up to {worst:e}, past {tolerance:e}"
        ))
    }
}

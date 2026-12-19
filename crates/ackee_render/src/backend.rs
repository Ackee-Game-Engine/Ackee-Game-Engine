//! Which GPU backend a window renders with (Phase 28c), and what the D3D12 backend needs beside
//! the binary (Phase 28b), [ADR 0066].
//!
//! **The backend is a setting.** `[window] backend = "auto" | "vulkan" | "dx12"` (`"d3d12"` is
//! the same) chooses where a game's window renders, and a player's choice from the game's
//! options (`backend` among the graphics settings by name) overrides it from the next start;
//! the player hands the result to [`prefer_backend`] before it makes its window. `auto` is
//! [`WINDOWS_DEFAULT`] on Windows, the backend ADR 0066 chose from measurements, and wgpu's own
//! choice elsewhere. A backend whose device will not come up falls back to the other and then to
//! GL, and the renderer says why ([`BackendOutcome`]). `WGPU_BACKEND` overrides all of it, as it
//! always has. Only a window takes the preference: headless runs, the editor, parity and tests
//! keep taking what `WGPU_BACKEND` and wgpu's defaults give them, so none of their output moves.
//!
//! **DXC, named rather than hoped for.** wgpu's default D3D12 compiler, `Dx12Compiler::Auto`,
//! loads `dxcompiler.dll` by the ordinary DLL search and, where there is none, falls back to
//! FXC without a word. FXC stops at Shader Model 5.1, so the adapter then reports no ray queries
//! and no mesh shaders on a card whose hardware has both, and the backend takes the blame for a
//! missing file. The renderer instead looks for DXC itself, in this order:
//!
//! 1. beside the executable, which is where `ackee package` puts it for a game and
//!    `scripts/fetch-dxc.ps1` for the tools;
//! 2. `ACKEE_DXC_DIR`, a directory named by the person running it;
//! 3. the Windows SDK's redistributables (`Windows Kits\10\Redist\D3D\<arch>`), which a
//!    developer's machine has and a player's does not.
//!
//! A directory counts only with both `dxcompiler.dll` and `dxil.dll` in it: DXC without
//! `dxil.dll` compiles shaders it cannot sign, and D3D12 refuses unsigned shaders on every
//! machine without Developer Mode. The one found is handed to wgpu by path
//! (`Dx12Compiler::DynamicDxc`); its `dxil.dll` is loaded first by its full path, so DXC finds
//! it by name wherever the pair lives. Where there is none the compiler is FXC, chosen out loud:
//! the renderer says once, on a D3D12 device, that ray tracing and mesh shaders are off and why
//! ([`RenderCaps::why_no_ray_query`](crate::RenderCaps::why_no_ray_query),
//! [`RenderCaps::why_no_mesh_shaders`](crate::RenderCaps::why_no_mesh_shaders)).
//! `WGPU_DX12_COMPILER` still overrides all of it, and `ACKEE_DXC=off` takes FXC as a machine
//! without DXC would, for tests.
//!
//! **The Agility SDK, where it is shipped.** A `D3D12\D3D12Core.dll` beside the executable
//! (`scripts/fetch-agility.ps1` puts one there, `ackee package` copies it), or else in the
//! directory `ACKEE_AGILITY_DIR` names, is handed to wgpu's
//! Independent Devices support with the version it was built as, which is read from the file's
//! `D3D12SDKVersion` export without loading it: the runtime refuses a version that does not
//! match exactly. Windows builds from before August 2023, a mismatched file or a runtime older
//! than the system's fall back to the system runtime, which is what runs without one.
//! `WGPU_DX12_AGILITY_SDK_PATH` and `_VERSION` still override it.
//!
//! **Validation needs the debug layer of the runtime in use.** A debug build asks D3D12 to
//! validate, which is the debug layer's work, and the layer must match the runtime: Windows'
//! optional feature "Graphics Tools" for the system's, the SDK's own `d3d12SDKLayers.dll`
//! beside `D3D12Core.dll` for the Agility SDK's (`scripts/fetch-agility.ps1 -DebugLayer`, on a
//! developer's machine only; `ackee package` never carries it). Where they do not match the
//! engine's wgpu-hal runs D3D12 without validation rather than without a device, and
//! [`d3d12_validation`] and the log say which it was.
//!
//! **DXC's output kept across runs (28e).** wgpu compiles every pipeline's HLSL with DXC at
//! every start, which was most of D3D12's 30–45 s cold start. The engine's patched wgpu-hal
//! keeps what DXC produced on disk, keyed by the HLSL, every compile argument and DXC's own
//! identity, and hands it back on the next run ([ADR 0076]). The directory is chosen here,
//! before the D3D12 instance is created ([`dxc_cache_directory`]): `ACKEE_DXC_CACHE_DIR`, else
//! the pipeline-cache directory's `dxc` folder (the editor's and each game's player have one
//! under the user's cache directory), else none; [`set_dxc_cache_directory`] overrides both,
//! and `ACKEE_DXC_CACHE=off` turns the cache off whatever else asks for it. The cache changes
//! no frame: a hit is the bytes DXC wrote for the same input.
//!
//! [ADR 0066]: ../../../docs/adr/0066-direct3d-12-as-a-first-class-backend.md
//! [ADR 0076]: ../../../docs/adr/0076-the-engines-own-changes-to-wgpu-hal.md

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// The shader compiler's two files, both of which must be in a directory for it to count.
pub const DXC_FILES: [&str; 2] = ["dxcompiler.dll", "dxil.dll"];

/// The Agility SDK's runtime, in its directory beside the executable.
pub const AGILITY_DIR: &str = "D3D12";
/// The Agility SDK runtime's file name.
pub const AGILITY_RUNTIME: &str = "D3D12Core.dll";
/// The Agility SDK's debug layer, which sits beside its runtime on a developer's machine
/// (`scripts/fetch-agility.ps1 -DebugLayer`) and is never packaged with a game.
pub const AGILITY_DEBUG_LAYER: &str = "d3d12SDKLayers.dll";

/// Where the DXC in use was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DxcSource {
    /// Beside the executable: a packaged game, or tools `scripts/fetch-dxc.ps1` filled.
    BesideExecutable,
    /// `ACKEE_DXC_DIR`.
    Configured,
    /// The Windows SDK's redistributables, on a developer's machine.
    WindowsSdk,
}

impl DxcSource {
    pub fn describe(self) -> &'static str {
        match self {
            Self::BesideExecutable => "beside the executable",
            Self::Configured => "ACKEE_DXC_DIR",
            Self::WindowsSdk => "the Windows SDK",
        }
    }
}

/// A directory holding DXC, and why it was the one taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DxcFound {
    pub dir: PathBuf,
    pub source: DxcSource,
}

/// An Agility SDK runtime beside the executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgilityFound {
    /// The directory holding `D3D12Core.dll`.
    pub dir: PathBuf,
    /// The SDK version it was built as (`D3D12SDKVersion`, 619 for 1.619.x).
    pub version: u32,
    /// Whether the SDK's debug layer, [`AGILITY_DEBUG_LAYER`], is beside the runtime. This
    /// runtime validates with that file and no other, so without it a debug build runs
    /// D3D12 unvalidated ([`d3d12_validation`]).
    pub debug_layer: bool,
}

/// What the D3D12 instance is given, worked out once a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct D3d12Equipment {
    /// DXC, or `None` for FXC.
    pub dxc: Option<DxcFound>,
    /// Whether `ACKEE_DXC=off` asked for FXC, as a machine without DXC has.
    pub dxc_forced_off: bool,
    /// Whether `WGPU_DX12_COMPILER` chose the compiler instead.
    pub compiler_from_environment: bool,
    /// The Agility SDK beside the executable, if there is one to load.
    pub agility: Option<AgilityFound>,
    /// Whether `WGPU_DX12_AGILITY_SDK_PATH` chose the runtime instead.
    pub agility_from_environment: bool,
    /// Why a `D3D12Core.dll` beside the executable is not used, if one is there.
    pub agility_problem: Option<String>,
}

impl D3d12Equipment {
    /// Why a D3D12 device has no Shader Model 6.5 compiler, or `None` where it has one (or where
    /// `WGPU_DX12_COMPILER` chose, which says what it chose itself).
    pub fn why_no_dxc(&self) -> Option<&'static str> {
        if self.compiler_from_environment {
            return None;
        }
        if self.dxc_forced_off {
            return Some(
                "ACKEE_DXC=off asks D3D12 to compile with FXC, which stops at Shader Model 5.1",
            );
        }
        self.dxc.is_none().then_some(concat!(
            "no DXC (dxcompiler.dll and dxil.dll) beside the executable, in ACKEE_DXC_DIR or in ",
            "the Windows SDK, so D3D12 compiles with FXC, which stops at Shader Model 5.1: ",
            "put both files beside the executable (scripts/fetch-dxc.ps1)",
        ))
    }
}

/// The D3D12 equipment this process has, looked for on first use.
pub fn d3d12_equipment() -> &'static D3d12Equipment {
    static EQUIPMENT: OnceLock<D3d12Equipment> = OnceLock::new();
    EQUIPMENT.get_or_init(find_equipment)
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

fn find_equipment() -> D3d12Equipment {
    let compiler_from_environment = std::env::var_os("WGPU_DX12_COMPILER").is_some();
    let agility_from_environment = std::env::var_os("WGPU_DX12_AGILITY_SDK_PATH").is_some();
    let exe = exe_dir();
    let dxc_forced_off = ackee_core::cvar::forced_off("r.dxc");
    let dxc = if cfg!(windows) && !dxc_forced_off {
        let program_files = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
        dxc_candidates(
            exe.as_deref(),
            std::env::var_os("ACKEE_DXC_DIR").map(PathBuf::from),
            program_files.as_deref(),
        )
        .into_iter()
        .find(|(dir, _)| has_dxc(dir))
        .map(|(dir, source)| DxcFound { dir, source })
    } else {
        None
    };
    // Beside the executable, then `ACKEE_AGILITY_DIR` (the directory holding `D3D12\`, as
    // `ackee package` reads it).
    let mut agility = None;
    let mut agility_problem = None;
    if cfg!(windows) {
        let configured = std::env::var_os("ACKEE_AGILITY_DIR").map(PathBuf::from);
        for dir in exe.iter().cloned().chain(configured) {
            match find_agility(&dir) {
                Ok(Some(found)) => {
                    agility = Some(found);
                    break;
                }
                Ok(None) => {}
                Err(problem) => {
                    agility_problem = Some(problem);
                    break;
                }
            }
        }
    }
    D3d12Equipment {
        dxc,
        dxc_forced_off,
        compiler_from_environment,
        agility,
        agility_from_environment,
        agility_problem,
    }
}

/// Where DXC is looked for, in order: beside the executable, `ACKEE_DXC_DIR`, then the Windows
/// SDK's redistributables for this architecture.
pub fn dxc_candidates(
    exe_dir: Option<&Path>,
    configured: Option<PathBuf>,
    program_files_x86: Option<&Path>,
) -> Vec<(PathBuf, DxcSource)> {
    let mut candidates = Vec::new();
    if let Some(dir) = exe_dir {
        candidates.push((dir.to_path_buf(), DxcSource::BesideExecutable));
    }
    if let Some(dir) = configured {
        candidates.push((dir, DxcSource::Configured));
    }
    let arch = match std::env::consts::ARCH {
        "x86_64" => Some("x64"),
        "x86" => Some("x86"),
        "aarch64" => Some("arm64"),
        _ => None,
    };
    let kits = program_files_x86
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    if let Some(arch) = arch {
        candidates.push((
            kits.join(r"Windows Kits\10\Redist\D3D").join(arch),
            DxcSource::WindowsSdk,
        ));
    }
    candidates
}

/// Whether `dir` holds both of DXC's files.
pub fn has_dxc(dir: &Path) -> bool {
    DXC_FILES.iter().all(|file| dir.join(file).is_file())
}

/// The Agility SDK beside the executable: `Ok(None)` where there is none, and an error naming
/// what is wrong with one that is there but cannot be used.
fn find_agility(exe_dir: &Path) -> Result<Option<AgilityFound>, String> {
    let dir = exe_dir.join(AGILITY_DIR);
    let runtime = dir.join(AGILITY_RUNTIME);
    if !runtime.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&runtime)
        .map_err(|error| format!("cannot read {}: {error}", runtime.display()))?;
    let version = pe_export_u32(&bytes, "D3D12SDKVersion").ok_or_else(|| {
        format!(
            "{} has no D3D12SDKVersion export, so its version is unknown",
            runtime.display()
        )
    })?;
    let debug_layer = dir.join(AGILITY_DEBUG_LAYER).is_file();
    Ok(Some(AgilityFound {
        dir,
        version,
        debug_layer,
    }))
}

/// The `u32` a PE image exports as data under `name`, read from the file's bytes without
/// loading it: the Agility SDK's `D3D12Core.dll` exports `D3D12SDKVersion` this way, and
/// loading the DLL to ask would put a second `D3D12Core.dll` in the process beside the one the
/// runtime loads.
pub fn pe_export_u32(bytes: &[u8], name: &str) -> Option<u32> {
    let u16_at = |offset: usize| {
        bytes
            .get(offset..offset + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |offset: usize| {
        bytes
            .get(offset..offset + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let pe = u32_at(0x3c)? as usize;
    if bytes.get(pe..pe + 4)? != b"PE\0\0" {
        return None;
    }
    let sections = usize::from(u16_at(pe + 6)?);
    let optional_size = usize::from(u16_at(pe + 20)?);
    let optional = pe + 24;
    let directories = match u16_at(optional)? {
        0x20b => optional + 112, // PE32+
        0x10b => optional + 96,  // PE32
        _ => return None,
    };
    let export_rva = u32_at(directories)?;
    if export_rva == 0 {
        return None;
    }
    let section_table = optional + optional_size;
    // A relative virtual address to a file offset, through the section that holds it.
    let file_offset = |rva: u32| -> Option<usize> {
        (0..sections).find_map(|index| {
            let header = section_table + index * 40;
            let virtual_size = u32_at(header + 8)?;
            let virtual_address = u32_at(header + 12)?;
            let raw_size = u32_at(header + 16)?;
            let raw_pointer = u32_at(header + 20)?;
            let extent = virtual_size.max(raw_size);
            (rva >= virtual_address && rva - virtual_address < extent)
                .then(|| (rva - virtual_address + raw_pointer) as usize)
        })
    };
    let export = file_offset(export_rva)?;
    let names = u32_at(export + 24)? as usize;
    let functions = file_offset(u32_at(export + 28)?)?;
    let name_table = file_offset(u32_at(export + 32)?)?;
    let ordinals = file_offset(u32_at(export + 36)?)?;
    for index in 0..names {
        let name_offset = file_offset(u32_at(name_table + index * 4)?)?;
        let end = name_offset + name.len();
        if bytes.get(name_offset..end)? == name.as_bytes() && bytes.get(end) == Some(&0) {
            let ordinal = usize::from(u16_at(ordinals + index * 2)?);
            let rva = u32_at(functions + ordinal * 4)?;
            return u32_at(file_offset(rva)?);
        }
    }
    None
}

/// Keeps DXC's `dxil.dll` loaded by its full path, so that `dxcompiler.dll`, which loads it by
/// name, finds that one wherever the pair lives: Windows resolves a name to a module already
/// loaded before it searches any directory.
#[cfg(windows)]
fn preload_dxil(dir: &Path) {
    static DXIL: OnceLock<Option<libloading::Library>> = OnceLock::new();
    DXIL.get_or_init(|| {
        let path = dir.join("dxil.dll");
        // SAFETY: dxil.dll is Microsoft's shader validator from a directory that also holds the
        // compiler the renderer is about to load; its initialisation has no preconditions of
        // ours, and it stays loaded for the life of the process.
        match unsafe { libloading::Library::new(&path) } {
            Ok(library) => Some(library),
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "cannot load dxil.dll");
                None
            }
        }
    });
}

/// The DXC cache directory an application chose ([`set_dxc_cache_directory`]): `None` while it
/// has chosen nothing, `Some(None)` when it turned the cache off.
static DXC_CACHE_CHOICE: Mutex<Option<Option<PathBuf>>> = Mutex::new(None);

/// Where D3D12 instances created from now on keep DXC's output across runs, overriding
/// `ACKEE_DXC_CACHE_DIR` and the pipeline-cache directory; `None` keeps nothing.
/// `ACKEE_DXC_CACHE=off` still turns the cache off.
pub fn set_dxc_cache_directory(directory: Option<PathBuf>) {
    *DXC_CACHE_CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(directory);
}

/// Forgets [`set_dxc_cache_directory`]'s choice, so the environment and the pipeline-cache
/// directory decide again.
pub fn reset_dxc_cache_directory() {
    *DXC_CACHE_CHOICE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Whether `ACKEE_DXC_CACHE=off` (or `0`, `false`) turns the DXC cache off.
pub fn dxc_cache_forced_off() -> bool {
    ackee_core::cvar::forced_off("r.dxc_cache")
}

/// The directory D3D12 instances created now keep DXC's output in (see the module
/// documentation): none under `ACKEE_DXC_CACHE=off`, else the application's choice, else
/// `ACKEE_DXC_CACHE_DIR`, else the pipeline-cache directory's `dxc` folder.
pub fn dxc_cache_directory() -> Option<PathBuf> {
    if dxc_cache_forced_off() {
        return None;
    }
    if let Some(choice) = DXC_CACHE_CHOICE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return choice;
    }
    if let Some(dir) = ackee_core::cvar::text_given("r.dxc_cache_dir") {
        return Some(PathBuf::from(dir));
    }
    crate::pipeline_cache::directory().map(|dir| dir.join("dxc"))
}

/// Mixes `salt` into the DXC identity of D3D12 instances created from now on, as another DXC
/// would change it, so they find none of the entries written before. For tests.
#[doc(hidden)]
pub fn set_dxc_cache_identity_salt(salt: Option<String>) {
    #[cfg(windows)]
    wgpu::hal::dx12::set_dxc_cache_identity_salt(salt);
    #[cfg(not(windows))]
    let _ = salt;
}

/// What a D3D12 instance's DXC cache has done since the instance was created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DxcCacheStats {
    /// Shaders answered from the cache.
    pub hits: u64,
    /// Shaders DXC compiled because the cache had no entry.
    pub misses: u64,
    /// Entries refused as damaged (and compiled again).
    pub rejected: u64,
    /// Entries that could not be written.
    pub write_failures: u64,
}

/// The DXC cache's counts for the instance `device` came from, or `None` off D3D12, with FXC,
/// or with no cache directory.
pub fn dxc_cache_stats(device: &wgpu::Device) -> Option<DxcCacheStats> {
    #[cfg(windows)]
    {
        // SAFETY: the hal device is only read for its instance's counters.
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }?;
        let stats = hal.dxc_cache_stats()?;
        Some(DxcCacheStats {
            hits: stats.hits,
            misses: stats.misses,
            rejected: stats.rejected,
            write_failures: stats.write_failures,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = device;
        None
    }
}

/// What came of D3D12's own validation, the debug layer, in this process.
///
/// A debug build asks for it. The layer has to match the D3D12 runtime in use: the system's
/// runtime takes Windows' optional feature "Graphics Tools", and the Agility SDK's runtime
/// takes the `d3d12SDKLayers.dll` of the same SDK, beside its `D3D12Core.dll`. Where they do
/// not match no device opens with the layer on, so the engine's wgpu-hal leaves it off and
/// D3D12 runs unvalidated (`third_party/PATCHES.md`, change 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum D3d12Validation {
    /// No D3D12 instance has asked for validation (a release build, or no D3D12 yet).
    NotAsked,
    /// The debug layer is on.
    On,
    /// There is no debug layer on this machine.
    Missing,
    /// The debug layer does not match the runtime in use and was left off.
    Mismatched,
}

impl D3d12Validation {
    /// What to do about validation that was asked for and is off, or `None` where there is
    /// nothing to do.
    pub fn remedy(self, equipment: &D3d12Equipment) -> Option<&'static str> {
        if matches!(self, Self::NotAsked | Self::On) {
            return None;
        }
        let agility = equipment.agility.is_some() || equipment.agility_from_environment;
        Some(if agility {
            "the Agility SDK's runtime validates only with its own debug layer: \
             `scripts/fetch-agility.ps1 -DebugLayer` puts d3d12SDKLayers.dll beside \
             D3D12Core.dll"
        } else {
            "install or update Windows' optional feature \"Graphics Tools\", or run on the \
             Agility SDK with its debug layer (`scripts/fetch-agility.ps1 -DebugLayer`)"
        })
    }
}

/// What came of D3D12's debug layer the last time an instance of this process asked for
/// validation.
pub fn d3d12_validation() -> D3d12Validation {
    #[cfg(windows)]
    {
        use wgpu::hal::dx12::DebugLayerState;
        match wgpu::hal::dx12::debug_layer_state() {
            DebugLayerState::NotAsked => D3d12Validation::NotAsked,
            DebugLayerState::On => D3d12Validation::On,
            DebugLayerState::Missing => D3d12Validation::Missing,
            DebugLayerState::Mismatched => D3d12Validation::Mismatched,
        }
    }
    #[cfg(not(windows))]
    {
        D3d12Validation::NotAsked
    }
}

/// Gives the D3D12 options of `descriptor` the compiler and runtime this process has (see the
/// module documentation), leaving whatever the environment already chose, and tells the
/// patched wgpu-hal where to keep DXC's output ([`dxc_cache_directory`]).
pub fn equip_d3d12(descriptor: &mut wgpu::InstanceDescriptor) {
    if !cfg!(windows) || !descriptor.backends.contains(wgpu::Backends::DX12) {
        return;
    }
    // DRED's breadcrumbs, before any device is made, where `r.gpu_breadcrumbs` asks (85e).
    crate::gpu_breadcrumbs::enable_if_asked();
    #[cfg(windows)]
    wgpu::hal::dx12::set_dxc_cache_directory(dxc_cache_directory());
    let equipment = d3d12_equipment();
    let options = &mut descriptor.backend_options.dx12;
    if !equipment.compiler_from_environment {
        options.shader_compiler = match &equipment.dxc {
            Some(found) => {
                #[cfg(windows)]
                preload_dxil(&found.dir);
                wgpu::Dx12Compiler::DynamicDxc {
                    dxc_path: found
                        .dir
                        .join("dxcompiler.dll")
                        .to_string_lossy()
                        .into_owned(),
                }
            }
            // FXC by name, since `Auto` might yet find some other `dxcompiler.dll` on PATH
            // that nobody chose, and a `DynamicDxc` that cannot load fails the whole backend.
            None => wgpu::Dx12Compiler::Fxc,
        };
    }
    if !equipment.agility_from_environment
        && let Some(agility) = &equipment.agility
    {
        let mut path = agility.dir.to_string_lossy().into_owned();
        if !path.ends_with('\\') {
            path.push('\\');
        }
        options.agility_sdk = Some(
            wgpu::wgt::Dx12AgilitySDK {
                sdk_version: agility.version,
                sdk_path: path,
                on_load_failure: wgpu::wgt::Dx12AgilitySDKLoadFailure::Fallback,
            }
            .with_env(),
        );
    }
}

/// An instance descriptor from the environment (`WGPU_BACKEND` and friends), with D3D12 given
/// its compiler and runtime ([`equip_d3d12`]).
pub fn instance_descriptor() -> wgpu::InstanceDescriptor {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    equip_d3d12(&mut descriptor);
    descriptor
}

/// Says once a process, on a D3D12 device, what it was given: the compiler and where it came
/// from, and the Agility SDK. Called when a renderer is built.
pub(crate) fn report(backend: wgpu::Backend) {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    if backend != wgpu::Backend::Dx12 {
        return;
    }
    REPORTED.call_once(|| {
        let equipment = d3d12_equipment();
        match (&equipment.dxc, equipment.compiler_from_environment) {
            (_, true) => tracing::info!("D3D12 compiles with what WGPU_DX12_COMPILER chose"),
            (Some(found), false) => tracing::info!(
                dir = %found.dir.display(),
                from = found.source.describe(),
                "D3D12 compiles with DXC"
            ),
            (None, false) => tracing::warn!(
                reason = equipment.why_no_dxc().unwrap_or_default(),
                "D3D12 has no DXC: ray tracing and mesh shaders are off (reflections take the \
                 screen-space path, meshlets the compute cull)"
            ),
        }
        #[cfg(windows)]
        match wgpu::hal::dx12::dxc_cache_directory() {
            Some(dir) => tracing::info!(
                dir = %dir.display(),
                "D3D12 keeps DXC's output across runs"
            ),
            None => tracing::info!(
                "D3D12 keeps no DXC output across runs (no cache directory, or \
                 ACKEE_DXC_CACHE=off)"
            ),
        }
        if let Some(agility) = equipment
            .agility
            .as_ref()
            .filter(|_| !equipment.agility_from_environment)
        {
            tracing::info!(
                version = agility.version,
                dir = %agility.dir.display(),
                "D3D12 asked for the Agility SDK beside the executable (the system runtime \
                 where it will not load)"
            );
        }
        if let Some(problem) = &equipment.agility_problem {
            tracing::warn!(problem, "the Agility SDK beside the executable is not used");
        }
        let validation = d3d12_validation();
        match validation.remedy(equipment) {
            Some(remedy) => tracing::warn!(
                state = ?validation,
                remedy,
                "D3D12 runs without its debug layer, so nothing checks how the engine uses \
                 D3D12"
            ),
            None if validation == D3d12Validation::On => {
                tracing::info!("D3D12 validates with its debug layer");
            }
            None => {}
        }
    });
}

// ----- Phase 28c: which backend a window renders with -------------------------------------------

/// Which GPU backend a window renders with: `[window] backend`, or the player's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BackendChoice {
    /// [`WINDOWS_DEFAULT`] on Windows; wgpu's own choice elsewhere.
    #[default]
    Auto,
    Vulkan,
    /// Direct3D 12 (Windows only; elsewhere it is taken as `Auto`, with a warning).
    Dx12,
}

impl BackendChoice {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Vulkan, Self::Dx12];

    /// `auto`, `vulkan`, `dx12` or `d3d12`, in any case.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "vulkan" => Some(Self::Vulkan),
            "dx12" | "d3d12" => Some(Self::Dx12),
            _ => None,
        }
    }

    /// The name `[window] backend` takes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vulkan => "vulkan",
            Self::Dx12 => "dx12",
        }
    }

    /// The number the `backend` graphics setting reads and writes: 0 auto, 1 Vulkan, 2 D3D12.
    pub fn index(self) -> u32 {
        match self {
            Self::Auto => 0,
            Self::Vulkan => 1,
            Self::Dx12 => 2,
        }
    }

    /// [`Self::index`] back, for a whole number from 0 to 2.
    pub fn from_index(value: f64) -> Option<Self> {
        if value.fract() != 0.0 {
            return None;
        }
        match value as i64 {
            0 => Some(Self::Auto),
            1 => Some(Self::Vulkan),
            2 => Some(Self::Dx12),
            _ => None,
        }
    }
}

/// The backend `auto` means on Windows, chosen from the measurements ADR 0066 records: Vulkan,
/// whose D3D12 twin is at parity but slower to start (no pipeline cache in wgpu 30's D3D12
/// backend) and not faster on the reference scenes.
pub const WINDOWS_DEFAULT: BackendChoice = BackendChoice::Vulkan;

/// The number the `backend_active` graphics setting reads for a backend: 1 Vulkan, 2 D3D12,
/// 3 GL, 4 Metal, 5 WebGPU, 0 for none.
pub fn backend_index(backend: wgpu::Backend) -> u32 {
    match backend {
        wgpu::Backend::Vulkan => 1,
        wgpu::Backend::Dx12 => 2,
        wgpu::Backend::Gl => 3,
        wgpu::Backend::Metal => 4,
        wgpu::Backend::BrowserWebGpu => 5,
        _ => 0,
    }
}

/// A backend's name as the engine says it: "Vulkan", "D3D12", "GL", "Metal", "WebGPU".
pub fn backend_name(backend: wgpu::Backend) -> &'static str {
    match backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Dx12 => "D3D12",
        wgpu::Backend::Gl => "GL",
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::BrowserWebGpu => "WebGPU",
        _ => "none",
    }
}

/// The key in a game's player settings (`player_settings.ron`) under which the `backend`
/// graphics setting keeps the player's choice for the next start (0 auto, 1 Vulkan, 2 D3D12).
/// The engine's, beside the game's own keys; a game has no reason to write it by that name.
pub const BACKEND_SETTING: &str = "ackee.backend";

static PREFERRED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The backend windows made from now on render with, before `WGPU_BACKEND`, which still
/// overrides it. The player calls it with `[window] backend` or the player's saved choice
/// before it makes its window; nothing else reads it.
pub fn prefer_backend(choice: BackendChoice) {
    PREFERRED.store(choice.index(), std::sync::atomic::Ordering::Relaxed);
}

/// What [`prefer_backend`] was last given (`Auto` until then).
pub fn preferred_backend() -> BackendChoice {
    BackendChoice::from_index(f64::from(
        PREFERRED.load(std::sync::atomic::Ordering::Relaxed),
    ))
    .unwrap_or_default()
}

/// `WGPU_BACKEND`, where it is set.
fn environment_backends() -> Option<wgpu::Backends> {
    std::env::var_os("WGPU_BACKEND")
        .is_some()
        .then(wgpu::Backends::from_env)
        .flatten()
}

/// The backends a window tries in turn for `choice`: the chosen one, then the other, then GL on
/// Windows; one attempt with wgpu's own choice elsewhere for `auto`; and exactly what
/// `WGPU_BACKEND` says wherever it is set.
pub fn attempt_order(
    choice: BackendChoice,
    windows: bool,
    environment: Option<wgpu::Backends>,
) -> Vec<wgpu::Backends> {
    if let Some(backends) = environment {
        return vec![backends];
    }
    let choice = match choice {
        BackendChoice::Auto if windows => WINDOWS_DEFAULT,
        BackendChoice::Dx12 if !windows => BackendChoice::Auto,
        other => other,
    };
    match (choice, windows) {
        (BackendChoice::Vulkan, true) => vec![
            wgpu::Backends::VULKAN,
            wgpu::Backends::DX12,
            wgpu::Backends::GL,
        ],
        (BackendChoice::Dx12, _) => vec![
            wgpu::Backends::DX12,
            wgpu::Backends::VULKAN,
            wgpu::Backends::GL,
        ],
        (BackendChoice::Vulkan, false) => vec![wgpu::Backends::VULKAN, wgpu::Backends::GL],
        (BackendChoice::Auto, _) => vec![wgpu::Backends::all()],
    }
}

/// The attempts a window makes for `choice` on this machine, in this environment.
pub fn window_attempts(choice: BackendChoice) -> Vec<wgpu::Backends> {
    if choice == BackendChoice::Dx12 && !cfg!(windows) {
        tracing::warn!("[window] backend = \"dx12\" asks for Direct3D 12, which is Windows only");
    }
    attempt_order(choice, cfg!(windows), environment_backends())
}

/// A backend `ACKEE_BACKEND_FAIL` (a comma-separated list: `vulkan`, `dx12`, `gl`) says to treat
/// as if its device would not come up, for testing the fallback; `None` for the others.
pub fn forced_failure(backends: wgpu::Backends) -> Option<String> {
    let list = ackee_core::cvar::text_given("r.backend_fail")?;
    let failed = list.split(',').any(|name| {
        let named = match name.trim().to_ascii_lowercase().as_str() {
            "vulkan" => wgpu::Backends::VULKAN,
            "dx12" | "d3d12" => wgpu::Backends::DX12,
            "gl" => wgpu::Backends::GL,
            _ => wgpu::Backends::empty(),
        };
        !named.is_empty() && backends == named
    });
    failed.then(|| "ACKEE_BACKEND_FAIL asks it to fail".to_owned())
}

/// The names of the backends in a set, for messages.
fn backends_name(backends: wgpu::Backends) -> String {
    if backends == wgpu::Backends::all() {
        return "any backend".to_owned();
    }
    let names: Vec<_> = [
        (wgpu::Backends::VULKAN, "Vulkan"),
        (wgpu::Backends::DX12, "D3D12"),
        (wgpu::Backends::GL, "GL"),
        (wgpu::Backends::METAL, "Metal"),
        (wgpu::Backends::BROWSER_WEBGPU, "WebGPU"),
    ]
    .into_iter()
    .filter(|(flag, _)| backends.contains(*flag))
    .map(|(_, name)| name)
    .collect();
    names.join(" or ")
}

/// How a renderer came to be on its backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendOutcome {
    /// What was asked for; `None` for a renderer made on an instance the caller gave, which
    /// takes what it was told (the editor, headless runs, tests).
    pub chosen: Option<BackendChoice>,
    /// Whether `WGPU_BACKEND` decided instead.
    pub from_environment: bool,
    /// The backend the renderer runs on.
    pub active: wgpu::Backend,
    /// The backends tried before it and why each did not come up.
    pub fell_back: Vec<(String, String)>,
}

impl BackendOutcome {
    /// A renderer made on an instance it was handed.
    pub fn told(active: wgpu::Backend) -> Self {
        Self {
            chosen: None,
            from_environment: false,
            active,
            fell_back: Vec::new(),
        }
    }

    /// "D3D12", or "Vulkan (D3D12 did not come up: ...)" after a fallback.
    pub fn describe(&self) -> String {
        let name = backend_name(self.active);
        if self.fell_back.is_empty() {
            return name.to_owned();
        }
        let why: Vec<_> = self
            .fell_back
            .iter()
            .map(|(backend, why)| format!("{backend} did not come up: {why}"))
            .collect();
        format!("{name} ({})", why.join("; "))
    }
}

/// Runs `attempt` on each backend in `attempts` until one comes up, returning what it made and
/// the failures before it, or the last failure. `attempt` is told whether it is the last one,
/// which alone may settle for a software adapter.
pub(crate) async fn first_that_comes_up<T>(
    attempts: &[wgpu::Backends],
    mut attempt: impl AsyncFnMut(wgpu::Backends, bool) -> Result<T, crate::RenderError>,
) -> Result<(T, Vec<(String, String)>), crate::RenderError> {
    let mut failures = Vec::new();
    let mut last_error = None;
    for (index, &backends) in attempts.iter().enumerate() {
        let last = index + 1 == attempts.len();
        let result = match forced_failure(backends) {
            Some(why) => Err(why),
            None => attempt(backends, last).await.map_err(|error| {
                let why = error.to_string();
                last_error = Some(error);
                why
            }),
        };
        match result {
            Ok(made) => return Ok((made, failures)),
            Err(why) => {
                if let Some(next) = attempts.get(index + 1) {
                    tracing::warn!(
                        reason = %why,
                        "{} did not come up; trying {}",
                        backends_name(backends),
                        backends_name(*next)
                    );
                }
                failures.push((backends_name(backends), why));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        crate::RenderError::Backend("no backend was allowed to come up".to_owned())
    }))
}

/// A hardware adapter only, for an attempt that is not the last: a software one (WARP on D3D12)
/// is worth less than the next backend's hardware.
pub(crate) async fn request_hardware_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, crate::RenderError> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: surface,
            apply_limit_buckets: false,
        })
        .await
        .map_err(crate::RenderError::NoAdapter)?;
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        return Err(crate::RenderError::Backend(format!(
            "only a software adapter ({})",
            adapter.get_info().name
        )));
    }
    Ok(adapter)
}

/// Whether this machine has a hardware adapter on `backend`. The backend a renderer already runs
/// on is known without asking; the other is asked once a process, by making an instance of that
/// backend alone and listing its adapters.
///
/// That can take the driver many seconds (a first D3D12 instance beside a running Vulkan device
/// took 9.7 s on an RTX 4070), so it never happens on the caller's thread: the first call starts
/// it on one of its own, and until that has an answer this says `true`, which is what it turns out
/// to be on any machine the Full tier runs on. A menu that asks every frame shows the truth when
/// it is in.
pub fn available(backend: wgpu::Backend, active: Option<wgpu::Backend>) -> bool {
    if active == Some(backend) {
        return true;
    }
    static VULKAN: OnceLock<bool> = OnceLock::new();
    static DX12: OnceLock<bool> = OnceLock::new();
    static ASKED: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
    let (cell, asked, backends) = match backend {
        wgpu::Backend::Vulkan => (&VULKAN, &ASKED[0], wgpu::Backends::VULKAN),
        wgpu::Backend::Dx12 if cfg!(windows) => (&DX12, &ASKED[1], wgpu::Backends::DX12),
        _ => return false,
    };
    if let Some(known) = cell.get() {
        return *known;
    }
    if !asked.swap(true, Ordering::AcqRel) {
        let ask = move || {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
            });
            let found = pollster::block_on(instance.enumerate_adapters(backends))
                .iter()
                .any(|adapter| adapter.get_info().device_type != wgpu::DeviceType::Cpu);
            let _ = cell.set(found);
        };
        let started = std::thread::Builder::new()
            .name("backend check".into())
            .spawn(ask);
        if let Err(error) = started {
            tracing::warn!(%error, "cannot ask whether another backend is here");
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asking about a backend that is not running must not hold up the frame that asks.
    #[test]
    fn asking_about_another_backend_does_not_wait_for_it() {
        let start = std::time::Instant::now();
        available(wgpu::Backend::Vulkan, None);
        available(wgpu::Backend::Dx12, None);
        assert!(start.elapsed() < std::time::Duration::from_millis(50));
        assert!(available(
            wgpu::Backend::Vulkan,
            Some(wgpu::Backend::Vulkan)
        ));
        assert!(!available(wgpu::Backend::Gl, None));
    }

    #[test]
    fn a_backend_choice_reads_as_it_is_written() {
        for choice in BackendChoice::ALL {
            assert_eq!(BackendChoice::parse(choice.name()), Some(choice));
            assert_eq!(
                BackendChoice::from_index(f64::from(choice.index())),
                Some(choice)
            );
        }
        assert_eq!(BackendChoice::parse("D3D12"), Some(BackendChoice::Dx12));
        assert_eq!(
            BackendChoice::parse(" Vulkan "),
            Some(BackendChoice::Vulkan)
        );
        assert_eq!(BackendChoice::parse("metal"), None);
        assert_eq!(BackendChoice::from_index(1.5), None);
        assert_eq!(BackendChoice::from_index(3.0), None);
        assert_eq!(BackendChoice::from_index(-1.0), None);
    }

    #[test]
    fn each_choice_tries_what_it_names_first_and_falls_back() {
        use wgpu::Backends as B;
        let on_windows = |choice| attempt_order(choice, true, None);
        assert_eq!(on_windows(BackendChoice::Dx12), [B::DX12, B::VULKAN, B::GL]);
        assert_eq!(
            on_windows(BackendChoice::Vulkan),
            [B::VULKAN, B::DX12, B::GL]
        );
        assert_eq!(
            on_windows(BackendChoice::Auto),
            on_windows(WINDOWS_DEFAULT),
            "auto is the measured default on Windows"
        );
        // Elsewhere there is no D3D12 to ask for, and auto is wgpu's own choice.
        assert_eq!(attempt_order(BackendChoice::Auto, false, None), [B::all()]);
        assert_eq!(attempt_order(BackendChoice::Dx12, false, None), [B::all()]);
        assert_eq!(
            attempt_order(BackendChoice::Vulkan, false, None),
            [B::VULKAN, B::GL]
        );
        // WGPU_BACKEND says exactly what is tried.
        assert_eq!(
            attempt_order(BackendChoice::Dx12, true, Some(B::VULKAN)),
            [B::VULKAN]
        );
    }

    #[test]
    fn an_outcome_says_what_it_fell_back_from() {
        let mut outcome = BackendOutcome::told(wgpu::Backend::Dx12);
        assert_eq!(outcome.describe(), "D3D12");
        outcome.active = wgpu::Backend::Vulkan;
        outcome
            .fell_back
            .push(("D3D12".to_owned(), "no adapter".to_owned()));
        assert_eq!(
            outcome.describe(),
            "Vulkan (D3D12 did not come up: no adapter)"
        );
        assert_eq!(
            backends_name(wgpu::Backends::DX12 | wgpu::Backends::VULKAN),
            "Vulkan or D3D12"
        );
        assert_eq!(backend_index(wgpu::Backend::Dx12), 2);
    }

    /// A PE32+ image with one section and an export table naming `D3D12SDKVersion` (and a
    /// longer name that starts the same way, which must not match).
    fn image(version: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x400];
        let put16 = |bytes: &mut Vec<u8>, at: usize, v: u16| {
            bytes[at..at + 2].copy_from_slice(&v.to_le_bytes())
        };
        let put32 = |bytes: &mut Vec<u8>, at: usize, v: u32| {
            bytes[at..at + 4].copy_from_slice(&v.to_le_bytes())
        };
        bytes[0..2].copy_from_slice(b"MZ");
        put32(&mut bytes, 0x3c, 0x40);
        bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        put16(&mut bytes, 0x40 + 6, 1); // one section
        put16(&mut bytes, 0x40 + 20, 240); // optional header size
        let optional = 0x40 + 24;
        put16(&mut bytes, optional, 0x20b);
        put32(&mut bytes, optional + 112, 0x1000); // export directory RVA
        put32(&mut bytes, optional + 116, 0x100);
        let section = optional + 240;
        put32(&mut bytes, section + 8, 0x200); // virtual size
        put32(&mut bytes, section + 12, 0x1000); // virtual address
        put32(&mut bytes, section + 16, 0x200); // raw size
        put32(&mut bytes, section + 20, 0x200); // raw pointer
        // The export directory at RVA 0x1000, file 0x200.
        let export = 0x200;
        put32(&mut bytes, export + 20, 2); // functions
        put32(&mut bytes, export + 24, 2); // names
        put32(&mut bytes, export + 28, 0x1040); // functions table
        put32(&mut bytes, export + 32, 0x1050); // names table
        put32(&mut bytes, export + 36, 0x1060); // ordinals table
        put32(&mut bytes, 0x240, 0x10a0); // function 0: the longer name's data
        put32(&mut bytes, 0x244, 0x10a4); // function 1: the version
        put32(&mut bytes, 0x250, 0x1070); // name 0
        put32(&mut bytes, 0x254, 0x1088); // name 1
        put16(&mut bytes, 0x260, 0);
        put16(&mut bytes, 0x262, 1);
        bytes[0x270..0x270 + 20].copy_from_slice(b"D3D12SDKVersionLong\0");
        bytes[0x288..0x288 + 16].copy_from_slice(b"D3D12SDKVersion\0");
        put32(&mut bytes, 0x2a0, 7);
        put32(&mut bytes, 0x2a4, version);
        bytes
    }

    #[test]
    fn a_data_export_is_read_from_the_file() {
        assert_eq!(pe_export_u32(&image(619), "D3D12SDKVersion"), Some(619));
        assert_eq!(pe_export_u32(&image(619), "D3D12SDKPath"), None);
        assert_eq!(
            pe_export_u32(&image(619), "D3D12SDK"),
            None,
            "a prefix is not a name"
        );
    }

    #[test]
    fn what_is_not_a_pe_image_has_no_exports() {
        assert_eq!(pe_export_u32(b"", "D3D12SDKVersion"), None);
        assert_eq!(pe_export_u32(&[0u8; 64], "D3D12SDKVersion"), None);
        let mut truncated = image(619);
        truncated.truncate(0x280);
        assert_eq!(pe_export_u32(&truncated, "D3D12SDKVersion"), None);
    }

    /// The system's own runtime exports its version the same way an Agility SDK's does.
    #[test]
    fn the_system_runtime_says_its_version() {
        let system = std::env::var_os("SystemRoot")
            .map(|root| PathBuf::from(root).join(r"System32\D3D12Core.dll"));
        let Some(bytes) = system.and_then(|path| std::fs::read(path).ok()) else {
            eprintln!("skipping: no D3D12Core.dll (not Windows 10 20H2 or later)");
            return;
        };
        let version = pe_export_u32(&bytes, "D3D12SDKVersion").expect("the export is there");
        assert!((600..2000).contains(&version), "{version}");
    }

    #[test]
    fn dxc_is_looked_for_beside_the_binary_then_configured_then_in_the_sdk() {
        let candidates = dxc_candidates(
            Some(Path::new(r"C:\game")),
            Some(PathBuf::from(r"D:\dxc")),
            Some(Path::new(r"C:\PF86")),
        );
        let sources: Vec<_> = candidates.iter().map(|(_, source)| *source).collect();
        assert_eq!(
            &sources[..2],
            [DxcSource::BesideExecutable, DxcSource::Configured]
        );
        assert_eq!(candidates[0].0, PathBuf::from(r"C:\game"));
        if std::env::consts::ARCH == "x86_64" {
            assert_eq!(
                candidates[2],
                (
                    // Joined as `dxc_candidates` joins it, which is the same path on Windows
                    // and keeps `/` between the parts elsewhere.
                    Path::new(r"C:\PF86")
                        .join(r"Windows Kits\10\Redist\D3D")
                        .join("x64"),
                    DxcSource::WindowsSdk
                )
            );
        }
        let without = dxc_candidates(None, None, None);
        assert!(
            without
                .iter()
                .all(|(_, source)| *source == DxcSource::WindowsSdk)
        );
    }

    #[test]
    fn a_directory_counts_only_with_both_files() {
        let dir = std::env::temp_dir().join(format!("ackee-dxc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dxcompiler.dll"), b"stub").unwrap();
        assert!(!has_dxc(&dir), "the compiler alone cannot sign");
        std::fs::write(dir.join("dxil.dll"), b"stub").unwrap();
        assert!(has_dxc(&dir));
        for file in DXC_FILES {
            std::fs::remove_file(dir.join(file)).unwrap();
        }
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn a_missing_dxc_says_what_to_do() {
        let without = D3d12Equipment {
            dxc: None,
            dxc_forced_off: false,
            compiler_from_environment: false,
            agility: None,
            agility_from_environment: false,
            agility_problem: None,
        };
        let reason = without.why_no_dxc().expect("a reason");
        assert!(
            reason.contains("dxcompiler.dll") && reason.contains("FXC"),
            "{reason}"
        );
        let chosen = D3d12Equipment {
            compiler_from_environment: true,
            ..without.clone()
        };
        assert_eq!(chosen.why_no_dxc(), None, "WGPU_DX12_COMPILER chose");
        let forced = D3d12Equipment {
            dxc_forced_off: true,
            ..without.clone()
        };
        assert!(forced.why_no_dxc().unwrap().contains("ACKEE_DXC=off"));
        let with = D3d12Equipment {
            dxc: Some(DxcFound {
                dir: PathBuf::from("x"),
                source: DxcSource::WindowsSdk,
            }),
            ..without
        };
        assert_eq!(with.why_no_dxc(), None);
    }
}

//! What the D3D12 backend needs beside the binary (Phase 28b, [ADR 0066]).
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
//! [ADR 0066]: ../../../docs/adr/0066-direct3d-12-as-a-first-class-backend.md

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The shader compiler's two files, both of which must be in a directory for it to count.
pub const DXC_FILES: [&str; 2] = ["dxcompiler.dll", "dxil.dll"];

/// The Agility SDK's runtime, in its directory beside the executable.
pub const AGILITY_DIR: &str = "D3D12";
/// The Agility SDK runtime's file name.
pub const AGILITY_RUNTIME: &str = "D3D12Core.dll";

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
    let dxc_forced_off = std::env::var("ACKEE_DXC")
        .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "false"));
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
    Ok(Some(AgilityFound { dir, version }))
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

/// Gives the D3D12 options of `descriptor` the compiler and runtime this process has (see the
/// module documentation), leaving whatever the environment already chose.
pub fn equip_d3d12(descriptor: &mut wgpu::InstanceDescriptor) {
    if !cfg!(windows) || !descriptor.backends.contains(wgpu::Backends::DX12) {
        return;
    }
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
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    PathBuf::from(r"C:\PF86\Windows Kits\10\Redist\D3D\x64"),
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

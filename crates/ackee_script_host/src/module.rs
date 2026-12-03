//! Loading a module library and validating its description.

use std::alloc::Layout;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ackee_reflect::{EventDesc, FieldDesc, FunctionDesc};
use ackee_script_api::*;
use libloading::Library;

use crate::error::ScriptError;
use crate::slot::ScriptVTable;
use crate::types::{ModuleTypes, c_string, read_prefix};

/// Minimum supported language versions (see docs/ARCHITECTURE.md).
const MIN_CPLUSPLUS: u32 = 202002;
const MIN_RUST_EDITION: u32 = 2024;
const MIN_RUSTC: (u32, u32) = (1, 96);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Cpp,
    Rust,
    /// A graph module: visual scripts the host compiles and runs.
    Graph,
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cpp => "C++",
            Self::Rust => "Rust",
            Self::Graph => "Graph",
        })
    }
}

/// Metadata reported by a loaded module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleInfo {
    pub name: String,
    pub language: Language,
    /// C++: `__cplusplus` (e.g. 202302). Rust: edition (e.g. 2024).
    pub language_version: u32,
    pub toolchain: String,
    pub component_types: Vec<String>,
    /// The module's tests (ABI 1.30, Phase 44d), in name order.
    pub tests: Vec<ModuleTest>,
}

/// One test a module has (ABI 1.30's `AckeeTestInfo`): a component that, spawned into a scene
/// loaded headless, plays it and reports with `test_fail` and `test_pass`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleTest {
    pub name: String,
    /// The component that runs it, qualified (`module.Type`).
    pub component: String,
    /// The scene, relative to the asset directory.
    pub scene: String,
    /// An input recording to replay, relative to the asset directory.
    pub replay: Option<String>,
    /// Frames to run at most.
    pub frames: u32,
}

impl ModuleInfo {
    /// Human-readable language standard, e.g. `C++23` or `Rust 2024`.
    pub fn language_label(&self) -> String {
        match self.language {
            Language::Cpp => format!("C++{}", cpp_standard_name(self.language_version)),
            Language::Rust => format!("Rust {}", self.language_version),
            Language::Graph => format!("Graph (format {})", self.language_version),
        }
    }
}

fn cpp_standard_name(cplusplus: u32) -> String {
    match cplusplus {
        202002 => "20".into(),
        202302 => "23".into(),
        v if v > 202302 => "26".into(),
        v => format!(" ({v})"),
    }
}

pub(crate) struct ComponentDef {
    pub(crate) name: String,
    pub(crate) layout: Layout,
    pub(crate) fields: Vec<FieldDesc>,
    pub(crate) functions: Vec<(FunctionDesc, AckeeInvokeFn)>,
    pub(crate) events: Vec<EventDesc>,
    pub(crate) vtable: ScriptVTable,
    /// Set for graph components, which the host builds and runs itself.
    pub(crate) graph: Option<std::sync::Arc<crate::graph::GraphRuntime>>,
    /// ABI 1.9: the type's ticks may run on several threads at once, one entity per call.
    pub(crate) parallel: bool,
    /// ABI 1.49: the components this one requires, by name as declared.
    pub(crate) requires: Vec<String>,
    /// The ABI minor its module was built against (`AckeeModuleDesc::abi_minor`); the host's
    /// own for graph components. Calls that changed their answers keep the old ones for an
    /// older module (ABI 1.51's senses).
    pub(crate) abi_minor: u32,
}

pub(crate) struct ModuleDef {
    pub(crate) info: ModuleInfo,
    pub(crate) components: Vec<ComponentDef>,
    /// ABI 1.52: data components, resources and systems, each by name.
    pub(crate) data: Vec<crate::data::DataDef>,
    pub(crate) resources: Vec<crate::data::DataDef>,
    pub(crate) systems: Vec<crate::systems::SystemDef>,
    /// `AckeeModuleDesc::abi_minor`.
    pub(crate) abi_minor: u32,
}

/// A loaded shadow copy of a module library, or nothing for a statically linked module.
pub(crate) struct LoadedLibrary {
    library: Option<Library>,
    shadow_path: PathBuf,
}

impl LoadedLibrary {
    /// The "library" of a module linked into the executable.
    pub(crate) fn linked() -> Self {
        Self {
            library: None,
            shadow_path: PathBuf::new(),
        }
    }

    /// Unloads the library and deletes its shadow copy.
    pub(crate) fn unload(mut self) {
        self.close();
    }

    /// Keeps the library loaded for the rest of the process.
    pub(crate) fn leak(mut self) {
        std::mem::forget(self.library.take());
    }

    fn close(&mut self) {
        if let Some(library) = self.library.take() {
            if let Err(error) = library.close() {
                ackee_core::log::warn!(%error, "failed to unload module library");
            }
            let _ = std::fs::remove_file(&self.shadow_path);
        }
    }
}

impl Drop for LoadedLibrary {
    fn drop(&mut self) {
        self.close();
    }
}

/// Copies the library to a unique temporary path (so the original can be rebuilt while
/// loaded), loads it, and validates what `ackee_module_init` returns.
pub(crate) fn load(
    path: &Path,
    api: &'static AckeeApi,
) -> Result<(LoadedLibrary, ModuleDef), ScriptError> {
    if !path.is_file() {
        return Err(ScriptError::ModuleNotFound(path.to_owned()));
    }
    let shadow_path = shadow_copy(path)?;
    // SAFETY: loading a library runs its initializers. Ackee modules are trusted game code.
    let library = unsafe { Library::new(&shadow_path) }.map_err(|e| {
        let _ = std::fs::remove_file(&shadow_path);
        ScriptError::LoadFailed {
            path: path.to_owned(),
            message: e.to_string(),
        }
    })?;
    let loaded = LoadedLibrary {
        library: Some(library),
        shadow_path,
    };

    let init: AckeeModuleInitFn = {
        let library = loaded.library.as_ref().expect("just loaded");
        // SAFETY: the symbol, if present, has the documented `ackee_module_init` signature.
        match unsafe { library.get::<AckeeModuleInitFn>(b"ackee_module_init\0") } {
            Ok(symbol) => *symbol,
            Err(_) => {
                return Err(ScriptError::MissingEntryPoint {
                    path: path.to_owned(),
                });
            }
        }
    };
    // SAFETY: the entry point comes from the library, which stays loaded as `loaded`.
    let def = unsafe { init_module(path, init, api) }?;
    Ok((loaded, def))
}

/// Calls a module's entry point and validates what it returns. `label` names the module in
/// errors (its file, or `<static>/name`).
///
/// # Safety
/// `init` must be an `ackee_module_init` function whose code and data stay loaded for as
/// long as the returned definition is used.
pub(crate) unsafe fn init_module(
    label: &Path,
    init: AckeeModuleInitFn,
    api: &'static AckeeApi,
) -> Result<ModuleDef, ScriptError> {
    // SAFETY: calling the module's documented entry point with a valid, 'static API table.
    let desc = unsafe { init(api) };
    if desc.is_null() {
        return Err(ScriptError::InitFailed {
            path: label.to_owned(),
        });
    }
    // SAFETY: a non-null description stays valid while the module is loaded (caller
    // contract), and is at least as large as the layout of its ABI version.
    let desc = unsafe { read_desc(desc) };
    // SAFETY: as above.
    unsafe { parse_desc(label, &desc) }
}

/// Copies a module description, reading the `ext` field only from modules new enough to
/// have it (older modules' descriptions end before it).
///
/// # Safety
/// `desc` must point to a valid description of the ABI version it reports.
unsafe fn read_desc(desc: *const AckeeModuleDesc) -> AckeeModuleDesc {
    // SAFETY: every ABI version starts with `abi_major` and `abi_minor`.
    let minor = unsafe { std::ptr::addr_of!((*desc).abi_minor).read_unaligned() };
    if minor >= ACKEE_MODULE_EXT_MINOR {
        // SAFETY: descriptions of 1.3 and later have the full layout.
        return unsafe { desc.read_unaligned() };
    }
    let mut out = std::mem::MaybeUninit::<AckeeModuleDesc>::zeroed();
    // SAFETY: older descriptions are `ACKEE_MODULE_DESC_V1_SIZE` bytes, a prefix of the
    // current layout; the zeroed `ext` means "none".
    unsafe {
        std::ptr::copy_nonoverlapping(
            desc.cast::<u8>(),
            out.as_mut_ptr().cast::<u8>(),
            std::mem::offset_of!(AckeeModuleDesc, ext),
        );
        out.assume_init()
    }
}

/// Reads a module's extension struct (zeros past its `struct_size`), or `None`.
///
/// # Safety
/// `ext` must be null or valid as documented for [`AckeeModuleExt`].
unsafe fn read_module_ext(ext: *const AckeeModuleExt) -> Option<AckeeModuleExt> {
    if ext.is_null() {
        return None;
    }
    // SAFETY: caller contract; `struct_size` tells how much of the struct exists.
    let size = unsafe { std::ptr::addr_of!((*ext).struct_size).read_unaligned() } as usize;
    // SAFETY: the module's struct is `size` bytes; the rest reads as zero (null, empty).
    Some(unsafe { read_prefix::<AckeeModuleExt>(ext.cast(), size) })
}

/// Reads the extension entries of a module, one per component (zeros if absent).
///
/// # Safety
/// The tables in `ext` must be valid as documented for [`AckeeModuleExt`].
unsafe fn read_component_exts(
    ext: Option<&AckeeModuleExt>,
    component_count: usize,
    abi_minor: u32,
) -> Result<Vec<AckeeComponentExt>, String> {
    // SAFETY: all-zero bytes are a valid extension entry (no callbacks, empty tables).
    let empty: AckeeComponentExt = unsafe { std::mem::zeroed() };
    let mut out = vec![empty; component_count];
    let Some(ext) = ext else {
        return Ok(out);
    };
    let (entry_size, table) = (ext.component_ext_size as usize, ext.component_ext);
    if table.is_null() {
        return Ok(out);
    }
    if entry_size == 0 {
        return Err("extension table has a zero entry size".into());
    }
    for (index, entry) in out.iter_mut().enumerate() {
        // SAFETY: the table has `component_count` entries of `entry_size` bytes, each read
        // up to what both sides know.
        *entry = unsafe { read_prefix(table.cast::<u8>().add(index * entry_size), entry_size) };
        // A module built before 1.9 has no `flags`: `read_prefix` leaves the zeroed default,
        // and this makes that explicit rather than relying on the size it declared.
        if abi_minor < ACKEE_COMPONENT_FLAGS_MINOR {
            entry.flags = 0;
        }
        // Nor does one built before 1.49 have requirements: its entries end at 88 bytes, the
        // last four padding where `requirement_count` is now, so they are not read at all.
        let reaches = std::mem::offset_of!(AckeeComponentExt, requirements)
            + size_of::<*const AckeeRequirementInfo>();
        if abi_minor < ACKEE_REQUIREMENTS_MINOR || entry_size < reaches {
            entry.requirement_count = 0;
            entry.requirement_size = 0;
            entry.requirements = std::ptr::null();
        }
    }
    Ok(out)
}

fn shadow_copy(path: &Path) -> Result<PathBuf, ScriptError> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join("ackee-modules");
    std::fs::create_dir_all(&dir).map_err(|source| ScriptError::Io {
        path: dir.clone(),
        source,
    })?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("module");
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let unique = format!(
        "{stem}-{}-{}{extension}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let shadow = dir.join(unique);
    std::fs::copy(path, &shadow).map_err(|source| ScriptError::Io {
        path: path.to_owned(),
        source,
    })?;
    if cfg!(target_os = "macos")
        && let Err(message) = sign_ad_hoc(&shadow)
    {
        let _ = std::fs::remove_file(&shadow);
        return Err(ScriptError::LoadFailed {
            path: path.to_owned(),
            message,
        });
    }
    Ok(shadow)
}

/// Signs a shadow copy ad hoc (`codesign -s - -f`), as Apple silicon needs before it maps
/// a library's code.
///
/// The linker signs what it writes, but a rebuild writes over the same file while a player
/// still has an older copy loaded, and the copy can carry a signature its bytes no longer
/// match; macOS then kills the process at `dlopen` with no error to report. Signing the copy
/// again makes every load valid, and a library that cannot be signed is refused with the
/// reason `codesign` gives rather than taking the player down.
fn sign_ad_hoc(library: &Path) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/codesign")
        .args(["--sign", "-", "--force"])
        .arg(library)
        .output()
        .map_err(|error| format!("could not run codesign to sign the copy: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "codesign could not sign the copy: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// # Safety
/// Every pointer in `desc` must be null or valid as documented in `ackee_script_api`.
unsafe fn parse_desc(path: &Path, desc: &AckeeModuleDesc) -> Result<ModuleDef, ScriptError> {
    let invalid = |reason: String| ScriptError::InvalidModule {
        path: path.to_owned(),
        reason,
    };

    if desc.abi_major != ACKEE_API_VERSION_MAJOR || desc.abi_minor > ACKEE_API_VERSION_MINOR {
        return Err(ScriptError::IncompatibleAbi {
            path: path.to_owned(),
            module: (desc.abi_major, desc.abi_minor),
            host: (ACKEE_API_VERSION_MAJOR, ACKEE_API_VERSION_MINOR),
        });
    }
    // SAFETY: forwarded from the caller.
    let name = unsafe { c_string(desc.name) }
        .ok_or_else(|| invalid("module name is missing or not UTF-8".into()))?;
    if !is_identifier(&name) {
        return Err(invalid(format!(
            "module name `{name}` must use only letters, digits and `_`"
        )));
    }
    // SAFETY: forwarded from the caller.
    let toolchain = unsafe { c_string(desc.toolchain) }.unwrap_or_else(|| "unknown".into());

    let language = match desc.language {
        ACKEE_LANGUAGE_CPP => Language::Cpp,
        ACKEE_LANGUAGE_RUST => Language::Rust,
        other => return Err(invalid(format!("unknown language id {other}"))),
    };
    match language {
        Language::Cpp if desc.language_version < MIN_CPLUSPLUS => {
            return Err(ScriptError::LanguageTooOld {
                path: path.to_owned(),
                found: format!("__cplusplus = {}", desc.language_version),
                required: "C++20".into(),
            });
        }
        Language::Rust if desc.language_version < MIN_RUST_EDITION => {
            return Err(ScriptError::LanguageTooOld {
                path: path.to_owned(),
                found: format!("Rust edition {}", desc.language_version),
                required: "Rust edition 2024".into(),
            });
        }
        Language::Rust => match parse_rustc_version(&toolchain) {
            Some(version) if version >= MIN_RUSTC => {}
            _ => {
                return Err(ScriptError::LanguageTooOld {
                    path: path.to_owned(),
                    found: format!("toolchain `{toolchain}`"),
                    required: format!("rustc {}.{}", MIN_RUSTC.0, MIN_RUSTC.1),
                });
            }
        },
        Language::Cpp | Language::Graph => {}
    }

    if desc.component_count > 0 && desc.components.is_null() {
        return Err(invalid("component list is null".into()));
    }
    let raw_components = if desc.component_count == 0 {
        &[][..]
    } else {
        // SAFETY: non-null and valid for `component_count` entries (caller contract).
        unsafe { std::slice::from_raw_parts(desc.components, desc.component_count as usize) }
    };

    let ext = if desc.abi_minor >= ACKEE_MODULE_EXT_MINOR {
        // SAFETY: forwarded from the caller.
        unsafe { read_module_ext(desc.ext) }
    } else {
        None
    };
    // SAFETY: forwarded from the caller.
    let exts = unsafe { read_component_exts(ext.as_ref(), raw_components.len(), desc.abi_minor) }
        .map_err(invalid)?;
    let mut types = match &ext {
        // SAFETY: forwarded from the caller.
        Some(ext) => unsafe { ModuleTypes::read(ext) }.map_err(invalid)?,
        None => ModuleTypes::empty(),
    };

    let mut components: Vec<ComponentDef> = Vec::with_capacity(raw_components.len());
    for (raw, ext) in raw_components.iter().zip(exts) {
        // SAFETY: forwarded from the caller.
        let component = unsafe { parse_component(raw, &ext, &mut types) }.map_err(invalid)?;
        if components.iter().any(|c| c.name == component.name) {
            return Err(invalid(format!(
                "component `{}` is declared twice",
                component.name
            )));
        }
        components.push(ComponentDef {
            abi_minor: desc.abi_minor,
            ..component
        });
    }
    // Components run in registration order. Declaration order isn't stable across builds
    // (C++ components register from static initializers, which run in link order, and a
    // statically linked module links in another order), so register them by name.
    components.sort_by(|a, b| a.name.cmp(&b.name));
    // ABI 1.52's tables, read only from a module that knows them and whose extension struct
    // reaches past them.
    let reaches_1_52 = ext.as_ref().is_some_and(|ext| {
        desc.abi_minor >= ACKEE_DATA_SYSTEMS_MINOR
            && ext.struct_size as usize >= size_of::<AckeeModuleExt>()
    });
    let (data, resources, systems) = match (&ext, reaches_1_52) {
        (Some(ext), true) => {
            // SAFETY: forwarded from the caller.
            let data = unsafe {
                crate::data::read_table(
                    ext.data,
                    ext.data_count,
                    ext.data_info_size,
                    &mut types,
                    "data component",
                )
            }
            .map_err(invalid)?;
            // SAFETY: forwarded from the caller.
            let resources = unsafe {
                crate::data::read_table(
                    ext.resources,
                    ext.resource_count,
                    ext.resource_info_size,
                    &mut types,
                    "resource",
                )
            }
            .map_err(invalid)?;
            // SAFETY: forwarded from the caller.
            let systems = unsafe {
                crate::systems::read_systems(ext.systems, ext.system_count, ext.system_info_size)
            }
            .map_err(invalid)?;
            for d in &data {
                if components.iter().any(|c| c.name == d.name)
                    || resources.iter().any(|r| r.name == d.name)
                {
                    return Err(invalid(format!(
                        "`{}` is declared as a data component and as something else",
                        d.name
                    )));
                }
            }
            (data, resources, systems)
        }
        _ => (Vec::new(), Vec::new(), Vec::new()),
    };
    let tests = match (&ext, desc.abi_minor >= ACKEE_STOREFRONT_MINOR) {
        // SAFETY: forwarded from the caller.
        (Some(ext), true) => unsafe { read_tests(ext, &name, &components) }.map_err(invalid)?,
        _ => Vec::new(),
    };

    Ok(ModuleDef {
        info: ModuleInfo {
            name,
            language,
            language_version: desc.language_version,
            toolchain,
            component_types: components.iter().map(|c| c.name.clone()).collect(),
            tests,
        },
        components,
        data,
        resources,
        systems,
        abi_minor: desc.abi_minor,
    })
}

/// The tests a module's extension lists, each run by one of its components.
///
/// # Safety
/// The test table in `ext` must be valid as documented for [`AckeeTestInfo`].
unsafe fn read_tests(
    ext: &AckeeModuleExt,
    module: &str,
    components: &[ComponentDef],
) -> Result<Vec<ModuleTest>, String> {
    // SAFETY: forwarded.
    let infos =
        unsafe { crate::types::table(ext.tests, ext.test_count, ext.test_info_size as usize) }?;
    let mut tests = Vec::with_capacity(infos.len());
    for info in infos {
        // SAFETY: forwarded; each string is null or NUL-terminated.
        let (name, component, scene, replay) = unsafe {
            (
                crate::types::c_string(info.name),
                crate::types::c_string(info.component),
                crate::types::c_string(info.scene),
                crate::types::c_string(info.replay),
            )
        };
        let name = name
            .filter(|n| is_identifier(n))
            .ok_or("a test has no valid name")?;
        let component = component.ok_or_else(|| format!("test `{name}` names no component"))?;
        if !components.iter().any(|c| c.name == component) {
            return Err(format!(
                "test `{name}` runs `{component}`, which the module does not have"
            ));
        }
        let scene = scene
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("test `{name}` names no scene"))?;
        if info.frames == 0 {
            return Err(format!("test `{name}` runs no frames"));
        }
        if tests.iter().any(|t: &ModuleTest| t.name == name) {
            return Err(format!("test `{name}` is declared twice"));
        }
        tests.push(ModuleTest {
            name,
            component: format!("{module}.{component}"),
            scene,
            replay: replay.filter(|r| !r.is_empty()),
            frames: info.frames,
        });
    }
    tests.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tests)
}

/// # Safety
/// Pointers in `raw` and `ext` must be null or valid as documented.
unsafe fn parse_component(
    raw: &AckeeComponentInfo,
    ext: &AckeeComponentExt,
    types: &mut ModuleTypes,
) -> Result<ComponentDef, String> {
    // SAFETY: forwarded from the caller.
    let name = unsafe { c_string(raw.name) }.ok_or("component name is missing or not UTF-8")?;
    if !is_identifier(&name) {
        return Err(format!(
            "component name `{name}` must use only letters, digits and `_`"
        ));
    }
    let size = usize::try_from(raw.size).map_err(|_| format!("`{name}` is too large"))?;
    let align =
        usize::try_from(raw.align).map_err(|_| format!("`{name}` has an invalid alignment"))?;
    let layout = Layout::from_size_align(size, align)
        .map_err(|_| format!("`{name}` has an invalid layout (size {size}, align {align})"))?;
    let (Some(construct), Some(destruct)) = (raw.construct, raw.destruct) else {
        return Err(format!(
            "`{name}` must provide construct and destruct functions"
        ));
    };

    // SAFETY: forwarded from the caller.
    let fields = unsafe {
        types.fields(
            raw.fields,
            raw.field_count,
            ext.field_ext,
            ext.field_ext_size,
        )
    }
    .map_err(|e| format!("`{name}`: {e}"))?;
    ackee_reflect::validate_fields(&fields, size).map_err(|e| format!("`{name}`: {e}"))?;
    // SAFETY: forwarded from the caller.
    let functions =
        unsafe { types.functions(ext.functions, ext.function_count, ext.function_size) }
            .map_err(|e| format!("`{name}`: {e}"))?;
    // SAFETY: forwarded from the caller.
    let events = unsafe { types.events(ext.events, ext.event_count, ext.event_size) }
        .map_err(|e| format!("`{name}`: {e}"))?;
    // SAFETY: forwarded from the caller.
    let requires = unsafe { requirements(ext) }.map_err(|e| format!("`{name}`: {e}"))?;

    Ok(ComponentDef {
        name,
        layout,
        fields,
        functions,
        events,
        vtable: ScriptVTable {
            construct,
            destruct,
            on_begin_play: raw.on_begin_play,
            on_tick: raw.on_tick,
            on_end_play: raw.on_end_play,
            on_fixed_tick: ext.on_fixed_tick,
            on_rep_notify: ext.on_rep_notify,
            on_client_connected: ext.on_client_connected,
            on_client_disconnected: ext.on_client_disconnected,
        },
        graph: None,
        parallel: ext.flags & ACKEE_COMPONENT_PARALLEL != 0,
        requires,
        abi_minor: ACKEE_API_VERSION_MINOR,
    })
}

/// The names of the components a component requires (ABI 1.49), each entry read up to the
/// size the module built it with.
///
/// # Safety
/// `ext.requirements` must be null or point to `requirement_count` entries of
/// `requirement_size` bytes, whose names are valid for their lengths.
unsafe fn requirements(ext: &AckeeComponentExt) -> Result<Vec<String>, String> {
    if ext.requirement_count == 0 || ext.requirements.is_null() {
        return Ok(Vec::new());
    }
    let size = ext.requirement_size as usize;
    if size == 0 {
        return Err("the requirement table has a zero entry size".into());
    }
    (0..ext.requirement_count as usize)
        .map(|index| {
            // SAFETY: caller contract; each entry is read up to what both sides know.
            let info: AckeeRequirementInfo =
                unsafe { read_prefix(ext.requirements.cast::<u8>().add(index * size), size) };
            let name = info.required;
            if name.data.is_null() || name.length == 0 {
                return Err(format!("requirement {index} has no name"));
            }
            // SAFETY: caller contract.
            let bytes = unsafe { std::slice::from_raw_parts(name.data.cast::<u8>(), name.length) };
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| format!("requirement {index}'s name is not UTF-8"))
        })
        .collect()
}

fn is_identifier(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Parses `"rustc 1.98.1 (...)"` into `(1, 98)`.
fn parse_rustc_version(toolchain: &str) -> Option<(u32, u32)> {
    let version = toolchain
        .strip_prefix("rustc ")?
        .split_whitespace()
        .next()?;
    let mut parts = version.split(['.', '-']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn tick(
        _: *mut std::ffi::c_void,
        _: *const AckeeContext,
        _: f32,
    ) -> AckeeStatus {
        ACKEE_OK
    }

    unsafe extern "C" fn client(
        _: *mut std::ffi::c_void,
        _: *const AckeeContext,
        _: u32,
    ) -> AckeeStatus {
        ACKEE_OK
    }

    fn desc(minor: u32, ext: *const AckeeModuleExt) -> AckeeModuleDesc {
        AckeeModuleDesc {
            abi_major: 1,
            abi_minor: minor,
            name: std::ptr::null(),
            language: 0,
            language_version: 0,
            toolchain: std::ptr::null(),
            components: std::ptr::null(),
            component_count: 0,
            ext,
        }
    }

    /// A library rebuilt over its old file keeps a signature its bytes no longer match; its
    /// shadow copy is signed again, so `dlopen` on Apple silicon maps it.
    #[cfg(target_os = "macos")]
    #[test]
    fn shadow_copies_are_signed_again_on_macos() {
        let verify = |path: &Path| {
            std::process::Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(path)
                .output()
                .expect("codesign runs")
                .status
                .success()
        };
        let dir = std::env::temp_dir().join(format!("ackee-sign-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Any signed Mach-O will do: this test's own executable, with bytes written over its
        // code after it was signed, as an incremental link does.
        let stale = dir.join("libstale.dylib");
        let mut bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        std::fs::write(&stale, &bytes).unwrap();
        assert!(
            !verify(&stale),
            "the stale copy's signature no longer matches"
        );

        let shadow = shadow_copy(&stale).expect("the copy is made and signed");
        assert!(verify(&shadow), "the shadow copy carries a valid signature");
        let _ = std::fs::remove_file(&shadow);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn descriptions_before_1_3_have_no_extension() {
        let bogus = std::ptr::dangling::<AckeeModuleExt>();
        // SAFETY: the description is a full, valid struct.
        let old = unsafe { read_desc(&desc(2, bogus)) };
        assert!(old.ext.is_null(), "ext is not read from a 1.2 description");
        // SAFETY: as above.
        let new = unsafe { read_desc(&desc(3, bogus)) };
        assert_eq!(new.ext, bogus);
    }

    #[test]
    fn extension_tables_are_read_by_their_own_sizes() {
        // SAFETY: zeroed extension structs are valid (no callbacks, empty tables).
        let (zeroed, zeroed_module): (AckeeComponentExt, AckeeModuleExt) =
            unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
        let entries = [
            AckeeComponentExt {
                on_fixed_tick: Some(tick),
                function_count: 7,
                on_client_connected: Some(client),
                ..zeroed
            },
            zeroed,
        ];
        let ext = AckeeModuleExt {
            struct_size: size_of::<AckeeModuleExt>() as u32,
            component_ext_size: size_of::<AckeeComponentExt>() as u32,
            component_ext: entries.as_ptr(),
            ..zeroed_module
        };
        // SAFETY: valid tables for two components.
        let read = unsafe { read_component_exts(Some(&ext), 2, ACKEE_API_VERSION_MINOR) }.unwrap();
        assert!(read[0].on_fixed_tick.is_some());
        assert_eq!(read[0].function_count, 7);
        assert!(read[0].on_client_connected.is_some());
        assert!(read[1].on_fixed_tick.is_none());

        // A 1.3 module's entries end after `on_fixed_tick`: the 1.4 fields read as zero.
        let v13 = AckeeModuleExt {
            component_ext_size: size_of::<usize>() as u32,
            ..ext
        };
        // SAFETY: the entries are larger than the size claimed.
        let read = unsafe { read_component_exts(Some(&v13), 1, ACKEE_API_VERSION_MINOR) }.unwrap();
        assert!(read[0].on_fixed_tick.is_some());
        assert_eq!(read[0].function_count, 0, "not read past the recorded size");

        // A 1.4–1.6 module's entries end before the 1.7 callbacks.
        let v16 = AckeeModuleExt {
            component_ext_size: std::mem::offset_of!(AckeeComponentExt, on_rep_notify) as u32,
            ..ext
        };
        // SAFETY: the entries are larger than the size claimed.
        let read = unsafe { read_component_exts(Some(&v16), 1, ACKEE_API_VERSION_MINOR) }.unwrap();
        assert_eq!(read[0].function_count, 7);
        assert!(read[0].on_client_connected.is_none() && read[0].on_rep_notify.is_none());

        // An extension struct too small for the table: defaults.
        let short = AckeeModuleExt {
            struct_size: 4,
            ..ext
        };
        // SAFETY: `short` is a full struct; only its first 4 bytes are read.
        let short = unsafe { read_module_ext(&short) }.unwrap();
        assert!(short.component_ext.is_null());
        // SAFETY: as above.
        let read =
            unsafe { read_component_exts(Some(&short), 2, ACKEE_API_VERSION_MINOR) }.unwrap();
        assert!(read.iter().all(|e| e.on_fixed_tick.is_none()));
        // SAFETY: null means no extension.
        assert!(unsafe { read_module_ext(std::ptr::null()) }.is_none());
    }

    #[test]
    fn rustc_versions() {
        assert_eq!(
            parse_rustc_version("rustc 1.98.1 (48a229cea 2026-09-01)"),
            Some((1, 98))
        );
        assert_eq!(parse_rustc_version("rustc 1.87.0-nightly"), Some((1, 87)));
        assert_eq!(parse_rustc_version("gcc 14"), None);
        assert!(parse_rustc_version("rustc 1.86.0").unwrap() < MIN_RUSTC);
    }

    #[test]
    fn cpp_labels() {
        let info = |v| ModuleInfo {
            name: "m".into(),
            language: Language::Cpp,
            language_version: v,
            toolchain: String::new(),
            component_types: vec![],
            tests: vec![],
        };
        assert_eq!(info(202002).language_label(), "C++20");
        assert_eq!(info(202302).language_label(), "C++23");
        assert_eq!(info(202400).language_label(), "C++26");
    }
}

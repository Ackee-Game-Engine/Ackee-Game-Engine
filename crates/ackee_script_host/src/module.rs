//! Loading a module library and validating its description.

use std::alloc::Layout;
use std::ffi::{CStr, c_char};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ackee_reflect::{FieldDesc, PropertyType};
use ackee_script_api::*;
use libloading::Library;

use crate::error::ScriptError;
use crate::slot::ScriptVTable;

/// Minimum supported language versions (see docs/ARCHITECTURE.md).
const MIN_CPLUSPLUS: u32 = 202002;
const MIN_RUST_EDITION: u32 = 2024;
const MIN_RUSTC: (u32, u32) = (1, 87);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Cpp,
    Rust,
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cpp => "C++",
            Self::Rust => "Rust",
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
}

impl ModuleInfo {
    /// Human-readable language standard, e.g. `C++23` or `Rust 2024`.
    pub fn language_label(&self) -> String {
        match self.language {
            Language::Cpp => format!("C++{}", cpp_standard_name(self.language_version)),
            Language::Rust => format!("Rust {}", self.language_version),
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
    pub(crate) vtable: ScriptVTable,
}

pub(crate) struct ModuleDef {
    pub(crate) info: ModuleInfo,
    pub(crate) components: Vec<ComponentDef>,
}

/// A loaded shadow copy of a module library.
pub(crate) struct LoadedLibrary {
    library: Option<Library>,
    shadow_path: PathBuf,
}

impl LoadedLibrary {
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
    // SAFETY: calling the module's documented entry point with a valid, 'static API table.
    let desc = unsafe { init(api) };
    if desc.is_null() {
        return Err(ScriptError::InitFailed {
            path: path.to_owned(),
        });
    }
    // SAFETY: a non-null description stays valid while the library is loaded.
    let def = unsafe { parse_desc(path, &*desc) }?;
    Ok((loaded, def))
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
    Ok(shadow)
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
        Language::Cpp => {}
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

    let mut components: Vec<ComponentDef> = Vec::with_capacity(raw_components.len());
    for raw in raw_components {
        // SAFETY: forwarded from the caller.
        let component = unsafe { parse_component(raw) }.map_err(invalid)?;
        if components.iter().any(|c| c.name == component.name) {
            return Err(invalid(format!(
                "component `{}` is declared twice",
                component.name
            )));
        }
        components.push(component);
    }

    Ok(ModuleDef {
        info: ModuleInfo {
            name,
            language,
            language_version: desc.language_version,
            toolchain,
            component_types: components.iter().map(|c| c.name.clone()).collect(),
        },
        components,
    })
}

/// # Safety
/// Pointers in `raw` must be null or valid as documented.
unsafe fn parse_component(raw: &AckeeComponentInfo) -> Result<ComponentDef, String> {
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

    if raw.field_count > 0 && raw.fields.is_null() {
        return Err(format!("`{name}` has a null field list"));
    }
    let raw_fields = if raw.field_count == 0 {
        &[][..]
    } else {
        // SAFETY: non-null and valid for `field_count` entries (caller contract).
        unsafe { std::slice::from_raw_parts(raw.fields, raw.field_count as usize) }
    };
    let mut fields = Vec::with_capacity(raw_fields.len());
    for field in raw_fields {
        // SAFETY: forwarded from the caller.
        let field_name = unsafe { c_string(field.name) }
            .ok_or_else(|| format!("`{name}` has an unnamed property"))?;
        let ty = PropertyType::from_raw(field.type_).ok_or_else(|| {
            format!(
                "property `{name}.{field_name}` has unknown type id {}",
                field.type_
            )
        })?;
        fields.push(FieldDesc {
            name: field_name,
            ty,
            offset: field.offset as usize,
        });
    }
    ackee_reflect::validate_fields(&fields, size).map_err(|e| format!("`{name}`: {e}"))?;

    Ok(ComponentDef {
        name,
        layout,
        fields,
        vtable: ScriptVTable {
            construct,
            destruct,
            on_begin_play: raw.on_begin_play,
            on_tick: raw.on_tick,
            on_end_play: raw.on_end_play,
        },
    })
}

/// # Safety
/// `ptr` must be null or a valid NUL-terminated string.
unsafe fn c_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller contract.
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().ok()?;
    (!s.is_empty()).then(|| s.to_owned())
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
        };
        assert_eq!(info(202002).language_label(), "C++20");
        assert_eq!(info(202302).language_label(), "C++23");
        assert_eq!(info(202400).language_label(), "C++26");
    }
}

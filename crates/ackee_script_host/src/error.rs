use std::fmt;
use std::path::PathBuf;

use ackee_reflect::PropertyType;

#[derive(Debug)]
pub enum ScriptError {
    ModuleNotFound(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    LoadFailed {
        path: PathBuf,
        message: String,
    },
    MissingEntryPoint {
        path: PathBuf,
    },
    /// `ackee_module_init` returned null.
    InitFailed {
        path: PathBuf,
    },
    InvalidModule {
        path: PathBuf,
        reason: String,
    },
    IncompatibleAbi {
        path: PathBuf,
        module: (u32, u32),
        host: (u32, u32),
    },
    /// The module was built with a language standard or toolchain older than Ackee supports.
    LanguageTooOld {
        path: PathBuf,
        found: String,
        required: String,
    },
    AlreadyLoaded {
        path: PathBuf,
        module: String,
    },
    DuplicateModuleName {
        name: String,
        other_path: PathBuf,
    },
    ModuleRenamed {
        old: String,
        new: String,
    },
    DuplicateType(String),
    UnknownType(String),
    AmbiguousType {
        name: String,
        candidates: Vec<String>,
    },
    ConstructFailed(String),
    UnknownProperty {
        type_name: String,
        property: String,
    },
    PropertyType {
        property: String,
        expected: PropertyType,
        got: PropertyType,
    },
    Ecs(ackee_ecs::EcsError),
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ModuleNotFound(path) => write!(f, "module `{}` does not exist", path.display()),
            Self::Io { path, source } => write!(f, "I/O error for `{}`: {source}", path.display()),
            Self::LoadFailed { path, message } => {
                write!(f, "failed to load `{}`: {message}", path.display())
            }
            Self::MissingEntryPoint { path } => {
                write!(
                    f,
                    "`{}` does not export `ackee_module_init`; is it an Ackee module?",
                    path.display()
                )
            }
            Self::InitFailed { path } => {
                write!(f, "`ackee_module_init` in `{}` failed", path.display())
            }
            Self::InvalidModule { path, reason } => {
                write!(f, "invalid module `{}`: {reason}", path.display())
            }
            Self::IncompatibleAbi { path, module, host } => write!(
                f,
                "module `{}` targets Ackee ABI {}.{}, but this engine provides {}.{}",
                path.display(),
                module.0,
                module.1,
                host.0,
                host.1
            ),
            Self::LanguageTooOld {
                path,
                found,
                required,
            } => write!(
                f,
                "module `{}` was built with {found}; Ackee requires {required} or newer",
                path.display()
            ),
            Self::AlreadyLoaded { path, module } => {
                write!(
                    f,
                    "`{}` is already loaded as module `{module}`",
                    path.display()
                )
            }
            Self::DuplicateModuleName { name, other_path } => {
                write!(
                    f,
                    "a module named `{name}` is already loaded from `{}`",
                    other_path.display()
                )
            }
            Self::ModuleRenamed { old, new } => {
                write!(
                    f,
                    "reloaded module renamed itself from `{old}` to `{new}`; restart to load it"
                )
            }
            Self::DuplicateType(name) => write!(f, "component type `{name}` is already registered"),
            Self::UnknownType(name) => write!(f, "no loaded component type named `{name}`"),
            Self::AmbiguousType { name, candidates } => {
                write!(
                    f,
                    "component name `{name}` is ambiguous; use one of: {}",
                    candidates.join(", ")
                )
            }
            Self::ConstructFailed(name) => write!(f, "constructor of `{name}` failed"),
            Self::UnknownProperty {
                type_name,
                property,
            } => {
                write!(
                    f,
                    "`{type_name}` has no property `{property}` (or the entity lacks the component)"
                )
            }
            Self::PropertyType {
                property,
                expected,
                got,
            } => {
                write!(
                    f,
                    "property `{property}` has type {expected:?}, not {got:?}"
                )
            }
            Self::Ecs(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ScriptError {}

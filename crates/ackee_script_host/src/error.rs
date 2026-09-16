use std::fmt;
use std::path::PathBuf;

#[derive(Debug)]
pub enum ScriptError {
    ModuleNotFound(PathBuf),
    /// Statically linked modules can't be reloaded or unloaded.
    StaticModule(String),
    /// This build has no dynamic loading: the web player links its modules in.
    DynamicModulesUnsupported {
        path: PathBuf,
    },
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
    /// A value that doesn't fit a property's type.
    PropertyValue {
        property: String,
        message: String,
    },
    UnknownFunction {
        type_name: String,
        function: String,
    },
    MissingComponent {
        entity: ackee_ecs::Entity,
        type_name: String,
    },
    InvalidArguments(String),
    /// The function router refused the call (an RPC called on the wrong side, or on an
    /// entity the caller does not own).
    CallDenied {
        function: String,
        reason: String,
    },
    /// A graph asset of a graph module doesn't load or compile.
    GraphInvalid {
        path: PathBuf,
        messages: Vec<String>,
    },
    /// The function reported an error (an exception or panic in module code, or a result
    /// of the wrong type).
    FunctionFailed {
        function: String,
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
            Self::StaticModule(name) => write!(
                f,
                "`{name}` is linked into the executable and can't be reloaded"
            ),
            Self::DynamicModulesUnsupported { path } => write!(
                f,
                "cannot load `{}`: this build links its gameplay modules in (the web has no \
                 dynamic loading); build the module into the player instead",
                path.display()
            ),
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
            Self::PropertyValue { property, message } => {
                write!(f, "cannot set property `{property}`: {message}")
            }
            Self::UnknownFunction {
                type_name,
                function,
            } => write!(f, "`{type_name}` has no function `{function}`"),
            Self::MissingComponent { entity, type_name } => {
                write!(f, "entity {entity:?} has no `{type_name}`")
            }
            Self::InvalidArguments(message) => f.write_str(message),
            Self::FunctionFailed { function } => write!(f, "function `{function}` failed"),
            Self::CallDenied { function, reason } => {
                write!(f, "call to `{function}` refused: {reason}")
            }
            Self::GraphInvalid { path, messages } => {
                write!(f, "graph `{}` doesn't compile", path.display())?;
                for message in messages {
                    write!(f, "\n  {message}")?;
                }
                Ok(())
            }
            Self::Ecs(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ScriptError {}

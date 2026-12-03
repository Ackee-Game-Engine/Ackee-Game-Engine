//! `code.*` and `api.reference`: the project's own source tree, building it, hot-reloading
//! it, and what gameplay code can reach.
//!
//! Only the project's source files are in reach — not its assets, not its build outputs —
//! and every path is checked the same way the rest of the server's are.

use std::path::Path;

use ackee_editor_core::build::{BuildEvent, BuildJob, ackee_executable};
use ackee_engine::script_host::ScriptHost;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, PromptDesc, ResourceDesc, ToolDesc};
use crate::diagnostics;
use crate::progress::CallCtx;
use crate::scaffold::{self, Spec};
use crate::session::{Session, Shared};
use crate::tools::{compact, maybe, page};
use crate::toolset::{PromptMessage, ResourceContents, ToolError, ToolOutput, ToolSet};
use crate::value;

/// Extensions the source tree holds.
const SOURCE: &[&str] = &[
    "rs", "cpp", "cc", "cxx", "hpp", "hxx", "h", "toml", "txt", "cmake", "ron", "md",
];

/// Directories that are output, not source.
const IGNORED: &[&str] = &[
    "target",
    "build",
    "build-static",
    "build-release",
    "dist",
    ".git",
    ".ackee",
    "node_modules",
];

/// How long a build may run before the tool gives up on it.
const BUILD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20 * 60);

const FIELD: &[Param] = &[
    Param::required("name", ParamType::Text, "Its name"),
    Param::required("type", ParamType::Text, "Its type, such as `f32` or `Vec3`"),
    Param::optional("default", ParamType::Any, "What it starts at"),
    Param::optional("doc", ParamType::Text, "One line about it"),
];

const PARAM_LIST: ParamType = ParamType::Array(&ParamType::Object(FIELD));

const FUNCTION: &[Param] = &[
    Param::required("name", ParamType::Text, "Its name"),
    Param::optional("params", PARAM_LIST, "What it takes"),
    Param::optional(
        "returns",
        ParamType::Text,
        "What it gives back, if anything",
    ),
    Param::optional("doc", ParamType::Text, "One line about it"),
];

const EVENT: &[Param] = &[
    Param::required("name", ParamType::Text, "Its name"),
    Param::optional("params", PARAM_LIST, "What it carries"),
    Param::optional("doc", ParamType::Text, "One line about it"),
];

const LANGUAGES: &[&str] = &["rust", "cpp", "graph"];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "code.scaffold_component",
        title: "Scaffold a component",
        summary: "Writes a gameplay component and registers it with the module.",
        details: "The component is written in the project's language unless `language` says \
                  otherwise: a Rust file added to `src/` and to `ackee::module!`, a C++ file \
                  added to `src/` and to `CMakeLists.txt`, or a graph asset in the project's \
                  graph directory. Its properties, functions and events are the same in all \
                  three, so the parity rules hold.",
        permission: Permission::Code,
        params: &[
            Param::required("name", ParamType::Text, "The component's type name"),
            Param::optional("doc", ParamType::Text, "What the component is for"),
            Param::optional(
                "properties",
                PARAM_LIST,
                "The reflected properties, each with a name, a type and a default",
            ),
            Param::optional(
                "functions",
                ParamType::Array(&ParamType::Object(FUNCTION)),
                "Functions graphs and other components may call",
            ),
            Param::optional(
                "events",
                ParamType::Array(&ParamType::Object(EVENT)),
                "Events the component emits",
            ),
            Param::optional(
                "language",
                ParamType::Enum(LANGUAGES),
                "Write it in this language instead of the project's",
            ),
        ],
        result: "the file written, the language, and what it was registered in. Build it \
                 with `code.build`.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "code.list",
        title: "List source files",
        summary: "Lists the project's source files, leaving out assets and build output.",
        details: "",
        permission: Permission::Code,
        params: &[
            Param::optional("path", ParamType::Path, "A directory inside the project"),
            Param::optional("offset", ParamType::COUNT, "Skip this many"),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "one entry per file with its path and size.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "code.read",
        title: "Read a source file",
        summary: "Returns a source file's text.",
        details: "",
        permission: Permission::Code,
        params: &[
            Param::required("path", ParamType::Path, "The file, inside the project"),
            Param::optional(
                "max_bytes",
                ParamType::COUNT,
                "Return at most this many bytes",
            ),
        ],
        result: "the file's text, its size and whether it was cut short.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "code.write",
        title: "Write a source file",
        summary: "Writes a source file, creating the directories it needs.",
        details: "Graph files are parsed before they are written; the other languages are \
                  checked by `code.build`.",
        permission: Permission::Code,
        params: &[
            Param::required("path", ParamType::Path, "The file, inside the project"),
            Param::required("text", ParamType::Text, "The whole file"),
        ],
        result: "the path written and its size.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "code.delete",
        title: "Delete a source file",
        summary: "Removes a source file from the project.",
        details: "Whatever registered it — `ackee::module!`, `CMakeLists.txt` — is left \
                  alone, so check it afterwards.",
        permission: Permission::Code,
        params: &[Param::required(
            "path",
            ParamType::Path,
            "The file, inside the project",
        )],
        result: "the path that was removed.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "code.build",
        title: "Build the module",
        summary: "Runs `ackee build` and reads the compiler's diagnostics.",
        details: "Streams the compiler's output as progress and can be cancelled. The \
                  diagnostics come back parsed into a file, a line, a severity and a \
                  message, whether they came from cargo and rustc, from MSVC, GCC or Clang, \
                  or from the graph compiler.",
        permission: Permission::Build,
        params: &[Param::optional(
            "output",
            ParamType::Bool,
            "Also return every line the build printed",
        )],
        result: "whether it succeeded, the diagnostics, how many errors and warnings, and \
                 the output when it was asked for.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "code.reload",
        title: "Hot-reload the module",
        summary: "Loads a rebuilt gameplay module into the open session.",
        details: "This is what the editor does after a build: instances keep their \
                  properties, types that are gone lose theirs, and new types appear.",
        permission: Permission::Build,
        params: &[],
        result: "one report per module that reloaded: how many instances migrated, how many \
                 properties were restored, and which types came and went.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "api.reference",
        title: "Gameplay API",
        summary: "What gameplay code can reach: every loaded component type, every \
                  engine function a graph can call, and the ABI calls only the Rust and C++ \
                  SDKs make (runtime meshes among them).",
        details: "Each component carries its language, its reflected properties with their \
                  types and metadata, its functions and its events — the same view the \
                  inspector and the graph editor work from. The book's \"Gameplay API\" \
                  chapter is at `ackee://docs/gameplay-api`.",
        permission: Permission::Read,
        params: &[
            Param::optional(
                "search",
                ParamType::Text,
                "Only entries whose name or category contains this",
            ),
            Param::optional(
                "what",
                ParamType::Enum(&["all", "components", "natives", "sdk"]),
                "Which part to return; all of them by default",
            ),
        ],
        result: "the component types and the engine functions, each with what it takes and \
                 what it gives back, and the SDK-only ABI calls with why a graph has no node \
                 for each (the SDK wrappers are in the `ackee://docs/gameplay-api` chapter).",
        read_only: true,
        long_running: false,
    },
];

const RESOURCES: &[ResourceDesc] = &[
    ResourceDesc {
        uri: "ackee://reflection/components",
        name: "components",
        title: "Component types",
        summary: "Every loaded component type with its properties, functions and events.",
        mime_type: "application/json",
    },
    ResourceDesc {
        uri: "ackee://reflection/natives",
        name: "natives",
        title: "Engine functions",
        summary: "The engine functions a graph can call.",
        mime_type: "application/json",
    },
];

const PROMPTS: &[PromptDesc] = &[
    PromptDesc {
        name: "add a gameplay component",
        title: "Add a gameplay component",
        summary: "How to write a component in this project and get it into the scene.",
        args: &[Param::optional(
            "what",
            ParamType::Text,
            "What the component should do",
        )],
    },
    PromptDesc {
        name: "write a graph",
        title: "Write a graph",
        summary: "How to write gameplay as a graph rather than as code.",
        args: &[Param::optional(
            "what",
            ParamType::Text,
            "What the graph should do",
        )],
    },
    PromptDesc {
        name: "port this component to the other language",
        title: "Port a component",
        summary: "The rules that keep a C++ and a Rust component behaving identically.",
        args: &[Param::optional(
            "component",
            ParamType::Text,
            "The component to port",
        )],
    },
];

/// The parity rules every ported component has to keep, from the samples.
const PARITY_RULES: &str = "\
The engine's parity test runs both languages with the same input and requires identical \
reports and screenshots, so the two versions have to compute the same floats in the same \
order:\n\
- Use the same sines and cosines in the same order; do not reassociate arithmetic.\n\
- Never rotate a vector by a quaternion in one language and by a matrix in the other.\n\
- Use the engine's own `looking_at` rather than building a rotation by hand.\n\
- Read inputs through the same actions and axes, and globals under the same names.\n\
- Keep property names, types and defaults identical: the scene file is shared.";

/// The `code.*` and `api.*` tools.
#[derive(Debug)]
pub struct CodeTools {
    session: Shared,
}

impl CodeTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for CodeTools {
    fn area(&self) -> &'static str {
        "code"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "code.build" => {
                // The build runs a child process, so the session is not held while it does.
                let (dir, _) = {
                    let session = self.session.borrow();
                    (session.root().to_path_buf(), ())
                };
                build(&dir, args, ctx)
            }
            _ => {
                let mut session = self.session.borrow_mut();
                let session = &mut session;
                match desc.name {
                    "code.scaffold_component" => scaffold_component(session, args),
                    "code.list" => list(session, args),
                    "code.read" => read(session, args),
                    "code.write" => write(session, args),
                    "code.delete" => delete(session, args),
                    "code.reload" => reload(session),
                    "api.reference" => reference(session, args),
                    other => Err(ToolError::new(format!("`{other}` has no handler"))),
                }
            }
        }
    }

    fn resource_descs(&self) -> &'static [ResourceDesc] {
        RESOURCES
    }

    fn read_resource(&mut self, uri: &str) -> Option<Result<Vec<ResourceContents>, ToolError>> {
        let what = match uri {
            "ackee://reflection/components" => "components",
            "ackee://reflection/natives" => "natives",
            _ => return None,
        };
        let mut session = self.session.borrow_mut();
        let value = match what {
            "components" => json!({ "components": components(&mut session, None) }),
            _ => json!({ "natives": natives(&session, None) }),
        };
        let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
        Some(Ok(vec![ResourceContents::text(
            uri,
            "application/json",
            text,
        )]))
    }

    fn prompts(&self) -> &'static [PromptDesc] {
        PROMPTS
    }

    fn get_prompt(
        &mut self,
        desc: &'static PromptDesc,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Vec<PromptMessage>, ToolError> {
        let session = self.session.borrow();
        let language = session
            .project()
            .map(|project| project.manifest.project.language.display_name())
            .unwrap_or("Rust");
        let text = match desc.name {
            "add a gameplay component" => format!(
                "Add a gameplay component to this project, which is written in {language}.\n\n\
                 {}\n\n\
                 1. `api.reference` shows the component types and engine functions already \
                 there.\n\
                 2. `code.scaffold_component` writes the component and registers it, in the \
                 project's language.\n\
                 3. `code.read` and `code.write` fill in its behaviour.\n\
                 4. `code.build` compiles it; its diagnostics name the file and line.\n\
                 5. `scene.add_component` puts it on an entity and `scene.set_property` sets \
                 its properties.\n\n{PARITY_RULES}",
                wanted(args, "what", "Say what it should do."),
            ),
            "write a graph" => format!(
                "Write this project's gameplay as a graph.\n\n{}\n\n\
                 1. `graph.catalog` and `graph.search` show what can be placed.\n\
                 2. `graph.create` makes a component graph; `graph.add_node`, \
                 `add_connected_node` and `connect` build it.\n\
                 3. `graph.compile` checks it; its diagnostics name the section, node and \
                 pin.\n\
                 4. `graph.save` writes it, and `scene.add_component` puts it on an entity.\n\n\
                 A graph is a component like any other, so its variables are its properties \
                 and the scene stores them the same way.",
                wanted(args, "what", "Say what it should do."),
            ),
            "port this component to the other language" => format!(
                "Port a component between C++ and Rust so that both behave identically.\n\n{}\n\n\
                 1. `code.read` the original and `api.reference` its type.\n\
                 2. `code.scaffold_component` with `language` set to the other one writes the \
                 same properties, functions and events.\n\
                 3. Fill in the behaviour, then `code.build`.\n\
                 4. `test.parity` runs both and compares their reports and screenshots.\n\n{PARITY_RULES}",
                wanted(args, "component", "Say which component to port."),
            ),
            other => return Err(ToolError::new(format!("`{other}` has no handler"))),
        };
        Ok(vec![PromptMessage::user(text)])
    }
}

fn wanted(args: &serde_json::Map<String, Value>, key: &str, fallback: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map_or_else(|| fallback.to_string(), |text| text.to_string())
}

// ----- The source tree -------------------------------------------------------------------------

fn is_source(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            SOURCE
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// Refuses a path that is not the project's source: an asset, a build output, or something
/// with an extension the source tree does not hold.
fn source_path(session: &Session, relative: &str) -> Result<std::path::PathBuf, ToolError> {
    let path = session.project_path(relative)?;
    if path.starts_with(session.asset_root()) && session.asset_root() != session.root() {
        return Err(ToolError::new(format!(
            "`{relative}` is an asset; use `assets.write` or the `scene.*` tools"
        )));
    }
    let ignored = path
        .strip_prefix(session.root())
        .unwrap_or(&path)
        .components()
        .any(|component| {
            IGNORED
                .iter()
                .any(|name| component.as_os_str().eq_ignore_ascii_case(name))
        });
    if ignored {
        return Err(ToolError::new(format!(
            "`{relative}` is build output, not source"
        )));
    }
    if !path.is_dir() && !is_source(&path) {
        return Err(ToolError::new(format!(
            "`{relative}` is not a source file; the source tree holds {}",
            SOURCE.join(", ")
        )));
    }
    Ok(path)
}

fn collect(session: &Session, dir: &Path, into: &mut Vec<Value>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.')
            || IGNORED
                .iter()
                .any(|ignored| name.eq_ignore_ascii_case(ignored))
        {
            continue;
        }
        if path.is_dir() {
            if path != session.asset_root() {
                collect(session, &path, into);
            }
        } else if is_source(&path) {
            into.push(json!({
                "path": crate::paths::relative(session.root(), &path),
                "bytes": path.metadata().map(|data| data.len()).unwrap_or_default(),
            }));
        }
    }
}

fn list(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.opt_text("path")?.unwrap_or_default();
    let dir = source_path(session, relative)?;
    if !dir.is_dir() {
        return Err(ToolError::new(format!("`{relative}` is not a directory")));
    }
    let mut files = Vec::new();
    collect(session, &dir, &mut files);
    let total = files.len();
    let (shown, next) = page(
        &files,
        args.opt_int("offset")?.unwrap_or(0),
        args.opt_int("limit")?,
    );
    Ok(ToolOutput::json(compact([
        ("root", json!(session.root().to_string_lossy())),
        ("files", json!(shown)),
        ("total", json!(total)),
        ("nextOffset", next),
    ])))
}

fn read(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?;
    let path = source_path(session, relative)?;
    let budget = args
        .opt_int("max_bytes")?
        .unwrap_or(256 * 1024)
        .clamp(1, 4 * 1024 * 1024) as usize;
    let text = std::fs::read_to_string(&path)
        .map_err(|error| ToolError::new(format!("cannot read `{relative}`: {error}")))?;
    // Cut on a character boundary, so what comes back is always valid text.
    let mut end = text.len().min(budget);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    Ok(ToolOutput::json(json!({
        "path": crate::paths::relative(session.root(), &path),
        "bytes": text.len(),
        "truncated": end < text.len(),
        "text": &text[..end],
    })))
}

fn write(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?;
    let text = args.text("text")?;
    let path = source_path(session, relative)?;
    if path.is_dir() {
        return Err(ToolError::new(format!("`{relative}` is a directory")));
    }
    // A graph is the one source file the server can check before it lands.
    if relative.ends_with(ackee_engine::graph::GRAPH_EXTENSION) {
        ackee_engine::graph::GraphAsset::parse(text, &path)
            .map_err(|error| ToolError::new(error.to_string()))?;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ToolError::new(format!("cannot create `{relative}`: {error}")))?;
    }
    std::fs::write(&path, text)
        .map_err(|error| ToolError::new(format!("cannot write `{relative}`: {error}")))?;
    Ok(ToolOutput::json(json!({
        "path": crate::paths::relative(session.root(), &path),
        "bytes": text.len(),
    })))
}

fn delete(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?;
    let path = source_path(session, relative)?;
    if !path.is_file() {
        return Err(ToolError::new(format!("`{relative}` is not a file")));
    }
    std::fs::remove_file(&path)
        .map_err(|error| ToolError::new(format!("cannot delete `{relative}`: {error}")))?;
    Ok(ToolOutput::json(json!({
        "deleted": crate::paths::relative(session.root(), &path),
    })))
}

// ----- Scaffolding ------------------------------------------------------------------------------

fn scaffold_component(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let spec = scaffold::read_spec(
        args.text("name")?,
        args.opt_text("doc")?.unwrap_or_default(),
        args.array("properties")?,
        args.array("functions")?,
        args.array("events")?,
    )?;
    let project_language = session.project()?.manifest.project.language;
    let language = match args.opt_text("language")? {
        Some("rust") => ackee_project::Language::Rust,
        Some("cpp") => ackee_project::Language::Cpp,
        Some("graph") => ackee_project::Language::Graph,
        Some(other) => return Err(ToolError::new(format!("`{other}` is not a language"))),
        None => project_language,
    };
    let (relative, source, registered) = match language {
        ackee_project::Language::Rust => rust_component(session, &spec)?,
        ackee_project::Language::Cpp => cpp_component(session, &spec)?,
        ackee_project::Language::Graph => graph_component(session, &spec)?,
    };
    let path = session.project_path(&relative)?;
    if path.exists() {
        return Err(ToolError::new(format!("`{relative}` already exists")));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ToolError::new(format!("cannot create `{relative}`: {error}")))?;
    }
    std::fs::write(&path, &source)
        .map_err(|error| ToolError::new(format!("cannot write `{relative}`: {error}")))?;
    Ok(ToolOutput::json(json!({
        "path": relative,
        "language": language.display_name(),
        "component": spec.name,
        "registered": registered,
        "bytes": source.len(),
    })))
}

/// Writes the Rust file and adds the component to `src/lib.rs`.
fn rust_component(session: &Session, spec: &Spec) -> Result<(String, String, Value), ToolError> {
    let module = scaffold::snake_case(&spec.name);
    let relative = format!("src/{module}.rs");
    let lib = session.project_path("src/lib.rs")?;
    let mut text = std::fs::read_to_string(&lib)
        .map_err(|error| ToolError::new(format!("cannot read `src/lib.rs`: {error}")))?;
    if !text.contains(&format!("mod {module};")) {
        let declaration = format!("mod {module};\npub use {module}::{};\n", spec.name);
        // After the file's own documentation, before its code.
        let at = text
            .lines()
            .take_while(|line| line.starts_with("//!") || line.trim().is_empty())
            .map(|line| line.len() + 1)
            .sum::<usize>()
            .min(text.len());
        text.insert_str(at, &declaration);
    }
    let registered = match add_to_module_macro(&mut text, &spec.name) {
        true => json!({ "file": "src/lib.rs", "macro": "ackee::module!" }),
        false => json!({ "file": "src/lib.rs", "macro": Value::Null }),
    };
    std::fs::write(&lib, text)
        .map_err(|error| ToolError::new(format!("cannot write `src/lib.rs`: {error}")))?;
    Ok((relative, scaffold::rust(spec), registered))
}

/// Adds `name` to the component list of `ackee::module!("...", [..])`.
fn add_to_module_macro(text: &mut String, name: &str) -> bool {
    let Some(start) = text.find("ackee::module!(") else {
        return false;
    };
    let Some(open) = text[start..].find('[').map(|at| start + at) else {
        return false;
    };
    let Some(close) = text[open..].find(']').map(|at| open + at) else {
        return false;
    };
    let inside = text[open + 1..close].trim();
    if inside.split(',').any(|entry| entry.trim() == name) {
        return true;
    }
    let listed = if inside.is_empty() {
        name.to_string()
    } else {
        format!("{inside}, {name}")
    };
    text.replace_range(open + 1..close, &listed);
    true
}

/// Writes the C++ file and adds it to `CMakeLists.txt`.
fn cpp_component(session: &Session, spec: &Spec) -> Result<(String, String, Value), ToolError> {
    let relative = format!("src/{}.cpp", scaffold::snake_case(&spec.name));
    let lists = session.project_path("CMakeLists.txt")?;
    let mut text = std::fs::read_to_string(&lists)
        .map_err(|error| ToolError::new(format!("cannot read `CMakeLists.txt`: {error}")))?;
    let registered = match add_to_cmake(&mut text, &relative) {
        true => json!({ "file": "CMakeLists.txt", "call": "ackee_add_module" }),
        false => json!({ "file": "CMakeLists.txt", "call": Value::Null }),
    };
    std::fs::write(&lists, text)
        .map_err(|error| ToolError::new(format!("cannot write `CMakeLists.txt`: {error}")))?;
    Ok((relative, scaffold::cpp(spec), registered))
}

/// Adds a source file to the `SOURCES` of `ackee_add_module(...)`.
fn add_to_cmake(text: &mut String, relative: &str) -> bool {
    let Some(start) = text.find("ackee_add_module(") else {
        return false;
    };
    let Some(close) = text[start..].find(')').map(|at| start + at) else {
        return false;
    };
    if text[start..close].contains(relative) {
        return true;
    }
    text.insert_str(close, &format!(" {relative}"));
    true
}

/// Writes the graph asset into the project's graph directory.
fn graph_component(session: &Session, spec: &Spec) -> Result<(String, String, Value), ToolError> {
    let project = session.project()?;
    let dir = project
        .manifest
        .graphs
        .first()
        .map(|module| module.dir.clone())
        .unwrap_or_else(|| "graphs".to_string());
    let relative = format!(
        "{dir}/{}{}",
        spec.name,
        ackee_engine::graph::GRAPH_EXTENSION
    );
    let source = scaffold::graph(spec);
    // A graph the loader would refuse is never written.
    ackee_engine::graph::GraphAsset::parse(&source, Path::new(&relative))
        .map_err(|error| ToolError::new(error.to_string()))?;
    let registered = json!({
        "file": "ackee.toml",
        "graphModule": project
            .manifest
            .graphs
            .first()
            .map(|module| module.name.clone()),
    });
    Ok((relative, source, registered))
}

// ----- Building and reloading -----------------------------------------------------------------------

fn build(dir: &Path, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
    let want_output = args.bool("output", false)?;
    let ackee = ackee_executable().ok_or_else(|| {
        ToolError::new("the `ackee` tool is not beside this server, so nothing can be built")
    })?;
    let mut job = BuildJob::build_project(&ackee, dir)
        .map_err(|error| ToolError::new(format!("cannot start the build: {error}")))?;

    let mut lines: Vec<String> = Vec::new();
    let started = std::time::Instant::now();
    let success = loop {
        for event in job.poll() {
            match event {
                BuildEvent::Line(line) => {
                    ctx.step(&line);
                    lines.push(line);
                }
                BuildEvent::Finished(_) => {}
            }
        }
        if let Some(success) = job.result() {
            break success;
        }
        if ctx.is_cancelled() {
            return Err(ToolError::cancelled());
        }
        if started.elapsed() > BUILD_TIMEOUT {
            return Err(ToolError::new(format!(
                "the build was still running after {} minutes",
                BUILD_TIMEOUT.as_secs() / 60
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    // Whatever the reader thread had not handed over yet.
    for event in job.poll() {
        if let BuildEvent::Line(line) = event {
            lines.push(line);
        }
    }

    let mut found = diagnostics::parse(&lines);
    // Compilers print whatever path they were given, with the platform's separators; the
    // rest of the server speaks project-relative paths with forward slashes.
    for diagnostic in &mut found {
        if let Some(file) = &diagnostic.file {
            let path = Path::new(file);
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                dir.join(path)
            };
            if absolute.starts_with(dir) {
                diagnostic.file = Some(crate::paths::relative(dir, &absolute));
            }
        }
    }
    let (errors, warnings) = diagnostics::counts(&found);
    Ok(ToolOutput::json(compact([
        ("ok", json!(success)),
        ("errors", json!(errors)),
        ("warnings", json!(warnings)),
        (
            "diagnostics",
            json!(
                found
                    .iter()
                    .map(diagnostics::Diagnostic::to_value)
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "output",
            if want_output {
                json!(lines)
            } else {
                Value::Null
            },
        ),
    ])))
}

fn reload(session: &mut Session) -> Result<ToolOutput, ToolError> {
    let reports = session.editor_mut().reload_modules();
    let reloaded: Vec<Value> = reports
        .iter()
        .map(|report| match report {
            Ok(report) => json!({
                "module": report.module,
                "instancesMigrated": report.instances_migrated,
                "propertiesRestored": report.properties_restored,
                "typesAdded": report.types_added,
                "typesRemoved": report.types_removed,
            }),
            Err(error) => json!({ "error": error }),
        })
        .collect();
    Ok(ToolOutput::json(json!({
        "reloaded": reloaded,
        "modules": session.editor().modules().len(),
    })))
}

// ----- The gameplay API -----------------------------------------------------------------------------

fn reference(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let search = args.opt_text("search")?.map(str::to_ascii_lowercase);
    let what = args.opt_text("what")?.unwrap_or("all");
    let components = (what != "natives").then(|| components(session, search.as_deref()));
    let natives = matches!(what, "all" | "natives").then(|| natives(session, search.as_deref()));
    let sdk = matches!(what, "all" | "sdk").then(|| sdk_only(search.as_deref()));
    let components = components.filter(|_| what != "sdk");
    Ok(ToolOutput::json(compact([
        ("components", maybe(components.map(Value::from))),
        ("natives", maybe(natives.map(Value::from))),
        ("sdk_only", maybe(sdk.map(Value::from))),
    ])))
}

/// The ABI calls a graph has no node for, which only the SDKs make: each with why.
fn sdk_only(search: Option<&str>) -> Vec<Value> {
    ackee_engine::script_host::graph_coverage()
        .into_iter()
        .filter_map(|c| Some((c.call, c.excluded?)))
        .filter(|(call, why)| matches(search, &[call, why]))
        .map(|(call, why)| json!({ "call": call, "why_no_node": why }))
        .collect()
}

/// Every loaded component type, as the inspector and the graph editor see it.
fn components(session: &mut Session, search: Option<&str>) -> Vec<Value> {
    let types = session.editor().component_types();
    let Some(host) = session.editor().world().resource::<ScriptHost>() else {
        return Vec::new();
    };
    types
        .iter()
        .filter(|(name, qualified)| matches(search, &[name, qualified]))
        .map(|(name, qualified)| {
            let fields: Vec<Value> = host
                .fields(qualified)
                .iter()
                .map(|field| {
                    json!({
                        "name": field.name,
                        "type": value::type_json(&field.ty),
                        "meta": value::meta_json(&field.meta),
                    })
                })
                .collect();
            let functions: Vec<Value> = host
                .functions(qualified)
                .iter()
                .map(|function| {
                    json!({
                        "name": function.name,
                        "params": function
                            .params
                            .iter()
                            .map(|param| json!({
                                "name": param.name,
                                "type": value::type_name(&param.ty),
                            }))
                            .collect::<Vec<_>>(),
                        "returns": function
                            .returns
                            .as_ref()
                            .map(value::type_name)
                            .map_or(Value::Null, Value::from),
                    })
                })
                .collect();
            let events: Vec<Value> = host
                .events(qualified)
                .iter()
                .map(|event| {
                    json!({
                        "name": event.name,
                        "params": event
                            .params
                            .iter()
                            .map(|param| json!({
                                "name": param.name,
                                "type": value::type_name(&param.ty),
                            }))
                            .collect::<Vec<_>>(),
                    })
                })
                .collect();
            json!({
                "type": name,
                "qualified": qualified,
                "properties": fields,
                "functions": functions,
                "events": events,
            })
        })
        .collect()
}

/// The engine functions and nodes a graph can place.
fn natives(session: &Session, search: Option<&str>) -> Vec<Value> {
    use ackee_engine::graph::diagnostic::Section;
    use ackee_engine::graph::{GraphAsset, GraphContext};
    let registry = session.editor().graph_registry();
    // The catalog is resolved against a graph; an empty component is enough to list what
    // does not depend on one.
    let asset = GraphAsset::default();
    let section = Section::EventGraph("EventGraph".to_string());
    let ctx = GraphContext::new(&asset, &section);
    registry
        .catalog(&ctx)
        .iter()
        .filter(|entry| matches(search, &[&entry.key, &entry.title, &entry.category]))
        .map(|entry| {
            json!({
                "key": entry.key,
                "title": entry.title,
                "category": entry.category,
            })
        })
        .collect()
}

fn matches(search: Option<&str>, fields: &[&str]) -> bool {
    match search {
        None => true,
        Some(search) => fields
            .iter()
            .any(|field| field.to_ascii_lowercase().contains(search)),
    }
}

#[cfg(test)]
mod tests {
    use super::{add_to_cmake, add_to_module_macro};

    #[test]
    fn registers_a_rust_component_once() {
        let mut text = "ackee::module!(\"demo\", [Rotator]);\n".to_string();
        assert!(add_to_module_macro(&mut text, "Pickup"));
        assert_eq!(text, "ackee::module!(\"demo\", [Rotator, Pickup]);\n");
        // Again is a no-op, not a second entry.
        assert!(add_to_module_macro(&mut text, "Pickup"));
        assert_eq!(text, "ackee::module!(\"demo\", [Rotator, Pickup]);\n");

        let mut empty = "ackee::module!(\"demo\", []);\n".to_string();
        assert!(add_to_module_macro(&mut empty, "Pickup"));
        assert_eq!(empty, "ackee::module!(\"demo\", [Pickup]);\n");

        let mut missing = "fn main() {}\n".to_string();
        assert!(!add_to_module_macro(&mut missing, "Pickup"));
    }

    #[test]
    fn registers_a_cpp_source_once() {
        let mut text = "ackee_add_module(demo SOURCES src/rotator.cpp)\n".to_string();
        assert!(add_to_cmake(&mut text, "src/pickup.cpp"));
        assert_eq!(
            text,
            "ackee_add_module(demo SOURCES src/rotator.cpp src/pickup.cpp)\n"
        );
        assert!(add_to_cmake(&mut text, "src/pickup.cpp"));
        assert_eq!(
            text,
            "ackee_add_module(demo SOURCES src/rotator.cpp src/pickup.cpp)\n"
        );
    }
}

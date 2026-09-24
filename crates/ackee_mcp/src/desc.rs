//! The description table.
//!
//! Every tool, resource and prompt an engine area offers is written down once, as a
//! [`ToolDesc`] (or [`ResourceDesc`], [`ResourceTemplateDesc`], [`PromptDesc`]) in a
//! `&'static [..]` table. The table generates three things that would otherwise drift apart:
//!
//! - the JSON Schema in the `tools/list` entry ([`ToolDesc::input_schema`]),
//! - the arguments a handler reads ([`ToolDesc::parse`] returns [`Args`], which refuses a
//!   name the table does not declare, so a handler cannot read a parameter that clients were
//!   never told about),
//! - the book's reference page ([`ToolDesc::reference`]).

use std::cell::RefCell;
use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use crate::jsonrpc::RpcError;

/// What a tool needs to be allowed to do, matching `[mcp] allow` in `ackee.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    /// Reading the project, its scenes, assets, reflection and logs.
    Read,
    /// Changing a scene or an asset on disk.
    Edit,
    /// Reading and writing the project's source tree.
    Code,
    /// Running the compiler, the cooker, the packager and the baker.
    Build,
    /// Running the game headless and taking screenshots.
    Run,
    /// Driving an editor or player that is already running.
    Live,
    /// Reaching the internet: searching and downloading from the free asset libraries.
    ///
    /// A tool that needs this needs `read` or `edit` as well (see [`ToolDesc::requires`]), so
    /// the opt-in adds a way out of the machine without widening what the tool may do inside
    /// the project. It is never in [`Permission::DEFAULT`]: an assistant does not contact
    /// anything until the person running it says it may.
    Network,
}

impl Permission {
    /// Every permission, in the order `[mcp] allow` lists them.
    pub const ALL: &'static [Permission] = &[
        Permission::Read,
        Permission::Edit,
        Permission::Code,
        Permission::Build,
        Permission::Run,
        Permission::Live,
        Permission::Network,
    ];

    /// The default set: everything but [`Permission::Live`] and [`Permission::Network`].
    pub const DEFAULT: &'static [Permission] = &[
        Permission::Read,
        Permission::Edit,
        Permission::Code,
        Permission::Build,
        Permission::Run,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Read => "read",
            Permission::Edit => "edit",
            Permission::Code => "code",
            Permission::Build => "build",
            Permission::Run => "run",
            Permission::Live => "live",
            Permission::Network => "network",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Permission::ALL
            .iter()
            .copied()
            .find(|permission| permission.as_str() == text)
    }
}

/// Reads `read,edit,...` into permissions, naming the first word that is not one.
///
/// `ackee mcp --allow`, `ackee edit --mcp --allow` and `[mcp] allow` in `ackee.toml` all go
/// through this, so they take the same words.
pub fn parse_allowed(list: &str) -> Result<Vec<Permission>, String> {
    let mut allowed = Vec::new();
    for word in list
        .split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        let permission = Permission::parse(word).ok_or_else(|| {
            let names: Vec<&str> = Permission::ALL.iter().map(|p| p.as_str()).collect();
            format!(
                "`{word}` is not a permission; they are {}",
                names.join(", ")
            )
        })?;
        if !allowed.contains(&permission) {
            allowed.push(permission);
        }
    }
    Ok(allowed)
}

/// The type of one parameter, as both a JSON Schema fragment and a check on what arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    Bool,
    Int {
        min: Option<i64>,
        max: Option<i64>,
    },
    Number,
    Text,
    /// A string from a fixed set.
    Enum(&'static [&'static str]),
    /// A string holding a path relative to the project (sandboxed before use).
    Path,
    Array(&'static ParamType),
    Object(&'static [Param]),
    /// Any JSON value, for a reflected property whose type the table cannot know.
    Any,
}

impl ParamType {
    /// An unbounded integer.
    pub const INT: ParamType = ParamType::Int {
        min: None,
        max: None,
    };

    /// An integer that cannot be negative.
    pub const COUNT: ParamType = ParamType::Int {
        min: Some(0),
        max: None,
    };

    fn schema(self, doc: &str) -> Value {
        let mut object = Map::new();
        match self {
            ParamType::Bool => {
                object.insert("type".into(), json!("boolean"));
            }
            ParamType::Int { min, max } => {
                object.insert("type".into(), json!("integer"));
                if let Some(min) = min {
                    object.insert("minimum".into(), json!(min));
                }
                if let Some(max) = max {
                    object.insert("maximum".into(), json!(max));
                }
            }
            ParamType::Number => {
                object.insert("type".into(), json!("number"));
            }
            ParamType::Text => {
                object.insert("type".into(), json!("string"));
            }
            ParamType::Enum(values) => {
                object.insert("type".into(), json!("string"));
                object.insert("enum".into(), json!(values));
            }
            ParamType::Path => {
                object.insert("type".into(), json!("string"));
                object.insert("x-ackee-path".into(), json!(true));
            }
            ParamType::Array(item) => {
                object.insert("type".into(), json!("array"));
                object.insert("items".into(), item.schema(""));
            }
            ParamType::Object(fields) => {
                object.insert("type".into(), json!("object"));
                let (properties, required) = fields_schema(fields);
                object.insert("properties".into(), Value::Object(properties));
                object.insert("required".into(), Value::Array(required));
                object.insert("additionalProperties".into(), json!(false));
            }
            ParamType::Any => {}
        }
        if !doc.is_empty() {
            object.insert("description".into(), json!(doc));
        }
        Value::Object(object)
    }

    /// The type's name in the book's reference table.
    pub fn label(self) -> String {
        match self {
            ParamType::Bool => "bool".into(),
            ParamType::Int { .. } => "int".into(),
            ParamType::Number => "number".into(),
            ParamType::Text => "string".into(),
            ParamType::Enum(values) => values.join(" \\| "),
            ParamType::Path => "path".into(),
            ParamType::Array(item) => format!("array<{}>", item.label()),
            ParamType::Object(_) => "object".into(),
            ParamType::Any => "any".into(),
        }
    }

    /// Checks one incoming value, naming the parameter in the message.
    fn check(self, name: &str, value: &Value) -> Result<(), String> {
        let wrong = |expected: &str| Err(format!("`{name}` must be {expected}"));
        match self {
            ParamType::Bool => {
                if !value.is_boolean() {
                    return wrong("a boolean");
                }
            }
            ParamType::Int { min, max } => {
                let Some(number) = value.as_i64() else {
                    return wrong("an integer");
                };
                if let Some(min) = min
                    && number < min
                {
                    return Err(format!("`{name}` must be at least {min}"));
                }
                if let Some(max) = max
                    && number > max
                {
                    return Err(format!("`{name}` must be at most {max}"));
                }
            }
            ParamType::Number => {
                if value.as_f64().is_none() {
                    return wrong("a number");
                }
            }
            ParamType::Text | ParamType::Path => {
                if !value.is_string() {
                    return wrong("a string");
                }
            }
            ParamType::Enum(values) => {
                let Some(text) = value.as_str() else {
                    return wrong("a string");
                };
                if !values.contains(&text) {
                    return Err(format!("`{name}` must be one of {}", values.join(", ")));
                }
            }
            ParamType::Array(item) => {
                let Some(values) = value.as_array() else {
                    return wrong("an array");
                };
                for (index, value) in values.iter().enumerate() {
                    item.check(&format!("{name}[{index}]"), value)?;
                }
            }
            ParamType::Object(fields) => {
                let Some(object) = value.as_object() else {
                    return wrong("an object");
                };
                check_fields(fields, object, name)?;
            }
            ParamType::Any => {}
        }
        Ok(())
    }
}

/// One parameter of a tool, or one field of an object parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Param {
    pub name: &'static str,
    pub ty: ParamType,
    pub required: bool,
    /// One line, used as the schema's description and the book's table cell.
    pub doc: &'static str,
}

impl Param {
    pub const fn required(name: &'static str, ty: ParamType, doc: &'static str) -> Self {
        Self {
            name,
            ty,
            required: true,
            doc,
        }
    }

    pub const fn optional(name: &'static str, ty: ParamType, doc: &'static str) -> Self {
        Self {
            name,
            ty,
            required: false,
            doc,
        }
    }
}

fn fields_schema(fields: &'static [Param]) -> (Map<String, Value>, Vec<Value>) {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for field in fields {
        properties.insert(field.name.into(), field.ty.schema(field.doc));
        if field.required {
            required.push(json!(field.name));
        }
    }
    (properties, required)
}

fn check_fields(
    fields: &'static [Param],
    values: &Map<String, Value>,
    prefix: &str,
) -> Result<(), String> {
    let named = |name: &str| {
        if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        }
    };
    for key in values.keys() {
        if !fields.iter().any(|field| field.name == key) {
            return Err(format!("unknown parameter `{}`", named(key)));
        }
    }
    for field in fields {
        match values.get(field.name) {
            None | Some(Value::Null) if field.required => {
                return Err(format!("`{}` is required", named(field.name)));
            }
            None | Some(Value::Null) => {}
            Some(value) => field.ty.check(&named(field.name), value)?,
        }
    }
    Ok(())
}

/// One tool: what it is called, what it does, what it takes and what it needs to be allowed.
#[derive(Debug, Clone, Copy)]
pub struct ToolDesc {
    /// The name clients call, `area.verb` (for example `scene.set_property`).
    pub name: &'static str,
    /// A short human title for `tools/list`.
    pub title: &'static str,
    /// One line describing the tool, used as the MCP description and the book's summary.
    pub summary: &'static str,
    /// Extra prose for the book. Empty when the summary says everything.
    pub details: &'static str,
    /// What the tool needs to be allowed; [`ToolDesc::requires`] adds what a `network` tool
    /// needs beside it.
    pub permission: Permission,
    pub params: &'static [Param],
    /// What the tool returns, for the book and the `tools/list` output hint.
    pub result: &'static str,
    /// True when the tool changes nothing (an MCP `readOnlyHint`).
    pub read_only: bool,
    /// True when the tool streams `notifications/progress` and honors cancellation.
    pub long_running: bool,
}

impl ToolDesc {
    /// Every permission the tool needs, its own first.
    ///
    /// A [`Permission::Network`] tool also needs what it does inside the project: `read` when
    /// it changes nothing, `edit` when it does. Taking that from `read_only` rather than from
    /// a second field keeps the one flag that already says whether a tool writes the thing
    /// that decides it, so the two cannot disagree.
    pub fn requires(&self) -> Vec<Permission> {
        match self.permission {
            Permission::Network => vec![
                Permission::Network,
                if self.read_only {
                    Permission::Read
                } else {
                    Permission::Edit
                },
            ],
            permission => vec![permission],
        }
    }

    /// Whether the tool reaches beyond the machine (an MCP `openWorldHint`).
    pub fn open_world(&self) -> bool {
        self.permission == Permission::Network
    }

    /// The JSON Schema for the tool's arguments.
    pub fn input_schema(&self) -> Value {
        let (properties, required) = fields_schema(self.params);
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }

    /// The `tools/list` entry.
    pub fn listing(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description(),
            "inputSchema": self.input_schema(),
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.read_only,
                "destructiveHint": !self.read_only,
                "idempotentHint": self.read_only,
                "openWorldHint": self.open_world(),
            },
            "_meta": {
                "ackee/permission": self.permission.as_str(),
                "ackee/requires": self
                    .requires()
                    .iter()
                    .map(|permission| permission.as_str())
                    .collect::<Vec<_>>(),
                "ackee/longRunning": self.long_running,
            },
        })
    }

    /// The summary, the details and what the tool returns, as clients see it.
    pub fn description(&self) -> String {
        let mut text = self.summary.to_string();
        if !self.details.is_empty() {
            text.push_str("\n\n");
            text.push_str(self.details);
        }
        if !self.result.is_empty() {
            text.push_str("\n\nReturns: ");
            text.push_str(self.result);
        }
        text
    }

    /// The book's reference entry for this tool.
    pub fn reference(&self) -> String {
        let mut text = format!("### `{}`\n\n{}\n\n", self.name, self.summary);
        if !self.details.is_empty() {
            text.push_str(self.details);
            text.push_str("\n\n");
        }
        let also: String = self
            .requires()
            .iter()
            .skip(1)
            .map(|permission| format!(", with `{}`", permission.as_str()))
            .collect();
        text.push_str(&format!(
            "Permission: `{}`{also}{}\n\n",
            self.permission.as_str(),
            if self.long_running {
                ". Streams progress and can be cancelled"
            } else {
                ""
            }
        ));
        if self.params.is_empty() {
            text.push_str("Takes no arguments.\n\n");
        } else {
            text.push_str("| Argument | Type | | Description |\n|---|---|---|---|\n");
            for param in self.params {
                text.push_str(&format!(
                    "| `{}` | {} | {} | {} |\n",
                    param.name,
                    param.ty.label(),
                    if param.required {
                        "required"
                    } else {
                        "optional"
                    },
                    param.doc,
                ));
            }
            text.push('\n');
        }
        if !self.result.is_empty() {
            text.push_str(&format!("Returns: {}\n", self.result));
        }
        text
    }

    /// Checks incoming arguments against the table.
    pub fn parse(&'static self, values: &Map<String, Value>) -> Result<Args, RpcError> {
        check_fields(self.params, values, "")
            .map_err(|message| RpcError::invalid_params(format!("{}: {message}", self.name)))?;
        Ok(Args {
            desc: self,
            values: values.clone(),
            read: RefCell::new(BTreeSet::new()),
        })
    }
}

/// A fixed resource a client can read.
#[derive(Debug, Clone, Copy)]
pub struct ResourceDesc {
    pub uri: &'static str,
    pub name: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub mime_type: &'static str,
}

impl ResourceDesc {
    pub fn listing(&self) -> Value {
        json!({
            "uri": self.uri,
            "name": self.name,
            "title": self.title,
            "description": self.summary,
            "mimeType": self.mime_type,
        })
    }
}

/// A family of resources named by a URI template, such as `ackee://assets/{path}`.
#[derive(Debug, Clone, Copy)]
pub struct ResourceTemplateDesc {
    pub uri_template: &'static str,
    pub name: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub mime_type: &'static str,
}

impl ResourceTemplateDesc {
    pub fn listing(&self) -> Value {
        json!({
            "uriTemplate": self.uri_template,
            "name": self.name,
            "title": self.title,
            "description": self.summary,
            "mimeType": self.mime_type,
        })
    }
}

/// A prompt: a piece of guidance a client can drop into its own conversation.
#[derive(Debug, Clone, Copy)]
pub struct PromptDesc {
    pub name: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub args: &'static [Param],
}

impl PromptDesc {
    pub fn listing(&self) -> Value {
        let arguments: Vec<Value> = self
            .args
            .iter()
            .map(|arg| {
                json!({
                    "name": arg.name,
                    "description": arg.doc,
                    "required": arg.required,
                })
            })
            .collect();
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.summary,
            "arguments": arguments,
        })
    }

    /// Checks a `prompts/get` argument map against the table.
    pub fn parse(
        &'static self,
        values: &Map<String, Value>,
    ) -> Result<Map<String, Value>, RpcError> {
        check_fields(self.args, values, "")
            .map_err(|message| RpcError::invalid_params(format!("{}: {message}", self.name)))?;
        Ok(values.clone())
    }
}

/// Arguments that passed the table's check, read by name.
///
/// A name the tool's table does not declare is a bug in the server, not in the call, so it
/// comes back as an internal error and `unread` lets a test catch the other direction: a
/// parameter clients are told about that no handler ever reads.
#[derive(Debug)]
pub struct Args {
    desc: &'static ToolDesc,
    values: Map<String, Value>,
    read: RefCell<BTreeSet<&'static str>>,
}

impl Args {
    /// The raw value, or `None` when it was left out.
    pub fn value(&self, name: &str) -> Result<Option<&Value>, RpcError> {
        let param = self
            .desc
            .params
            .iter()
            .find(|param| param.name == name)
            .ok_or_else(|| {
                RpcError::internal(format!(
                    "`{}` reads an argument `{name}` its table does not declare",
                    self.desc.name
                ))
            })?;
        self.read.borrow_mut().insert(param.name);
        Ok(self.values.get(name).filter(|value| !value.is_null()))
    }

    /// Whether the call passed `name` at all, `null` included. [`Args::value`] reads `null`
    /// as left out, which is right for every optional argument but one whose `null` means
    /// something of its own, such as removing what it names.
    pub fn given(&self, name: &str) -> Result<bool, RpcError> {
        self.value(name)?;
        Ok(self.values.contains_key(name))
    }

    fn missing(&self, name: &str) -> RpcError {
        RpcError::invalid_params(format!("{}: `{name}` is required", self.desc.name))
    }

    pub fn text(&self, name: &str) -> Result<&str, RpcError> {
        self.opt_text(name)?.ok_or_else(|| self.missing(name))
    }

    pub fn opt_text(&self, name: &str) -> Result<Option<&str>, RpcError> {
        Ok(self.value(name)?.and_then(Value::as_str))
    }

    pub fn bool(&self, name: &str, default: bool) -> Result<bool, RpcError> {
        Ok(self
            .value(name)?
            .and_then(Value::as_bool)
            .unwrap_or(default))
    }

    pub fn int(&self, name: &str) -> Result<i64, RpcError> {
        self.opt_int(name)?.ok_or_else(|| self.missing(name))
    }

    pub fn opt_int(&self, name: &str) -> Result<Option<i64>, RpcError> {
        Ok(self.value(name)?.and_then(Value::as_i64))
    }

    pub fn number(&self, name: &str) -> Result<f64, RpcError> {
        self.opt_number(name)?.ok_or_else(|| self.missing(name))
    }

    pub fn opt_number(&self, name: &str) -> Result<Option<f64>, RpcError> {
        Ok(self.value(name)?.and_then(Value::as_f64))
    }

    pub fn array(&self, name: &str) -> Result<&[Value], RpcError> {
        Ok(self.opt_array(name)?.unwrap_or(&[]))
    }

    pub fn opt_array(&self, name: &str) -> Result<Option<&[Value]>, RpcError> {
        Ok(self
            .value(name)?
            .and_then(Value::as_array)
            .map(Vec::as_slice))
    }

    pub fn object(&self, name: &str) -> Result<Option<&Map<String, Value>>, RpcError> {
        Ok(self.value(name)?.and_then(Value::as_object))
    }

    /// The parameters this call read, for the server's drift check.
    pub fn read_names(&self) -> Vec<&'static str> {
        self.read.borrow().iter().copied().collect()
    }

    /// The parameters the table declares that no handler read. Empty in a healthy tool.
    pub fn unread(&self) -> Vec<&'static str> {
        let read = self.read.borrow();
        self.desc
            .params
            .iter()
            .map(|param| param.name)
            .filter(|name| !read.contains(name))
            .collect()
    }
}

/// Faults a test can check a table for: duplicate names, empty documentation, tools that
/// claim to be read-only and destructive at once.
pub fn check_table(tools: &[&'static ToolDesc]) -> Vec<String> {
    let mut faults = Vec::new();
    let mut seen = BTreeSet::new();
    for tool in tools {
        if !seen.insert(tool.name) {
            faults.push(format!("two tools are called `{}`", tool.name));
        }
        if !tool.name.contains('.') {
            faults.push(format!("`{}` is not named `area.verb`", tool.name));
        }
        if tool.summary.is_empty() {
            faults.push(format!("`{}` has no summary", tool.name));
        }
        if tool.result.is_empty() {
            faults.push(format!("`{}` does not say what it returns", tool.name));
        }
        let mut names = BTreeSet::new();
        for param in tool.params {
            if !names.insert(param.name) {
                faults.push(format!("`{}` declares `{}` twice", tool.name, param.name));
            }
            if param.doc.is_empty() {
                faults.push(format!("`{}`'s `{}` has no doc", tool.name, param.name));
            }
        }
    }
    faults
}

//! The protocol server: the handshake, the method table and the reader/dispatcher pair that
//! drives them over a transport.

use std::collections::{BTreeMap, BTreeSet};
use std::io::BufRead;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use serde_json::{Map, Value, json};

use crate::desc::{Permission, PromptDesc, ToolDesc};
use crate::jsonrpc::{self, Id, Incoming, Notification, Request, RpcError};
use crate::logging::{LogLevel, LogPump};
use crate::progress::{CallCtx, Cancellations, Outbox};
use crate::toolset::{PromptMessage, ResourceContents, ToolError, ToolOutput, ToolSet};
use crate::{PROTOCOL_VERSION, SUPPORTED_PROTOCOL_VERSIONS};

/// How many entries one page of a listing holds.
const PAGE: usize = 200;

/// How large an answer may be, in bytes of JSON. A screenshot at the largest size a tool
/// will take fits; a listing that does not is a listing that should have been paged.
pub const DEFAULT_BUDGET: usize = 4 * 1024 * 1024;

/// What the server calls itself in the handshake.
#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub name: String,
    pub title: String,
    pub version: String,
    /// Guidance the client may show its model, such as where the project is.
    pub instructions: String,
}

impl Default for ServerInfo {
    fn default() -> Self {
        Self {
            name: "ackee".into(),
            title: "Ackee Engine".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            instructions: String::new(),
        }
    }
}

/// Where the handshake has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing but `initialize` and `ping` is answered.
    New,
    /// `initialize` answered, waiting for `notifications/initialized`.
    Initializing,
    Ready,
}

/// The protocol server. It owns the tool sets, so it is driven from one thread only.
pub struct Server {
    info: ServerInfo,
    sets: Vec<Box<dyn ToolSet>>,
    allow: BTreeSet<Permission>,
    logs: LogPump,
    outbox: Outbox,
    cancellations: Arc<Cancellations>,
    state: State,
    /// The version agreed in the handshake.
    version: &'static str,
    /// Which of each tool's declared arguments a handler has read, so a test can catch a
    /// parameter clients are told about that nothing ever looks at.
    read: BTreeMap<&'static str, BTreeSet<&'static str>>,
    /// The largest answer a call may produce.
    budget: usize,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("info", &self.info)
            .field(
                "areas",
                &self.sets.iter().map(|set| set.area()).collect::<Vec<_>>(),
            )
            .field("allow", &self.allow)
            .field("state", &self.state)
            .finish()
    }
}

impl Server {
    pub fn new(info: ServerInfo, outbox: Outbox, cancellations: Arc<Cancellations>) -> Self {
        Self {
            info,
            sets: Vec::new(),
            allow: Permission::DEFAULT.iter().copied().collect(),
            logs: LogPump::new(None),
            outbox,
            cancellations,
            state: State::New,
            version: PROTOCOL_VERSION,
            read: BTreeMap::new(),
            budget: DEFAULT_BUDGET,
        }
    }

    /// Adds one engine area's tools, resources and prompts.
    pub fn add(&mut self, set: Box<dyn ToolSet>) -> &mut Self {
        self.sets.push(set);
        self
    }

    /// Replaces what the server is allowed to do. Tools needing anything else are neither
    /// listed nor run.
    pub fn set_allowed(&mut self, allow: impl IntoIterator<Item = Permission>) -> &mut Self {
        self.allow = allow.into_iter().collect();
        self
    }

    pub fn allowed(&self) -> &BTreeSet<Permission> {
        &self.allow
    }

    pub fn set_log_pump(&mut self, logs: LogPump) -> &mut Self {
        self.logs = logs;
        self
    }

    pub fn outbox(&self) -> &Outbox {
        &self.outbox
    }

    /// Points the server at another transport. A live host calls this when a client
    /// connects, because each connection is its own pipe.
    pub fn set_outbox(&mut self, outbox: Outbox) -> &mut Self {
        self.outbox = outbox;
        self
    }

    /// Sets how large an answer may be. A call whose result is larger is turned away with
    /// a message rather than sent, so one call cannot fill a client's context.
    pub fn set_budget(&mut self, bytes: usize) -> &mut Self {
        self.budget = bytes.max(1024);
        self
    }

    /// Puts the handshake back to the start, so the next client does its own `initialize`.
    pub fn restart(&mut self) -> &mut Self {
        self.state = State::New;
        self.version = PROTOCOL_VERSION;
        self
    }

    /// The level the client asked for, or `None` while it has asked for nothing.
    pub fn log_level(&self) -> Option<LogLevel> {
        self.logs.level()
    }

    /// `area.tool.argument` for every parameter a called tool declares that no handler read.
    /// A healthy server answers with an empty list once its tools have been exercised.
    pub fn unread_arguments(&self) -> Vec<String> {
        let mut unread = Vec::new();
        for (name, read) in &self.read {
            let Some((_, desc)) = self.find_tool(name) else {
                continue;
            };
            for param in desc.params {
                if !read.contains(param.name) {
                    unread.push(format!("{name}.{}", param.name));
                }
            }
        }
        unread
    }

    /// Every tool of every area, for the book's reference and the table's own tests.
    pub fn tools(&self) -> Vec<&'static ToolDesc> {
        self.sets
            .iter()
            .flat_map(|set| set.tools().iter())
            .collect()
    }

    /// Handles one decoded message, writing whatever it answers with.
    pub fn handle(&mut self, incoming: Incoming) {
        match incoming {
            Incoming::Request(request) => {
                let id = request.id.clone();
                let answer = self.request(request);
                // A cancelled call is left unanswered, as the protocol asks.
                if let Some(answer) = answer
                    && !self.cancellations.forget(&id)
                {
                    self.outbox.send(&answer);
                }
                self.logs.drain(&self.outbox);
            }
            Incoming::Notification(notification) => {
                self.notification(&notification);
                self.logs.drain(&self.outbox);
            }
            // The answer to a request the server sent. It sends none, so there is nothing
            // to match it to; ignoring it is what the protocol asks for.
            Incoming::Response(_) => {}
        }
    }

    fn notification(&mut self, notification: &Notification) {
        match notification.method.as_str() {
            "notifications/initialized" => {
                if self.state == State::Initializing {
                    self.state = State::Ready;
                }
            }
            // Recorded by the reader the moment it arrives, so there is nothing to do here.
            "notifications/cancelled" => {}
            _ => {}
        }
    }

    fn request(&mut self, request: Request) -> Option<Value> {
        let Request { id, method, params } = request;
        let result = match method.as_str() {
            "initialize" => self.initialize(&params),
            "ping" => Ok(json!({})),
            _ if self.state == State::New => Err(RpcError::not_initialized()),
            "tools/list" => self.tools_list(&params),
            "tools/call" => return self.tools_call(&id, &params),
            "resources/list" => self.resources_list(&params),
            "resources/templates/list" => Ok(self.resource_templates()),
            "resources/read" => self.resources_read(&params),
            "prompts/list" => self.prompts_list(&params),
            "prompts/get" => self.prompts_get(&params),
            "logging/setLevel" => self.set_level(&params),
            other => Err(RpcError::method_not_found(other)),
        };
        Some(match result {
            Ok(value) => jsonrpc::response(&id, value),
            Err(error) => jsonrpc::error_response(Some(&id), &error),
        })
    }

    fn initialize(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("`protocolVersion` is required"))?;
        // Negotiation: the client's version when it is one we speak, ours otherwise.
        self.version = SUPPORTED_PROTOCOL_VERSIONS
            .iter()
            .copied()
            .find(|version| *version == requested)
            .unwrap_or(PROTOCOL_VERSION);
        self.state = State::Initializing;
        Ok(json!({
            "protocolVersion": self.version,
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false },
                "prompts": { "listChanged": false },
                "logging": {},
            },
            "serverInfo": {
                "name": self.info.name,
                "title": self.info.title,
                "version": self.info.version,
            },
            "instructions": self.info.instructions,
        }))
    }

    fn set_level(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let level = params
            .get("level")
            .and_then(Value::as_str)
            .and_then(LogLevel::parse)
            .ok_or_else(|| RpcError::invalid_params("`level` must be a syslog level name"))?;
        self.logs.set_level(level);
        Ok(json!({}))
    }

    /// The first permission `tool` needs that the server was not given, if any.
    fn missing(&self, tool: &ToolDesc) -> Option<Permission> {
        tool.requires()
            .into_iter()
            .find(|permission| !self.allow.contains(permission))
    }

    fn tools_list(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let entries: Vec<Value> = self
            .sets
            .iter()
            .flat_map(|set| set.tools().iter())
            .filter(|tool| self.missing(tool).is_none())
            .map(ToolDesc::listing)
            .collect();
        page(params, entries, "tools")
    }

    /// The tool of that name, with the index of the area that owns it.
    fn find_tool(&self, name: &str) -> Option<(usize, &'static ToolDesc)> {
        self.sets.iter().enumerate().find_map(|(index, set)| {
            set.tools()
                .iter()
                .find(|tool| tool.name == name)
                .map(|tool| (index, tool))
        })
    }

    fn tools_call(&mut self, id: &Id, params: &Map<String, Value>) -> Option<Value> {
        let answer = self.call(id, params);
        if self.cancellations.forget(id) {
            return None;
        }
        Some(match answer {
            Ok(output) => {
                let value = output.to_value();
                match oversized(&value, self.budget) {
                    Some(size) => jsonrpc::response(
                        id,
                        tool_error(&ToolError::new(format!(
                            "the answer is {size} bytes, over this server's {} byte budget: \
                             ask for less (`limit`, `offset`, `max_bytes`, a smaller `size`)",
                            self.budget
                        ))),
                    ),
                    None => jsonrpc::response(id, value),
                }
            }
            // A tool that failed is a result, not a protocol error: the assistant is meant
            // to read the message. Only a malformed call is an error.
            Err(Failure::Rpc(error)) => jsonrpc::error_response(Some(id), &error),
            Err(Failure::Tool(error)) => jsonrpc::response(id, tool_error(&error)),
        })
    }

    fn call(&mut self, id: &Id, params: &Map<String, Value>) -> Result<ToolOutput, Failure> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("`name` is required"))?;
        let (index, desc) = self
            .find_tool(name)
            .ok_or_else(|| RpcError::invalid_params(format!("unknown tool `{name}`")))?;
        if let Some(missing) = self.missing(desc) {
            // The network is the one permission an assistant should never talk someone into,
            // so its refusal says whose decision it is.
            let how = match missing {
                Permission::Network => {
                    "It reaches the internet, which only the person running the server can \
                     allow: `network` in `[mcp] allow` in ackee.toml, or in --allow."
                }
                _ => "Add it to `[mcp] allow` in ackee.toml or to --allow.",
            };
            return Err(Failure::Tool(ToolError::new(format!(
                "`{name}` needs the `{}` permission, which this server was not given. {how}",
                missing.as_str()
            ))));
        }
        let empty = Map::new();
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(arguments)) => arguments,
            Some(_) => return Err(RpcError::invalid_params("`arguments` must be an object").into()),
        };
        let args = desc.parse(arguments)?;
        let token = params
            .get("_meta")
            .and_then(Value::as_object)
            .and_then(|meta| meta.get("progressToken"))
            .cloned();
        // Every call is logged, so the editor's console (and `logs.read`) shows what an
        // assistant did and in what order.
        ackee_core::log::info!(tool = name, "mcp call");
        let ctx = CallCtx::new(&self.outbox, &self.cancellations, id.clone(), token);
        let output = self.sets[index].call(desc, &args, &ctx);
        self.read
            .entry(desc.name)
            .or_default()
            .extend(args.read_names());
        output.map_err(Failure::Tool)
    }

    fn resources_list(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let mut entries = Vec::new();
        for set in &mut self.sets {
            entries.extend(set.resource_descs().iter().map(|desc| desc.listing()));
            entries.extend(set.resources().iter().map(|entry| entry.to_value()));
        }
        page(params, entries, "resources")
    }

    fn resource_templates(&self) -> Value {
        let templates: Vec<Value> = self
            .sets
            .iter()
            .flat_map(|set| set.resource_templates().iter())
            .map(|template| template.listing())
            .collect();
        json!({ "resourceTemplates": templates })
    }

    fn resources_read(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("`uri` is required"))?;
        for set in &mut self.sets {
            let Some(result) = set.read_resource(uri) else {
                continue;
            };
            let contents: Vec<Value> = result
                .map_err(|error| RpcError::internal(error.message))?
                .iter()
                .map(ResourceContents::to_value)
                .collect();
            return Ok(json!({ "contents": contents }));
        }
        Err(RpcError::invalid_params(format!(
            "unknown resource `{uri}`"
        )))
    }

    fn prompts_list(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let entries: Vec<Value> = self
            .sets
            .iter()
            .flat_map(|set| set.prompts().iter())
            .map(PromptDesc::listing)
            .collect();
        page(params, entries, "prompts")
    }

    fn prompts_get(&mut self, params: &Map<String, Value>) -> Result<Value, RpcError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("`name` is required"))?;
        let found = self.sets.iter().enumerate().find_map(|(index, set)| {
            set.prompts()
                .iter()
                .find(|prompt| prompt.name == name)
                .map(|prompt| (index, prompt))
        });
        let (index, desc) =
            found.ok_or_else(|| RpcError::invalid_params(format!("unknown prompt `{name}`")))?;
        let empty = Map::new();
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(arguments)) => arguments,
            Some(_) => return Err(RpcError::invalid_params("`arguments` must be an object")),
        };
        let arguments = desc.parse(arguments)?;
        let messages = self.sets[index]
            .get_prompt(desc, &arguments)
            .map_err(|error| RpcError::internal(error.message))?;
        Ok(json!({
            "description": desc.summary,
            "messages": messages.iter().map(PromptMessage::to_value).collect::<Vec<_>>(),
        }))
    }
}

/// Why a `tools/call` did not produce a result.
enum Failure {
    /// The call itself was wrong: unknown tool, bad arguments.
    Rpc(RpcError),
    /// The tool ran and failed.
    Tool(ToolError),
}

impl From<RpcError> for Failure {
    fn from(error: RpcError) -> Self {
        Failure::Rpc(error)
    }
}

fn tool_error(error: &ToolError) -> Value {
    let mut result = Map::new();
    result.insert(
        "content".into(),
        json!([{ "type": "text", "text": error.message }]),
    );
    if let Some(data) = &error.data {
        result.insert("structuredContent".into(), data.clone());
    }
    result.insert("isError".into(), json!(true));
    Value::Object(result)
}

/// How large an answer is, when that is over the budget.
fn oversized(value: &Value, budget: usize) -> Option<usize> {
    let size = serde_json::to_vec(value).map(|bytes| bytes.len()).ok()?;
    (size > budget).then_some(size)
}

/// One page of a listing. The cursor is the index to resume from, as a decimal string.
fn page(params: &Map<String, Value>, entries: Vec<Value>, key: &str) -> Result<Value, RpcError> {
    let start = match params.get("cursor") {
        None | Some(Value::Null) => 0,
        Some(Value::String(cursor)) => cursor
            .parse::<usize>()
            .map_err(|_| RpcError::invalid_params("`cursor` is not one this server issued"))?,
        Some(_) => return Err(RpcError::invalid_params("`cursor` must be a string")),
    };
    if start > entries.len() {
        return Err(RpcError::invalid_params(
            "`cursor` is not one this server issued",
        ));
    }
    let end = (start + PAGE).min(entries.len());
    let mut result = Map::new();
    result.insert(key.into(), Value::Array(entries[start..end].to_vec()));
    if end < entries.len() {
        result.insert("nextCursor".into(), json!(end.to_string()));
    }
    Ok(Value::Object(result))
}

/// Reads messages on its own thread so that a cancellation reaches [`Cancellations`] while
/// the dispatcher is still inside a long call.
fn spawn_reader(
    mut reader: Box<dyn BufRead + Send>,
    cancellations: Arc<Cancellations>,
) -> Receiver<Result<Incoming, (Option<Id>, RpcError)>> {
    let (sender, receiver): (SyncSender<_>, _) = sync_channel(64);
    std::thread::Builder::new()
        .name("ackee-mcp-reader".into())
        .spawn(move || {
            while let Ok(Some(line)) = jsonrpc::read_line(reader.as_mut()) {
                let message = jsonrpc::decode(&line);
                if let Ok(Incoming::Notification(notification)) = &message
                    && let Some(id) = notification.cancelled_id()
                {
                    cancellations.cancel(id);
                }
                if sender.send(message).is_err() {
                    break;
                }
            }
        })
        .expect("the reader thread could not be started");
    receiver
}

/// Runs the server over one transport until the input ends or the client goes away.
pub fn serve(server: &mut Server, reader: Box<dyn BufRead + Send>) {
    let receiver = spawn_reader(reader, Arc::clone(&server.cancellations));
    for message in receiver {
        match message {
            Ok(incoming) => server.handle(incoming),
            // A message that could not be decoded is answered with the id it carried, or
            // with null when even that could not be read, as JSON-RPC asks.
            Err((id, error)) => {
                server
                    .outbox
                    .send(&jsonrpc::error_response(id.as_ref(), &error));
            }
        }
        if server.outbox.is_closed() {
            break;
        }
    }
}

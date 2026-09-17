//! A scripted client and a tool set to point it at.
//!
//! The protocol tests, the fuzzers and (from Phase 14e) the editor's synthetic client all
//! drive a [`Server`] without a process or a pipe: [`Harness`] hands it messages and collects
//! what it writes, and [`DemoTools`] is a tool set that exercises every parameter type,
//! progress, cancellation, an image result, a failure, resources and a prompt.

use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use crate::desc::{
    Args, Param, ParamType, Permission, PromptDesc, ResourceDesc, ResourceTemplateDesc, ToolDesc,
};
use crate::jsonrpc::{self, Id, Incoming};
use crate::progress::{CallCtx, Cancellations, Outbox};
use crate::server::{Server, ServerInfo};
use crate::toolset::{
    Content, PromptMessage, ResourceContents, ResourceEntry, ToolError, ToolOutput, ToolSet,
};

/// A 1x1 transparent PNG, so an image result carries real bytes.
const PIXEL: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

const SHAPE: &[Param] = &[
    Param::required("kind", ParamType::Enum(&["box", "sphere"]), "Which shape"),
    Param::optional("size", ParamType::Number, "How big, in metres"),
];

/// The demo tool set's table.
pub const DEMO_TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "demo.echo",
        title: "Echo",
        summary: "Returns the text it is given.",
        details: "",
        permission: Permission::Read,
        params: &[
            Param::required("text", ParamType::Text, "What to say back"),
            Param::optional("times", ParamType::COUNT, "How often to repeat it"),
            Param::optional("shout", ParamType::Bool, "Upper-case the answer"),
        ],
        result: "the text.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "demo.describe",
        title: "Describe a shape",
        summary: "Takes the nested and list types the table can express.",
        details: "",
        permission: Permission::Read,
        params: &[
            Param::required("shape", ParamType::Object(SHAPE), "The shape"),
            Param::optional(
                "tags",
                ParamType::Array(&ParamType::Text),
                "Words to file it under",
            ),
            Param::optional("at", ParamType::Path, "Where it lives in the project"),
            Param::optional("extra", ParamType::Any, "Anything else"),
        ],
        result: "the arguments, as structured content.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "demo.slow",
        title: "Count",
        summary: "Counts to a number, one step of progress each.",
        details: "Stops where it is when the call is cancelled.",
        permission: Permission::Run,
        params: &[Param::required(
            "steps",
            ParamType::COUNT,
            "How far to count",
        )],
        result: "how far it got.",
        read_only: true,
        long_running: true,
    },
    ToolDesc {
        name: "demo.forever",
        title: "Count forever",
        summary: "Counts until the call is cancelled.",
        details: "Needs `live`, so the fuzzers, which run without it, cannot start it.",
        permission: Permission::Live,
        params: &[],
        result: "how far it got before the client stopped it.",
        read_only: true,
        long_running: true,
    },
    ToolDesc {
        name: "demo.fail",
        title: "Fail",
        summary: "Always fails, to show what a failed tool looks like.",
        details: "",
        permission: Permission::Read,
        params: &[Param::optional(
            "why",
            ParamType::Text,
            "The message to fail with",
        )],
        result: "nothing; the result carries `isError`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "demo.image",
        title: "Image",
        summary: "Returns a one-pixel PNG, the way a screenshot comes back.",
        details: "",
        permission: Permission::Read,
        params: &[],
        result: "image content.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "demo.write",
        title: "Write",
        summary: "Pretends to change something, so permissions can be tried.",
        details: "",
        permission: Permission::Edit,
        params: &[Param::required("note", ParamType::Text, "What to write")],
        result: "the note.",
        read_only: false,
        long_running: false,
    },
];

const DEMO_RESOURCES: &[ResourceDesc] = &[ResourceDesc {
    uri: "ackee://demo/notes",
    name: "demo notes",
    title: "Demo notes",
    summary: "A fixed resource.",
    mime_type: "text/plain",
}];

const DEMO_TEMPLATES: &[ResourceTemplateDesc] = &[ResourceTemplateDesc {
    uri_template: "ackee://demo/echo/{text}",
    name: "demo echo",
    title: "Demo echo",
    summary: "A resource named after its own text.",
    mime_type: "text/plain",
}];

const DEMO_PROMPTS: &[PromptDesc] = &[PromptDesc {
    name: "demo.greet",
    title: "Greet",
    summary: "Says hello to someone.",
    args: &[Param::required("who", ParamType::Text, "Who to greet")],
}];

/// A tool set with no engine behind it.
#[derive(Debug, Default)]
pub struct DemoTools {
    /// The notes `demo.write` has been given, so a test can see an edit land.
    pub written: Vec<String>,
}

impl ToolSet for DemoTools {
    fn area(&self) -> &'static str {
        "demo"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        DEMO_TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "demo.echo" => {
                let times = args.opt_int("times")?.unwrap_or(1).clamp(0, 64) as usize;
                let text = args.text("text")?.repeat(times);
                Ok(ToolOutput::text(if args.bool("shout", false)? {
                    text.to_uppercase()
                } else {
                    text
                }))
            }
            "demo.describe" => Ok(ToolOutput::json(json!({
                "shape": args.object("shape")?,
                "tags": args.array("tags")?,
                "at": args.opt_text("at")?,
                "extra": args.value("extra")?,
            }))),
            "demo.slow" => {
                let steps = args.int("steps")?.clamp(0, 1_000) as u64;
                let mut done = 0;
                while done < steps {
                    ctx.check_cancelled()?;
                    done += 1;
                    ctx.progress(done as f64, Some(steps as f64), "counting");
                }
                Ok(ToolOutput::json(json!({ "counted": done })))
            }
            "demo.forever" => {
                let mut done: u64 = 0;
                while !ctx.is_cancelled() {
                    done += 1;
                    if done.is_multiple_of(4096) {
                        ctx.progress(done as f64, None, "counting");
                    }
                }
                Ok(ToolOutput::json(json!({ "counted": done })))
            }
            "demo.fail" => Err(ToolError::new(
                args.opt_text("why")?.unwrap_or("demo.fail always fails"),
            )
            .with_data(json!({ "tool": desc.name }))),
            "demo.image" => {
                Ok(ToolOutput::text("one pixel").with(Content::image(PIXEL, "image/png")))
            }
            "demo.write" => {
                let note = args.text("note")?.to_string();
                self.written.push(note.clone());
                Ok(ToolOutput::json(json!({ "wrote": note })))
            }
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }

    fn resource_descs(&self) -> &'static [ResourceDesc] {
        DEMO_RESOURCES
    }

    fn resources(&mut self) -> Vec<ResourceEntry> {
        self.written
            .iter()
            .enumerate()
            .map(|(index, note)| {
                ResourceEntry::new(format!("ackee://demo/note/{index}"), note, "text/plain")
            })
            .collect()
    }

    fn resource_templates(&self) -> &'static [ResourceTemplateDesc] {
        DEMO_TEMPLATES
    }

    fn read_resource(&mut self, uri: &str) -> Option<Result<Vec<ResourceContents>, ToolError>> {
        if uri == "ackee://demo/notes" {
            let body = self.written.join("\n");
            return Some(Ok(vec![ResourceContents::text(uri, "text/plain", body)]));
        }
        if let Some(text) = uri.strip_prefix("ackee://demo/echo/") {
            return Some(Ok(vec![ResourceContents::text(uri, "text/plain", text)]));
        }
        None
    }

    fn prompts(&self) -> &'static [PromptDesc] {
        DEMO_PROMPTS
    }

    fn get_prompt(
        &mut self,
        _desc: &'static PromptDesc,
        args: &Map<String, Value>,
    ) -> Result<Vec<PromptMessage>, ToolError> {
        let who = args.get("who").and_then(Value::as_str).unwrap_or("world");
        Ok(vec![PromptMessage::user(format!("Say hello to {who}."))])
    }
}

/// A writer that keeps everything in memory, so a test can read what the server wrote.
#[derive(Debug, Clone, Default)]
pub struct Recorder(Arc<Mutex<Vec<u8>>>);

impl Recorder {
    /// Takes the messages written since the last call, one per line.
    ///
    /// A message is written as its JSON and then its newline, so a reader on another thread
    /// can arrive in between; anything after the last newline is left for the next call.
    pub fn take(&self) -> Vec<Value> {
        let mut buffer = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let Some(end) = buffer.iter().rposition(|byte| *byte == b'\n') else {
            return Vec::new();
        };
        let complete: Vec<u8> = buffer.drain(..=end).collect();
        String::from_utf8_lossy(&complete)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("the server wrote invalid JSON"))
            .collect()
    }
}

impl Write for Recorder {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A client that speaks to a [`Server`] in the same thread.
#[derive(Debug)]
pub struct Harness {
    pub server: Server,
    recorder: Recorder,
    cancellations: Arc<Cancellations>,
    next_id: i64,
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}

impl Harness {
    /// A server with [`DemoTools`] and every permission.
    pub fn new() -> Self {
        Self::with(Box::new(DemoTools::default()), Permission::ALL.to_vec())
    }

    pub fn with(set: Box<dyn ToolSet>, allow: Vec<Permission>) -> Self {
        Self::with_sets(vec![set], allow)
    }

    /// A server whose areas are registered by `register`, the way `ackee mcp` builds one.
    pub fn sets(register: impl FnOnce(&mut Server), allow: Vec<Permission>) -> Self {
        let mut harness = Self::with_sets(Vec::new(), allow);
        register(&mut harness.server);
        harness
    }

    /// A server with several areas registered.
    pub fn with_sets(sets: Vec<Box<dyn ToolSet>>, allow: Vec<Permission>) -> Self {
        let recorder = Recorder::default();
        let cancellations = Arc::new(Cancellations::default());
        let outbox = Outbox::new(Box::new(recorder.clone()));
        let mut server = Server::new(
            ServerInfo {
                instructions: "A demo server.".into(),
                ..ServerInfo::default()
            },
            outbox,
            Arc::clone(&cancellations),
        );
        for set in sets {
            server.add(set);
        }
        server.set_allowed(allow);
        Self {
            server,
            recorder,
            cancellations,
            next_id: 1,
        }
    }

    /// Everything the server has written since the last read.
    pub fn drain(&self) -> Vec<Value> {
        self.recorder.take()
    }

    /// Feeds one raw line, as a client's bytes would arrive, and returns what came back.
    pub fn line(&mut self, line: &str) -> Vec<Value> {
        match jsonrpc::decode(line) {
            Ok(incoming) => self.server.handle(incoming),
            Err((id, error)) => self
                .server
                .outbox()
                .send(&jsonrpc::error_response(id.as_ref(), &error)),
        }
        self.drain()
    }

    /// Sends a request and returns every message the server wrote, the answer last.
    pub fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.server.handle(Incoming::Request(jsonrpc::Request {
            id: Id::Number(id),
            method: method.into(),
            params: params.as_object().cloned().unwrap_or_default(),
        }));
        self.drain()
    }

    /// Sends a request and returns its answer, failing if none came.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.send(method, params)
            .pop()
            .unwrap_or_else(|| panic!("`{method}` was not answered"))
    }

    /// The `result` of a request, failing if it came back as an error.
    pub fn result(&mut self, method: &str, params: Value) -> Value {
        let answer = self.request(method, params);
        match answer.get("result") {
            Some(result) => result.clone(),
            None => panic!("`{method}` failed: {answer}"),
        }
    }

    pub fn notify(&mut self, method: &str, params: Value) -> Vec<Value> {
        if let Some(id) = params
            .get("requestId")
            .and_then(crate::jsonrpc::Id::from_value)
            && method == "notifications/cancelled"
        {
            self.cancellations.cancel(id);
        }
        self.server
            .handle(Incoming::Notification(jsonrpc::Notification {
                method: method.into(),
                params: params.as_object().cloned().unwrap_or_default(),
            }));
        self.drain()
    }

    /// Runs the handshake and returns the `initialize` result.
    pub fn initialize(&mut self) -> Value {
        let result = self.result(
            "initialize",
            json!({
                "protocolVersion": crate::PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "harness", "version": "1" },
            }),
        );
        self.notify("notifications/initialized", json!({}));
        result
    }

    /// Calls a tool and returns its result (which may be a failure, with `isError`).
    pub fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.result(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )
    }

    /// The id the next request will use, for cancelling it.
    pub fn next_id(&self) -> Id {
        Id::Number(self.next_id)
    }

    /// Marks a request cancelled before it runs, the way the reader thread does.
    pub fn cancel(&self, id: Id) {
        self.cancellations.cancel(id);
    }
}

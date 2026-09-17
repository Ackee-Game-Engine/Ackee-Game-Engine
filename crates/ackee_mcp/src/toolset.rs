//! What an engine area implements to appear on the protocol: its tools, its resources and
//! its prompts, plus the values a call hands back.

use serde_json::{Map, Value, json};

use crate::base64;
use crate::desc::{Args, PromptDesc, ResourceDesc, ResourceTemplateDesc, ToolDesc};
use crate::progress::CallCtx;

/// A tool that failed. It comes back as a result with `isError: true`, not as a JSON-RPC
/// error: the call reached the handler and the assistant is meant to read the message and
/// try something else.
#[derive(Debug, Clone)]
pub struct ToolError {
    pub message: String,
    /// Structured detail, such as a compiler's diagnostics or a graph's failing node.
    pub data: Option<Value>,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// The error a long-running tool returns when the client cancelled it.
    pub fn cancelled() -> Self {
        Self::new("cancelled")
    }
}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for ToolError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

/// An argument a handler asked for that the table does not declare is a fault in the server,
/// not in the call; it reaches the client as the tool failing, with the message saying so.
impl From<crate::jsonrpc::RpcError> for ToolError {
    fn from(error: crate::jsonrpc::RpcError) -> Self {
        Self {
            message: error.message,
            data: error.data,
        }
    }
}

impl From<std::io::Error> for ToolError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// One block of a tool's answer.
#[derive(Debug, Clone)]
pub enum Content {
    Text(String),
    /// An image, base64-encoded. Screenshots come back this way.
    Image {
        data: String,
        mime_type: String,
    },
}

impl Content {
    pub fn image(bytes: &[u8], mime_type: impl Into<String>) -> Self {
        Content::Image {
            data: base64::encode(bytes),
            mime_type: mime_type.into(),
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Content::Text(text) => json!({ "type": "text", "text": text }),
            Content::Image { data, mime_type } => {
                json!({ "type": "image", "data": data, "mimeType": mime_type })
            }
        }
    }
}

/// What a tool hands back: blocks for a reader and, where there is one, the same answer as
/// structured JSON.
#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    pub content: Vec<Content>,
    pub structured: Option<Value>,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text(text.into())],
            structured: None,
        }
    }

    /// A structured answer. The JSON is also rendered as text, because clients that do not
    /// read `structuredContent` would otherwise see an empty result.
    pub fn json(value: Value) -> Self {
        let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
        Self {
            content: vec![Content::Text(text)],
            structured: Some(value),
        }
    }

    pub fn with(mut self, content: Content) -> Self {
        self.content.push(content);
        self
    }

    pub fn to_value(&self) -> Value {
        let content: Vec<Value> = self.content.iter().map(Content::to_value).collect();
        let mut object = Map::new();
        object.insert("content".into(), Value::Array(content));
        if let Some(structured) = &self.structured {
            object.insert("structuredContent".into(), structured.clone());
        }
        object.insert("isError".into(), json!(false));
        Value::Object(object)
    }
}

/// One resource in a `resources/list` answer. Fixed resources come from a
/// [`ResourceDesc`]; this is the owned form an area builds at runtime, for families such as
/// `ackee://assets/<path>`.
#[derive(Debug, Clone)]
pub struct ResourceEntry {
    pub uri: String,
    pub name: String,
    pub title: String,
    pub summary: String,
    pub mime_type: String,
}

impl ResourceEntry {
    pub fn new(uri: impl Into<String>, name: impl Into<String>, mime_type: &str) -> Self {
        let name = name.into();
        Self {
            uri: uri.into(),
            title: name.clone(),
            name,
            summary: String::new(),
            mime_type: mime_type.into(),
        }
    }

    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    pub fn to_value(&self) -> Value {
        json!({
            "uri": self.uri,
            "name": self.name,
            "title": self.title,
            "description": self.summary,
            "mimeType": self.mime_type,
        })
    }
}

/// The body of a resource.
#[derive(Debug, Clone)]
pub struct ResourceContents {
    pub uri: String,
    pub mime_type: String,
    pub body: ResourceBody,
}

#[derive(Debug, Clone)]
pub enum ResourceBody {
    Text(String),
    Blob(Vec<u8>),
}

impl ResourceContents {
    pub fn text(uri: impl Into<String>, mime_type: &str, text: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            mime_type: mime_type.into(),
            body: ResourceBody::Text(text.into()),
        }
    }

    pub fn blob(uri: impl Into<String>, mime_type: &str, bytes: Vec<u8>) -> Self {
        Self {
            uri: uri.into(),
            mime_type: mime_type.into(),
            body: ResourceBody::Blob(bytes),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("uri".into(), json!(self.uri));
        object.insert("mimeType".into(), json!(self.mime_type));
        match &self.body {
            ResourceBody::Text(text) => {
                object.insert("text".into(), json!(text));
            }
            ResourceBody::Blob(bytes) => {
                object.insert("blob".into(), json!(base64::encode(bytes)));
            }
        }
        Value::Object(object)
    }
}

/// One message of a prompt.
#[derive(Debug, Clone)]
pub struct PromptMessage {
    pub role: &'static str,
    pub text: String,
}

impl PromptMessage {
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: "user",
            text: text.into(),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "role": self.role,
            "content": { "type": "text", "text": self.text },
        })
    }
}

/// One engine area's tools, resources and prompts.
///
/// A tool set is only ever touched from the dispatcher thread, so it need not be `Send`: the
/// editor core it wraps is not.
pub trait ToolSet {
    /// The name the area is known by in logs and in the book, such as `scene`.
    fn area(&self) -> &'static str;

    /// The area's tools. Always the same table, which is what keeps the schema, the handlers
    /// and the book's reference from drifting.
    fn tools(&self) -> &'static [ToolDesc];

    /// Runs one of the area's tools. `desc` is the entry from [`ToolSet::tools`], and `args`
    /// has already been checked against it.
    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError>;

    /// The area's fixed resources.
    fn resource_descs(&self) -> &'static [ResourceDesc] {
        &[]
    }

    /// Resources the area only knows at runtime, such as one entry per asset.
    fn resources(&mut self) -> Vec<ResourceEntry> {
        Vec::new()
    }

    fn resource_templates(&self) -> &'static [ResourceTemplateDesc] {
        &[]
    }

    /// Reads one resource. `None` means the URI is not this area's, so the server tries the
    /// next tool set.
    fn read_resource(&mut self, uri: &str) -> Option<Result<Vec<ResourceContents>, ToolError>> {
        let _ = uri;
        None
    }

    fn prompts(&self) -> &'static [PromptDesc] {
        &[]
    }

    /// Builds one of the area's prompts. `args` has been checked against `desc`.
    fn get_prompt(
        &mut self,
        desc: &'static PromptDesc,
        args: &Map<String, Value>,
    ) -> Result<Vec<PromptMessage>, ToolError> {
        let _ = args;
        Err(ToolError::new(format!("`{}` has no handler", desc.name)))
    }
}

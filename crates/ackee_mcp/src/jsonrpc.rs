//! JSON-RPC 2.0: message types, the error codes and newline-delimited framing.
//!
//! MCP's stdio transport is one JSON object per line, so a message is decoded from a single
//! line and encoded back the same way. Batches (arrays of messages) were dropped from the
//! protocol in 2025-06-18 and are refused here.

use std::fmt;
use std::io::{self, BufRead, Write};

use serde_json::{Map, Value, json};

/// The JSON-RPC version every message carries.
pub const VERSION: &str = "2.0";

/// Invalid JSON.
pub const PARSE_ERROR: i64 = -32700;
/// Well-formed JSON that is not a valid request.
pub const INVALID_REQUEST: i64 = -32600;
/// No handler for the method.
pub const METHOD_NOT_FOUND: i64 = -32601;
/// The parameters do not match the method's schema.
pub const INVALID_PARAMS: i64 = -32602;
/// The handler failed for a reason that is not the caller's fault.
pub const INTERNAL_ERROR: i64 = -32603;
/// A call arrived before `initialize` finished.
pub const NOT_INITIALIZED: i64 = -32002;

/// A request id. JSON-RPC allows a string, a number or null; MCP forbids null.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Id {
    Number(i64),
    Text(String),
}

impl Id {
    /// Reads an id from a request's `id` field. `None` for null and every other type.
    pub fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => number.as_i64().map(Id::Number),
            Value::String(text) => Some(Id::Text(text.clone())),
            _ => None,
        }
    }

    pub fn to_value(&self) -> Value {
        match self {
            Id::Number(number) => json!(number),
            Id::Text(text) => json!(text),
        }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Id::Number(number) => write!(f, "{number}"),
            Id::Text(text) => write!(f, "{text:?}"),
        }
    }
}

/// An error to answer a request with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn parse_error(message: impl Into<String>) -> Self {
        Self::new(PARSE_ERROR, message)
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(INVALID_REQUEST, message)
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("unknown method `{method}`"))
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }

    pub fn not_initialized() -> Self {
        Self::new(
            NOT_INITIALIZED,
            "the server has not been initialized: send `initialize` first",
        )
    }

    pub fn to_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("code".into(), json!(self.code));
        object.insert("message".into(), json!(self.message));
        if let Some(data) = &self.data {
            object.insert("data".into(), data.clone());
        }
        Value::Object(object)
    }
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

/// A call that expects an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub id: Id,
    pub method: String,
    pub params: Map<String, Value>,
}

/// A call that expects no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub method: String,
    pub params: Map<String, Value>,
}

impl Notification {
    /// The token of a `notifications/cancelled` message, or `None` for anything else.
    pub fn cancelled_id(&self) -> Option<Id> {
        if self.method != "notifications/cancelled" {
            return None;
        }
        self.params.get("requestId").and_then(Id::from_value)
    }
}

/// A decoded message. The server never sends requests, but a client's answer to one is
/// accepted and ignored rather than treated as a protocol error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Request(Request),
    Notification(Notification),
    Response(Id),
}

/// Decodes one line. The error carries the id to answer with, when the message had one that
/// could be read; a notification's failure has no id and is dropped by the caller.
pub fn decode(line: &str) -> Result<Incoming, (Option<Id>, RpcError)> {
    let value: Value = serde_json::from_str(line)
        .map_err(|error| (None, RpcError::parse_error(error.to_string())))?;
    let object = match value {
        Value::Object(object) => object,
        Value::Array(_) => {
            return Err((
                None,
                RpcError::invalid_request("batches are not supported: send one message per line"),
            ));
        }
        _ => {
            return Err((
                None,
                RpcError::invalid_request("a message must be a JSON object"),
            ));
        }
    };

    // The id is read before anything else so that a malformed request can still be answered.
    let id = match object.get("id") {
        None => None,
        Some(Value::Null) => {
            return Err((None, RpcError::invalid_request("`id` must not be null")));
        }
        Some(value) => match Id::from_value(value) {
            Some(id) => Some(id),
            None => {
                return Err((
                    None,
                    RpcError::invalid_request("`id` must be a string or a number"),
                ));
            }
        },
    };

    if object.get("jsonrpc").and_then(Value::as_str) != Some(VERSION) {
        return Err((
            id,
            RpcError::invalid_request(format!("`jsonrpc` must be \"{VERSION}\"")),
        ));
    }

    let method = match object.get("method") {
        None => {
            // A result or an error: the answer to a request we sent.
            return match id {
                Some(id) if object.contains_key("result") || object.contains_key("error") => {
                    Ok(Incoming::Response(id))
                }
                id => Err((
                    id,
                    RpcError::invalid_request("a message needs `method`, `result` or `error`"),
                )),
            };
        }
        Some(Value::String(method)) => method.clone(),
        Some(_) => {
            return Err((id, RpcError::invalid_request("`method` must be a string")));
        }
    };

    let params = match object.get("params") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(params)) => params.clone(),
        Some(_) => {
            return Err((id, RpcError::invalid_params("`params` must be an object")));
        }
    };

    Ok(match id {
        Some(id) => Incoming::Request(Request { id, method, params }),
        None => Incoming::Notification(Notification { method, params }),
    })
}

/// A successful answer.
pub fn response(id: &Id, result: Value) -> Value {
    json!({ "jsonrpc": VERSION, "id": id.to_value(), "result": result })
}

/// A failed answer. Without an id the answer carries null, as JSON-RPC requires when the id
/// could not be read.
pub fn error_response(id: Option<&Id>, error: &RpcError) -> Value {
    json!({
        "jsonrpc": VERSION,
        "id": id.map_or(Value::Null, Id::to_value),
        "error": error.to_value(),
    })
}

/// A message that expects no answer.
pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": VERSION, "method": method, "params": params })
}

/// Writes one message and the newline that ends it, then flushes.
pub fn write_message(writer: &mut dyn Write, message: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, message)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Reads the next non-blank line. Returns `None` at end of input.
pub fn read_line(reader: &mut dyn BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if !line.trim().is_empty() {
            return Ok(Some(line));
        }
    }
}

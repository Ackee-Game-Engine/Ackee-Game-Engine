//! Writing messages out, progress notifications and cancellation.
//!
//! The dispatcher runs one call at a time, so a `notifications/cancelled` for the call in
//! flight would sit in the queue until that call finished — too late to be of any use. The
//! reader thread therefore records cancelled ids in [`Cancellations`] the moment they arrive,
//! and a long-running tool watches [`CallCtx::is_cancelled`].

use std::collections::BTreeSet;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::jsonrpc::{self, Id};
use crate::toolset::ToolError;

/// The write end of the transport, shared by the dispatcher and anything that streams.
#[derive(Clone)]
pub struct Outbox {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    closed: Arc<AtomicBool>,
}

impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Outbox")
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl Outbox {
    pub fn new(writer: Box<dyn Write + Send>) -> Self {
        Self {
            writer: Arc::new(Mutex::new(writer)),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// True once a write failed, which means the client is gone and the loop should end.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    pub fn send(&self, message: &Value) {
        if self.is_closed() {
            return;
        }
        let mut writer = self
            .writer
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if jsonrpc::write_message(writer.as_mut(), message).is_err() {
            self.closed.store(true, Ordering::Relaxed);
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(&jsonrpc::notification(method, params));
    }
}

/// The ids of calls the client has asked to stop.
#[derive(Debug, Default)]
pub struct Cancellations {
    ids: Mutex<BTreeSet<Id>>,
}

impl Cancellations {
    pub fn cancel(&self, id: Id) {
        self.ids
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id);
    }

    pub fn is_cancelled(&self, id: &Id) -> bool {
        self.ids
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(id)
    }

    /// Forgets an id once its call has ended, so a later call cannot inherit it.
    pub fn forget(&self, id: &Id) -> bool {
        self.ids
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(id)
    }
}

/// What a running tool can reach: progress, cancellation and the call's own id.
#[derive(Debug)]
pub struct CallCtx<'a> {
    outbox: &'a Outbox,
    cancellations: &'a Cancellations,
    id: Id,
    /// The client's `_meta.progressToken`, when it asked for progress.
    token: Option<Value>,
}

impl<'a> CallCtx<'a> {
    pub fn new(
        outbox: &'a Outbox,
        cancellations: &'a Cancellations,
        id: Id,
        token: Option<Value>,
    ) -> Self {
        Self {
            outbox,
            cancellations,
            id,
            token,
        }
    }

    pub fn id(&self) -> &Id {
        &self.id
    }

    /// Sends one step of progress. Does nothing when the client did not ask for it.
    pub fn progress(&self, done: f64, total: Option<f64>, message: &str) {
        let Some(token) = &self.token else {
            return;
        };
        let mut params = serde_json::Map::new();
        params.insert("progressToken".into(), token.clone());
        params.insert("progress".into(), json!(done));
        if let Some(total) = total {
            params.insert("total".into(), json!(total));
        }
        if !message.is_empty() {
            params.insert("message".into(), json!(message));
        }
        self.outbox
            .notify("notifications/progress", Value::Object(params));
    }

    /// One line of progress without a count, for a tool that only knows what it is doing.
    pub fn step(&self, message: &str) {
        self.progress(0.0, None, message);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancellations.is_cancelled(&self.id) || self.outbox.is_closed()
    }

    /// `Err` once the client has cancelled, for `?` inside a loop.
    pub fn check_cancelled(&self) -> Result<(), ToolError> {
        if self.is_cancelled() {
            Err(ToolError::cancelled())
        } else {
            Ok(())
        }
    }

    pub fn outbox(&self) -> &Outbox {
        self.outbox
    }
}

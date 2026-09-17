//! The Model Context Protocol server: `ackee mcp`.
//!
//! An assistant — Claude Code or any other MCP client — speaks JSON-RPC 2.0 over stdio to a
//! server that wraps the headless editor core, the CLI, the player and the reflection
//! registry, so it can read and edit scenes and assets, write gameplay in C++, Rust or
//! graphs, build and hot-reload it, run replays, take screenshots, read profiles and logs,
//! and drive an editor or game that is already running.
//!
//! Phase 14 builds this crate up in steps. So far:
//! - [`jsonrpc`]: the wire format — messages, ids, error codes and newline-delimited framing.
//! - [`desc`]: the description table. One `&'static [ToolDesc]` per engine area generates the
//!   JSON Schema clients see, the arguments handlers may read and the book's reference, so
//!   the three cannot drift.
//! - [`toolset`]: [`ToolSet`], what an engine area implements, and the values a call returns.
//! - [`server`]: the handshake, the method table, paging, permissions and the reader and
//!   dispatcher threads.
//! - [`progress`]: writing messages out, `notifications/progress` and cancellation. The
//!   reader records a cancelled id at once, so a long call can see it while it runs.
//! - [`logging`]: `logging/setLevel` and log notifications fed from the engine's `LogBuffer`.
//! - [`bridge`]: the socket a running editor or player listens on, the token file that
//!   says where to find it, and the relay `ackee mcp --attach` runs between stdio and it.
//! - [`session`] and [`paths`]: the project open in a headless editor that every area's
//!   tools share, and the sandbox that keeps their paths inside it.
//! - [`tools`]: the engine's own tool sets, one module per area.
//! - [`testing`]: a scripted client and a demo tool set, shared by the tests and the fuzzers.
//! - [`fuzzing`]: fuzz targets for the decoder and for a whole `tools/call`.
//!
//! The editor core the tool sets wrap is not `Send`, so one dispatcher thread owns
//! everything; there is no async runtime and no `unsafe`.

#![forbid(unsafe_code)]

pub mod base64;
pub mod bridge;
pub mod desc;
pub mod diagnostics;
pub mod fuzzing;
pub mod jsonrpc;
pub mod logging;
pub mod paths;
pub mod progress;
pub mod scaffold;
pub mod server;
pub mod session;
pub mod testing;
pub mod tools;
pub mod toolset;
pub mod value;

pub use desc::{Param, ParamType, Permission, PromptDesc, ResourceDesc, ToolDesc};
pub use jsonrpc::{Id, RpcError};
pub use progress::{CallCtx, Cancellations, Outbox};
pub use server::{Server, ServerInfo, serve};
pub use session::{Session, SessionOptions};
pub use toolset::{Content, ResourceContents, ToolError, ToolOutput, ToolSet};

/// The protocol version the server speaks. Pinned when Phase 14 started; a client that asks
/// for one of [`SUPPORTED_PROTOCOL_VERSIONS`] gets that one instead.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Every version the server can speak, newest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// The book's tool reference, generated from the description table so it cannot drift from
/// what `tools/list` says.
pub fn reference(tools: &[&'static ToolDesc]) -> String {
    let mut text = String::new();
    let mut area = "";
    for tool in tools {
        let this = tool.name.split('.').next().unwrap_or(tool.name);
        if this != area {
            area = this;
            text.push_str(&format!("## `{area}`\n\n"));
        }
        text.push_str(&tool.reference());
        text.push('\n');
    }
    text
}

//! The live link's editor side (Phase 24j): a tool beside the editor — the Blender add-on in
//! `tools/blender/`, or anything that can open a socket — sends a model, and the editor
//! imports it where it already stands.
//!
//! Written from the protocol page, `docs/book/src/reference/live-link.md`, and from nothing
//! else: the add-on is GPL and the engine is not, and a documented protocol is what keeps the
//! two apart. In short, one request per connection: `ACKL`, a little-endian `u32` length, a
//! JSON header, then the files' bytes in the header's order; the answer comes back in the same
//! framing and the connection closes.
//!
//! The threads are the MCP bridge's (`crates/ackee_mcp/src/bridge.rs`). A listener thread
//! accepts connections and hands each to a thread of its own, which reads the request with
//! limits and a timeout and checks everything that can be checked without the editor: the
//! token, the name, the folder and every path. Only a request that passes reaches the editor's
//! thread, queued, and [`LiveLink::poll`] imports it between frames, so the window never waits
//! on a socket and an import never sees a half-drawn frame.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::ModelSettings;
use serde_json::{Value, json};

use crate::editor::Editor;
use crate::history::Edit;
use crate::import::{ImportRecord, Output, Step, run_step};

/// Where a running editor says how to reach its live link, under the project.
pub const ENDPOINT_FILE: &str = ".ackee/livelink.json";
/// Where what arrives is kept, a folder per model name, under the project.
pub const RECEIVED_DIR: &str = ".ackee/livelink";
/// The protocol version this editor speaks.
pub const VERSION: u64 = 1;
/// The four bytes every request and answer starts with.
pub const MAGIC: [u8; 4] = *b"ACKL";
/// The longest header a request may have, in bytes.
pub const MAX_HEADER: usize = 65_536;
/// The most a request's files may hold together, in bytes.
pub const MAX_PAYLOAD: u64 = 1 << 30;
/// The folder under the asset directory a request that names none goes into.
pub const DEFAULT_FOLDER: &str = "live_link";
/// What a request with the wrong token is told, in the protocol page's words.
pub const WRONG_TOKEN: &str = "the token does not match .ackee/livelink.json";

/// How long a connection may go without sending before it is given up on, and how long an
/// answer may take to write.
const IDLE: Duration = Duration::from_secs(30);
/// How often the listener looks for a connection and for being told to stop.
const ACCEPT_POLL: Duration = Duration::from_millis(20);

/// What `.ackee/livelink.json` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub project: PathBuf,
}

impl Endpoint {
    fn to_json(&self) -> String {
        let value = json!({
            "version": VERSION,
            "port": self.port,
            "token": self.token,
            "pid": self.pid,
            "project": self.project.to_string_lossy().replace('\\', "/"),
        });
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
    }

    /// Reads the file a running editor wrote into `project`.
    pub fn read(project: &Path) -> Result<Self, String> {
        let path = project.join(ENDPOINT_FILE);
        let text = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "cannot read `{}`: {error} (turn on Edit > Preferences > Live link, or start \
                 `ackee edit --live-link`)",
                path.display()
            )
        })?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("`{}` is not JSON: {error}", path.display()))?;
        Ok(Self {
            port: value["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .ok_or_else(|| format!("`{}` has no `port`", path.display()))?,
            token: value["token"]
                .as_str()
                .ok_or_else(|| format!("`{}` has no `token`", path.display()))?
                .to_owned(),
            pid: value["pid"].as_u64().unwrap_or(0) as u32,
            project: project.to_path_buf(),
        })
    }
}

/// A token no one else can read or guess: 128 bits from the standard library's randomly keyed
/// hasher, which draws its keys from the operating system, mixed with the clock.
fn fresh_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let mut token = String::with_capacity(32);
    for round in 0..2u8 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(now);
        hasher.write_u32(std::process::id());
        hasher.write_u8(round);
        token.push_str(&format!("{:016x}", hasher.finish()));
    }
    token
}

/// A message in the protocol's framing: `ACKL`, the length as a little-endian `u32`, the bytes.
pub fn frame(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Reads one framed message of at most `max` bytes.
pub fn read_frame(reader: &mut impl Read, max: usize) -> Result<Vec<u8>, String> {
    let mut head = [0u8; 8];
    reader
        .read_exact(&mut head)
        .map_err(|e| format!("the request ended before its header: {e}"))?;
    if head[..4] != MAGIC {
        return Err("not a live link request: it does not start with ACKL".into());
    }
    let length = u32::from_le_bytes(head[4..].try_into().expect("four bytes")) as usize;
    if length > max {
        return Err(format!(
            "the header is {length} bytes, more than the {max} a request may have"
        ));
    }
    let mut payload = vec![0u8; length];
    reader
        .read_exact(&mut payload)
        .map_err(|e| format!("the request ended inside its header: {e}"))?;
    Ok(payload)
}

/// Whether `name` can name a model: letters, digits, `_`, `-`, `.` and spaces, and not only
/// dots, which as a folder name would leave the folder it is kept in.
pub fn check_name(name: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' ');
    if name.trim().is_empty() || !name.chars().all(allowed) || name.chars().all(|c| c == '.') {
        return Err(format!(
            "`{name}` cannot name a model: use letters, digits, spaces, _ - and ."
        ));
    }
    if name != name.trim() {
        return Err(format!(
            "`{name}` cannot name a model: it begins or ends with a space"
        ));
    }
    Ok(())
}

/// A relative path with forward slashes, every part a real name: no `..`, no `.`, no empty
/// part, no drive and no backslash. What is left can only be below the folder it is joined to.
fn is_relative_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The folder a request names, checked: under the asset directory, forward slashes, the
/// default when it names none. Slashes at either end are dropped.
pub fn check_folder(folder: Option<&str>) -> Result<String, String> {
    let folder = folder.unwrap_or("").trim_matches('/');
    if folder.is_empty() {
        return Ok(DEFAULT_FOLDER.into());
    }
    match is_relative_path(folder) {
        true => Ok(folder.to_owned()),
        false => Err(format!(
            "`{folder}` is not a folder inside the asset directory"
        )),
    }
}

/// A file's path in a request, checked: relative, forward slashes and no `..`.
pub fn check_path(path: &str) -> Result<(), String> {
    match is_relative_path(path) {
        true => Ok(()),
        false => Err(format!(
            "`{path}` is not a relative path with forward slashes and no `..`"
        )),
    }
}

/// Compares two tokens in time that does not depend on where they differ.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A send that passed every check, with its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveLinkSend {
    pub name: String,
    /// Under the asset directory, forward slashes.
    pub folder: String,
    pub place: bool,
    /// Relative paths and bytes, the model first.
    pub files: Vec<(String, Vec<u8>)>,
}

/// What the header of a request asks for, checked, before its files are read.
struct Header {
    send: LiveLinkSend,
    sizes: Vec<u64>,
}

/// Reads and checks a header. An error is the protocol's answer, and says how many bytes of
/// files follow, so they can be read and dropped before it is sent.
fn parse_header(bytes: &[u8], token: &str) -> Result<Header, (String, u64)> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| (format!("the header is not JSON: {e}"), 0))?;
    let mut sizes = Vec::new();
    let mut paths = Vec::new();
    for entry in value["files"].as_array().into_iter().flatten() {
        let (Some(path), Some(size)) = (entry["path"].as_str(), entry["size"].as_u64()) else {
            return Err((
                "every file in the header needs a `path` and a `size`".into(),
                0,
            ));
        };
        paths.push(path.to_owned());
        sizes.push(size);
    }
    let total = sizes
        .iter()
        .try_fold(0u64, |sum, size| sum.checked_add(*size))
        .unwrap_or(u64::MAX);
    if total > MAX_PAYLOAD {
        // Too much to read and drop: the answer goes back at once.
        return Err((
            format!("the files come to {total} bytes, more than the {MAX_PAYLOAD} a send may hold"),
            0,
        ));
    }
    let refuse = |message: String| (message, total);
    match value["version"].as_u64() {
        Some(VERSION) => {}
        Some(other) => {
            return Err(refuse(format!(
                "this editor speaks live link version {VERSION}, not version {other}"
            )));
        }
        None => return Err(refuse("the header has no `version`".into())),
    }
    let sent = value["token"].as_str().unwrap_or_default();
    if !same_token(sent, token) {
        return Err(refuse(WRONG_TOKEN.into()));
    }
    let name = value["name"]
        .as_str()
        .ok_or_else(|| refuse("the header has no `name`".into()))?;
    check_name(name).map_err(refuse)?;
    let folder = match &value["folder"] {
        Value::Null => check_folder(None),
        Value::String(folder) => check_folder(Some(folder)),
        _ => Err("`folder` must be a string".into()),
    }
    .map_err(refuse)?;
    if paths.is_empty() {
        return Err(refuse("the header lists no files".into()));
    }
    for path in &paths {
        check_path(path).map_err(refuse)?;
    }
    if !paths[0].to_lowercase().ends_with(".glb") {
        return Err(refuse(format!(
            "the first file is the model and must be a .glb, not `{}`",
            paths[0]
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    if let Some(twice) = paths.iter().find(|p| !seen.insert(p.to_lowercase())) {
        return Err(refuse(format!("`{twice}` is listed twice")));
    }
    Ok(Header {
        send: LiveLinkSend {
            name: name.to_owned(),
            folder,
            place: value["place"].as_bool().unwrap_or(false),
            files: paths.into_iter().map(|p| (p, Vec::new())).collect(),
        },
        sizes,
    })
}

/// A request that reached the editor's thread, and the connection to answer on.
struct Pending {
    send: LiveLinkSend,
    stream: TcpStream,
}

/// Sends an answer in the protocol's framing and closes the connection.
///
/// Only the writing half is shut, so the answer reaches the client before the connection
/// goes; closing both at once discards it on some systems.
fn answer(mut stream: TcpStream, value: &Value) {
    let _ = stream.set_write_timeout(Some(IDLE));
    let _ = stream.write_all(&frame(value.to_string().as_bytes()));
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

fn refusal(error: &str) -> Value {
    json!({ "ok": false, "error": error })
}

/// Reads one request off a connection, on its own thread, and queues it for the editor or
/// answers it with what was wrong.
fn serve(mut stream: TcpStream, token: &str, queue: &Sender<Pending>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(IDLE));
    let header = match read_frame(&mut stream, MAX_HEADER) {
        Ok(header) => header,
        Err(error) => return answer(stream, &refusal(&error)),
    };
    let header = match parse_header(&header, token) {
        Ok(header) => header,
        Err((error, following)) => {
            // The client writes everything before it reads, so what it sent is read and
            // dropped first, or it would never see why it was refused.
            let _ = std::io::copy(&mut (&mut stream).take(following), &mut std::io::sink());
            return answer(stream, &refusal(&error));
        }
    };
    let Header { mut send, sizes } = header;
    for ((path, bytes), size) in send.files.iter_mut().zip(sizes) {
        let mut data = Vec::new();
        match (&mut stream).take(size).read_to_end(&mut data) {
            Ok(read) if read as u64 == size => *bytes = data,
            _ => {
                return answer(
                    stream,
                    &refusal(&format!("the request ended inside `{path}`")),
                );
            }
        }
    }
    let _ = queue.send(Pending { send, stream });
}

/// The live link: listening while it lives, and gone, with its endpoint file, when dropped.
pub struct LiveLink {
    endpoint: Endpoint,
    incoming: Receiver<Pending>,
    stop: Arc<AtomicBool>,
    listener: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for LiveLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveLink")
            .field("port", &self.endpoint.port)
            .finish_non_exhaustive()
    }
}

/// What one send did, for the editor to tell the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    pub name: String,
    pub result: Result<LiveLinkImport, String>,
}

impl LiveLink {
    /// Listens on a free port on `127.0.0.1` and writes `<project>/.ackee/livelink.json`.
    pub fn start(project: &Path) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("cannot listen on localhost: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("cannot listen on localhost: {error}"))?;
        let port = listener
            .local_addr()
            .map_err(|error| format!("cannot read the port: {error}"))?
            .port();
        let endpoint = Endpoint {
            port,
            token: fresh_token(),
            pid: std::process::id(),
            project: project.to_path_buf(),
        };
        let path = project.join(ENDPOINT_FILE);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create `{}`: {error}", parent.display()))?;
        }
        std::fs::write(&path, endpoint.to_json())
            .map_err(|error| format!("cannot write `{}`: {error}", path.display()))?;

        let (queue, incoming) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let token = endpoint.token.clone();
        let thread = std::thread::Builder::new()
            .name("ackee-live-link".into())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (token, queue) = (token.clone(), queue.clone());
                            let _ = std::thread::Builder::new()
                                .name("ackee-live-link-request".into())
                                .spawn(move || serve(stream, &token, &queue));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(ACCEPT_POLL);
                        }
                        Err(_) => std::thread::sleep(ACCEPT_POLL),
                    }
                }
            })
            .map_err(|error| format!("cannot start the live link: {error}"))?;
        ackee_engine::core::log::info!(port, "the live link is listening");
        Ok(Self {
            endpoint,
            incoming,
            stop,
            listener: Some(thread),
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn port(&self) -> u16 {
        self.endpoint.port
    }

    /// Imports whatever has arrived since the last call and answers each sender: the editor
    /// calls this once a frame, on its own thread.
    pub fn poll(&mut self, editor: &mut Editor) -> Vec<Received> {
        let mut received = Vec::new();
        while let Ok(Pending { send, stream }) = self.incoming.try_recv() {
            let result = editor.receive_live_link(&self.endpoint.project, &send);
            let reply = match &result {
                Ok(done) => json!({
                    "ok": true,
                    "model": done.model_reference,
                    "reimported": done.reimported,
                    "warnings": done.warnings,
                }),
                Err(error) => refusal(error),
            };
            answer(stream, &reply);
            received.push(Received {
                name: send.name,
                result,
            });
        }
        received
    }

    /// Stops listening and removes the endpoint file. Requests read but not yet imported are
    /// refused, so their senders are not left waiting.
    pub fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.listener.take() {
            let _ = thread.join();
        }
        while let Ok(Pending { stream, .. }) = self.incoming.try_recv() {
            answer(stream, &refusal("the editor closed its live link"));
        }
        let path = self.endpoint.project.join(ENDPOINT_FILE);
        // Only this editor's file: another editor may have started on the project since.
        if Endpoint::read(&self.endpoint.project)
            .is_ok_and(|found| found.token == self.endpoint.token)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for LiveLink {
    fn drop(&mut self) {
        self.close();
    }
}

/// What a send became in the project.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveLinkImport {
    /// The model, in the asset directory.
    pub model: PathBuf,
    /// The same, relative to the asset directory with forward slashes, as the answer names it.
    pub model_reference: String,
    /// Whether the model was there from an earlier send and was imported again.
    pub reimported: bool,
    /// The entity placed on the first send, when it asked to be placed.
    pub placed: Option<Entity>,
    pub warnings: Vec<String>,
}

impl Editor {
    /// Imports a send as one undo step: keeps its files under
    /// `<project>/.ackee/livelink/<name>/`, imports the model from there into
    /// `<folder>/<name>.glb` (or imports it again, when an earlier send put it there, with
    /// the settings its settings file holds now), copies the side-car files beside it, and on
    /// a first send that asks, places it in front of the camera.
    ///
    /// Used by [`LiveLink::poll`]; public so a send can be replayed without a socket.
    pub fn receive_live_link(
        &mut self,
        project: &Path,
        send: &LiveLinkSend,
    ) -> Result<LiveLinkImport, String> {
        self.require_editing()?;
        check_name(&send.name)?;
        let folder = check_folder(Some(&send.folder))?;
        let Some((model_file, sidecars)) = send.files.split_first() else {
            return Err("the send holds no files".into());
        };
        for (path, _) in &send.files {
            check_path(path)?;
        }
        let into = self.import_folder(&self.asset_root().join(&folder))?;

        // What arrived is kept where the import can name it as its source.
        let kept = project.join(RECEIVED_DIR).join(&send.name);
        if kept.exists() {
            std::fs::remove_dir_all(&kept)
                .map_err(|e| format!("cannot clear `{}`: {e}", kept.display()))?;
        }
        for (path, bytes) in &send.files {
            let file = kept.join(path);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
            }
            std::fs::write(&file, bytes)
                .map_err(|e| format!("cannot write `{}`: {e}", file.display()))?;
        }
        let received = kept.join(&model_file.0);

        let model = into.join(format!("{}.glb", send.name));
        let recorded = ackee_import::recorded_source(&model).ok();
        let same_source = recorded
            .as_ref()
            .is_some_and(|(_, source)| source.canonicalize().ok() == received.canonicalize().ok());
        let reimported = model.is_file() && same_source;
        let mut warnings = Vec::new();
        let mut steps = vec![Step::Model {
            source: received.clone(),
            into: into.clone(),
            name: Some(send.name.clone()),
            // A reimport keeps whatever the model's settings say now, so a scale or a collider
            // set in the inspector survives the next save in Blender.
            settings: match (&recorded, reimported) {
                (Some((settings, _)), true) => settings.clone(),
                _ => Default::default(),
            },
            overwrite: reimported,
            asset_root: self.asset_root().to_path_buf(),
            tool_device: self.tool_device,
        }];
        let model_name = Path::new(&model_file.0)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let settings_name = ModelSettings::path_for(Path::new(&format!("{}.glb", send.name)))
            .to_string_lossy()
            .into_owned();
        for (path, _) in sidecars {
            // A side-car named after the file the model was sent as belongs to the model as
            // it is named here.
            let target = match path.strip_prefix(&model_name) {
                Some(rest) if rest.starts_with('.') => format!("{}.glb{rest}", send.name),
                _ => path.clone(),
            };
            if target.eq_ignore_ascii_case(&settings_name) {
                warnings.push(format!(
                    "`{path}` was not copied: the model's settings file is the import's own, \
                     and records where it came from"
                ));
                continue;
            }
            steps.push(Step::Copy {
                from: kept.join(path),
                to: into.join(&target),
            });
        }

        let first = self.history.next_id();
        let mut record = ImportRecord::default();
        for step in &steps {
            match run_step(step) {
                Ok((run, output)) => {
                    if let Output::Model(imported) = output {
                        warnings.extend(imported.warnings);
                    }
                    record.add(run);
                }
                Err(error) => {
                    record.remove();
                    return Err(error);
                }
            }
        }
        let label = format!("Live link {}", send.name);
        self.history.push(
            Edit::Import {
                record: Arc::new(record),
                present: true,
            },
            &label,
            None,
        );
        self.forget_file_caches();
        self.sources.note(&model);

        let placed = match !reimported && send.place {
            true => {
                let point = self.placement_point();
                match self.instantiate(&model, point) {
                    Ok(entity) => Some(entity),
                    Err(error) => {
                        warnings.push(format!("the model was imported but not placed: {error}"));
                        None
                    }
                }
            }
            false => None,
        };
        let count = (self.history.next_id() - first) as usize;
        self.history.combine_last(count, &label);
        self.history.seal();
        Ok(LiveLinkImport {
            model_reference: ackee_project::relative_to(&model, self.asset_root())
                .unwrap_or_else(|| model.display().to_string())
                .replace('\\', "/"),
            model,
            reimported,
            placed,
            warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_folders_and_paths_are_checked_as_the_protocol_says() {
        assert!(check_name("Crate").is_ok());
        assert!(check_name("Crate 2.v1-final_b").is_ok());
        for bad in [
            "",
            " ",
            "a/b",
            "a\\b",
            "..",
            ".",
            "Crate\u{0}",
            " Crate",
            "Kiste?",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check_folder(None).unwrap(), DEFAULT_FOLDER);
        assert_eq!(check_folder(Some("")).unwrap(), DEFAULT_FOLDER);
        assert_eq!(
            check_folder(Some("/models/blender/")).unwrap(),
            "models/blender"
        );
        for bad in ["../outside", "a/../b", "C:/x", "a\\b", "a//b", "./a"] {
            assert!(check_folder(Some(bad)).is_err(), "{bad:?}");
        }
        assert!(check_path("Crate.glb").is_ok());
        assert!(check_path("textures/wood.png").is_ok());
        for bad in ["../evil.ron", "/abs.glb", "a/../../b", "c:evil", ""] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_frame_is_magic_length_then_bytes() {
        let framed = frame(b"{}");
        assert_eq!(&framed[..4], b"ACKL");
        assert_eq!(u32::from_le_bytes(framed[4..8].try_into().unwrap()), 2);
        assert_eq!(read_frame(&mut framed.as_slice(), 16).unwrap(), b"{}");
        assert!(read_frame(&mut b"NOPE\x00\x00\x00\x00".as_slice(), 16).is_err());
        let long = frame(&[b' '; 32]);
        assert!(read_frame(&mut long.as_slice(), 16).is_err());
    }

    #[test]
    fn headers_are_refused_by_name() {
        let header = |value: Value| parse_header(value.to_string().as_bytes(), "secret");
        let good = json!({"version": 1, "token": "secret", "name": "Crate",
            "files": [{"path": "Crate.glb", "size": 3}]});
        let parsed = header(good.clone()).map_err(|(e, _)| e).unwrap();
        assert_eq!(parsed.send.folder, DEFAULT_FOLDER);
        assert!(!parsed.send.place);
        assert_eq!(parsed.sizes, [3]);

        let mut wrong = good.clone();
        wrong["token"] = "guess".into();
        let (error, following) = header(wrong).err().unwrap();
        assert_eq!(error, WRONG_TOKEN);
        assert_eq!(
            following, 3,
            "the files are read and dropped before the answer"
        );

        let mut version = good.clone();
        version["version"] = 2.into();
        assert!(header(version).err().unwrap().0.contains("version 2"));

        let mut model = good.clone();
        model["files"][0]["path"] = "Crate.ron".into();
        assert!(header(model).err().unwrap().0.contains(".glb"));

        let mut huge = good;
        huge["files"][0]["size"] = (MAX_PAYLOAD + 1).into();
        assert_eq!(header(huge).err().unwrap().1, 0, "too much to drain");
    }

    #[test]
    fn tokens_are_long_and_never_repeat() {
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..100 {
            let token = fresh_token();
            assert_eq!(token.len(), 32);
            assert!(seen.insert(token), "a token repeated");
        }
    }
}

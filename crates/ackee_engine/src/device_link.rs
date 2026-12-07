//! The device link (Phase 100A21): a game running on a phone or a tablet takes the files a
//! developer saves and answers questions about itself, so an edit shows there in seconds with
//! no new build.
//!
//! The game listens ([`DeviceLink`], the player's `--live-link`) and the developer's machine
//! connects ([`Client`]); `ackee run --device --live` starts the first and runs the second
//! ([`FileSync`]), and the MCP tools connect a second client of their own. Gameplay modules are
//! linked into an iOS app, which may load no others, so a changed module still needs a build.
//!
//! # Who may connect
//! Nobody without the run's token: 128 random bits `ackee run` makes for the one run and hands
//! the game in its environment. The game listens only when the command line says so, which on a
//! phone only a developer's tools can; a packaged desktop game refuses the option.
//!
//! # The wire
//! One message each way at a time: `ACKD`, the header's length and the body's as little-endian
//! `u32`s, the header as JSON, and the body, which is a file's bytes or empty. The first message
//! is `{"op": "hello", "version": 1, "token": "..."}`. An answer is `{"ok": true, ...}` or
//! `{"ok": false, "error": "..."}`. The connection stays open; either end may drop it, and a
//! client that comes back sends every file changed since the run began again.
//!
//! # What a file does
//! A file of the game's content is put in a directory mounted over the game's pack, where the
//! engine's own watchers (scenes, materials, textures, models, UI) find it newer than what they
//! loaded. A graph module's file is put in the copy of the module the game loaded, which the
//! script host watches as it does on a desktop. Taking a file away uncovers the pack's.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ackee_core::time::Time;
use ackee_ecs::{Entity, World};
use ackee_scene::Name;
use ackee_scene::ids::{SceneId, entity_for_id, scene_id_of};
use ackee_script_host::{ScriptEvent, ScriptHost};
use serde_json::{Map, Value, json};

use crate::value_json::{self, Entities};

/// The protocol's version.
pub const VERSION: u64 = 1;
/// The four bytes every message starts with.
pub const MAGIC: [u8; 4] = *b"ACKD";
/// The port a game listens on unless it is told another.
pub const DEFAULT_PORT: u16 = 47_810;
/// The environment variable the game reads the run's token from.
pub const TOKEN_ENV: &str = "ACKEE_LIVE_TOKEN";
/// Where `ackee run --device --live` says how to reach the game, under the project, for the MCP
/// tools and whatever else connects.
pub const ENDPOINT_FILE: &str = ".ackee/device_link.json";

/// The longest header, and the longest file.
const MAX_HEADER: usize = 1 << 20;
const MAX_BODY: usize = 1 << 30;
/// The longest a first message may be: nothing of any size is read from a stranger.
const MAX_HELLO: usize = 4096;
/// Connections at once: the file sync, an MCP session, and one to spare.
const MAX_CLIENTS: usize = 4;
/// How long a request waits for the game's next frame, and a message for its bytes.
const ANSWER: Duration = Duration::from_secs(20);
/// The most gameplay events kept for a client that never asks for them.
const MAX_EVENTS: usize = 4096;

/// 128 random bits as text, from the standard library's hasher, whose keys the operating system
/// makes.
pub fn fresh_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    (0..2u8)
        .map(|round| {
            let mut hasher = std::hash::RandomState::new().build_hasher();
            hasher.write_u128(now);
            hasher.write_u8(round);
            format!("{:016x}", hasher.finish())
        })
        .collect()
}

/// Compares two tokens in time that does not depend on where they differ.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// A path a client sent, as one that stays inside the directory it is put in.
fn inside(path: &str) -> Option<PathBuf> {
    let plain = !path.contains(['\\', '\0'])
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | "..") && !part.contains(':'));
    plain.then(|| PathBuf::from(path))
}

fn write_message(stream: &mut TcpStream, header: &Value, body: &[u8]) -> io::Result<()> {
    let header = header.to_string();
    let mut out = Vec::with_capacity(12 + header.len());
    out.extend(MAGIC);
    out.extend((header.len() as u32).to_le_bytes());
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(header.as_bytes());
    stream.write_all(&out)?;
    stream.write_all(body)?;
    stream.flush()
}

fn read_message(
    stream: &mut TcpStream,
    max_header: usize,
    max_body: usize,
) -> io::Result<(Value, Vec<u8>)> {
    let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let mut start = [0u8; 12];
    stream.read_exact(&mut start)?;
    if start[..4] != MAGIC {
        return Err(bad("not a device link message"));
    }
    let size = |at: usize| {
        u32::from_le_bytes([start[at], start[at + 1], start[at + 2], start[at + 3]]) as usize
    };
    let (header_size, body_size) = (size(4), size(8));
    if header_size > max_header || body_size > max_body {
        return Err(bad("the message is too long"));
    }
    let mut header = vec![0u8; header_size];
    stream.read_exact(&mut header)?;
    // Grown as it arrives rather than as the header promises.
    let mut body = Vec::new();
    stream.take(body_size as u64).read_to_end(&mut body)?;
    if body.len() != body_size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let header = serde_json::from_slice(&header).map_err(|e| bad(&e.to_string()))?;
    Ok((header, body))
}

// ----- The game's side -------------------------------------------------------------------------

/// A request from a client, waiting for the game's next frame.
struct Request {
    header: Value,
    body: Vec<u8>,
    answer: Sender<Value>,
}

/// The game's end of the link: a world resource [`serve`] answers from each frame.
#[derive(Debug)]
pub struct DeviceLink {
    address: SocketAddr,
    requests: Mutex<Receiver<Request>>,
    clients: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    listener: Option<std::thread::JoinHandle<()>>,
    files: LinkedFiles,
    /// Gameplay's events since a client last asked, of the names watched.
    events: Arc<Mutex<Vec<ScriptEvent>>>,
    watching: Vec<String>,
    /// Frames to run before pausing again (`step`).
    stepping: u32,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Request({})", self.header["op"])
    }
}

/// Where the files a client sends go.
#[derive(Debug, Clone, Default)]
pub struct LinkedFiles {
    /// The directory mounted over the game's pack.
    pub content: PathBuf,
    /// Each graph module's copy, by name.
    pub graphs: BTreeMap<String, PathBuf>,
}

impl LinkedFiles {
    /// An empty place for a run's files under `directory`, which is the link's own and is
    /// emptied: the packs are what a run starts from. The content directory is mounted over
    /// `content_root` where there is one (a packaged game), and each graph module's files are
    /// copied where they can be written.
    pub fn prepare(
        directory: &Path,
        content_root: Option<&Path>,
        graphs: &mut [(String, PathBuf)],
    ) -> io::Result<Self> {
        match std::fs::remove_dir_all(directory) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let content = directory.join("content");
        std::fs::create_dir_all(&content)?;
        if let Some(root) = content_root {
            ackee_vfs::mount_source(root, ackee_vfs::DirectorySource::new(&content));
        }
        let mut copies = BTreeMap::new();
        for (name, dir) in graphs {
            let copy = directory.join("graphs").join(&*name);
            copy_directory(dir, &copy)?;
            copies.insert(name.clone(), copy.clone());
            *dir = copy;
        }
        Ok(Self {
            content,
            graphs: copies,
        })
    }

    /// The file a request names: `{"path": "...", "graph": "module"}`, or the game's content
    /// without a module.
    fn path(&self, header: &Value) -> Result<PathBuf, String> {
        let named = header["path"].as_str().unwrap_or_default();
        let path =
            inside(named).ok_or_else(|| format!("`{named}` is not a path inside the game"))?;
        let root = match header["graph"].as_str() {
            None => &self.content,
            Some(module) => self
                .graphs
                .get(module)
                .ok_or_else(|| format!("the game has no graph module `{module}`"))?,
        };
        Ok(root.join(path))
    }
}

fn copy_directory(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&entry.path(), &target)?;
        } else {
            // Read and written, not copied: the app's own files are read-only and a copy
            // would keep that.
            std::fs::write(target, std::fs::read(entry.path())?)?;
        }
    }
    Ok(())
}

impl DeviceLink {
    /// Listens on `port` (0 for any) at every address the device has: USB and Wi-Fi reach it by
    /// different ones. `local` listens to this machine alone, for a run that is on it.
    pub fn start(port: u16, token: &str, files: LinkedFiles, local: bool) -> Result<Self, String> {
        if token.len() < 32 {
            return Err(format!(
                "the live link needs the run's token in {TOKEN_ENV}"
            ));
        }
        let any: IpAddr = match local {
            true => std::net::Ipv4Addr::LOCALHOST.into(),
            // Both families on the platforms this runs on.
            false => Ipv6Addr::UNSPECIFIED.into(),
        };
        let listener = TcpListener::bind((any, port))
            .map_err(|e| format!("the live link cannot listen on port {port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let address = listener.local_addr().map_err(|e| e.to_string())?;
        let (queue, requests) = channel();
        let clients = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (clients, stop, token) =
                (Arc::clone(&clients), Arc::clone(&stop), token.to_owned());
            std::thread::Builder::new()
                .name("ackee live link".into())
                .spawn(move || listen(&listener, &token, &queue, &clients, &stop))
                .map_err(|e| e.to_string())?
        };
        Ok(Self {
            address,
            requests: Mutex::new(requests),
            clients,
            stop,
            listener: Some(thread),
            files,
            events: Arc::default(),
            watching: Vec::new(),
            stepping: 0,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// How many clients are connected.
    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }
}

impl Drop for DeviceLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // So the port is free again once this is gone.
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

fn listen(
    listener: &TcpListener,
    token: &str,
    queue: &Sender<Request>,
    clients: &Arc<AtomicUsize>,
    stop: &Arc<AtomicBool>,
) {
    while !stop.load(Ordering::Relaxed) {
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        if clients.load(Ordering::Relaxed) >= MAX_CLIENTS {
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        }
        clients.fetch_add(1, Ordering::Relaxed);
        let (token, queue, counted) = (token.to_owned(), queue.clone(), Arc::clone(clients));
        let spawned = std::thread::Builder::new()
            .name("ackee live link client".into())
            .spawn(move || {
                // Either end hanging up is how a connection ends.
                let _ = converse(stream, &token, &queue);
                counted.fetch_sub(1, Ordering::Relaxed);
            });
        if spawned.is_err() {
            clients.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// One client, from its hello to its hanging up.
fn converse(mut stream: TcpStream, token: &str, queue: &Sender<Request>) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(ANSWER))?;
    // A stranger gets a few seconds and a short message.
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (hello, _) = read_message(&mut stream, MAX_HELLO, 0)?;
    let refused = match hello["op"].as_str() {
        Some("hello") if !same_token(hello["token"].as_str().unwrap_or_default(), token) => {
            Some("the token is not this run's".to_owned())
        }
        Some("hello") if hello["version"] != VERSION => Some(format!(
            "this game speaks version {VERSION} of the link, not {}",
            hello["version"]
        )),
        Some("hello") => None,
        _ => Some("the first message is a hello".to_owned()),
    };
    if let Some(error) = refused {
        return write_message(&mut stream, &json!({"ok": false, "error": error}), &[]);
    }
    write_message(&mut stream, &json!({"ok": true, "version": VERSION}), &[])?;
    // A client may say nothing for as long as nobody saves a file.
    stream.set_read_timeout(None)?;
    loop {
        let (header, body) = read_message(&mut stream, MAX_HEADER, MAX_BODY)?;
        let (answer, answered) = channel();
        let request = Request {
            header,
            body,
            answer,
        };
        if queue.send(request).is_err() {
            return Ok(());
        }
        let answer = answered.recv_timeout(ANSWER).unwrap_or_else(|_| {
            json!({"ok": false, "error": "the game is not running: it is in the background, or stopped"})
        });
        write_message(&mut stream, &answer, &[])?;
    }
}

/// Answers what clients asked since the last frame: a system of [`crate::Stage::PreUpdate`].
pub fn serve(world: &mut World) {
    let Some(link) = world.resource_mut::<DeviceLink>() else {
        return;
    };
    if link.stepping > 0 {
        link.stepping -= 1;
        if link.stepping == 0
            && let Some(time) = world.resource_mut::<Time>()
        {
            time.set_paused(true);
        }
    }
    loop {
        let Some(link) = world.resource_mut::<DeviceLink>() else {
            return;
        };
        let next = link
            .requests
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .try_recv();
        let Ok(request) = next else {
            return;
        };
        let answer = match answer(world, &request.header, &request.body) {
            Ok(mut answer) => {
                answer.insert("ok".into(), true.into());
                Value::Object(answer)
            }
            Err(error) => json!({"ok": false, "error": error}),
        };
        let _ = request.answer.send(answer);
    }
}

/// Entity references as scene ids.
struct WorldEntities<'a>(&'a World);

impl Entities for WorldEntities<'_> {
    fn id_of(&self, bits: u64) -> Option<u64> {
        scene_id_of(self.0, Entity::from_bits(bits))
    }

    fn bits_of(&self, id: u64) -> Option<u64> {
        entity_for_id(self.0, id).map(Entity::to_bits)
    }
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => Map::from_iter([("value".to_owned(), other)]),
    }
}

fn answer(world: &mut World, header: &Value, body: &[u8]) -> Result<Map<String, Value>, String> {
    match header["op"].as_str().unwrap_or_default() {
        "put" => {
            let path = link_files(world)?.path(header)?;
            put(&path, body).map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
            ackee_vfs::mounted_files_changed();
            ackee_core::log::info!(file = %header["path"], bytes = body.len(), "the live link sent a file");
            Ok(Map::new())
        }
        "remove" => {
            let path = link_files(world)?.path(header)?;
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(format!("cannot remove `{}`: {e}", path.display()));
                }
                _ => ackee_vfs::mounted_files_changed(),
            }
            Ok(Map::new())
        }
        "state" => {
            let report = crate::game::GameReport::capture(world).to_json();
            let report = serde_json::from_str(&report).map_err(|e| e.to_string())?;
            Ok(object(json!({ "report": Value::Object(object(report)) })))
        }
        "entities" => Ok(object(json!({ "entities": entities(world) }))),
        "get_property" => {
            let target = target(world, header, "property")?;
            property(world, &target)
        }
        "set_property" => {
            let target = target(world, header, "property")?;
            let wanted = header.get("value").ok_or("`value` is required")?;
            let ty = property_type(world, &target)?;
            let value = value_json::from_json(&ty, wanted, &WorldEntities(world))?;
            world
                .resource_scope::<ScriptHost, _>(|world, host| {
                    host.set_property(
                        world,
                        target.entity,
                        &target.component,
                        &target.member,
                        value,
                    )
                })
                .map_err(|e| e.to_string())?;
            property(world, &target)
        }
        "call_function" => call_function(world, header),
        "events" => events(world, header),
        "pause" => {
            let on = header["on"].as_bool().unwrap_or(true);
            let time = world
                .resource_mut::<Time>()
                .ok_or("the game has no clock")?;
            time.set_paused(on);
            if let Some(link) = world.resource_mut::<DeviceLink>() {
                link.stepping = 0;
            }
            Ok(object(json!({ "paused": on })))
        }
        "step" => {
            let frames = header["frames"].as_u64().unwrap_or(1).clamp(1, 600) as u32;
            let time = world
                .resource_mut::<Time>()
                .ok_or("the game has no clock")?;
            time.set_paused(false);
            let link = world.resource_mut::<DeviceLink>().ok_or("no link")?;
            link.stepping = frames;
            Ok(object(json!({ "stepping": frames })))
        }
        "console" => {
            let line = header["line"].as_str().ok_or("`line` is required")?;
            let said =
                crate::dev_console::run_line(world, line).ok_or("this build has no console")?;
            Ok(object(json!({ "said": said })))
        }
        other => Err(format!("the game does not know `{other}`")),
    }
}

fn link_files(world: &World) -> Result<LinkedFiles, String> {
    let link = world.resource::<DeviceLink>().ok_or("no link")?;
    Ok(link.files.clone())
}

/// Writes a file whole or not at all: a watcher never reads half of one.
fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, path)
}

fn entities(world: &World) -> Vec<Value> {
    let types = world
        .resource::<ScriptHost>()
        .map(ScriptHost::type_names)
        .unwrap_or_default();
    let mut found: Vec<(u64, Value)> = world
        .query_ref::<(Entity, &SceneId)>()
        .map(|(entity, id)| {
            let components: Vec<&String> = types
                .iter()
                .filter(|name| {
                    world
                        .resource::<ScriptHost>()
                        .is_some_and(|host| host.has_script(world, entity, name))
                })
                .collect();
            let name = world.get::<Name>(entity).map(|name| name.0.as_str());
            (
                id.0,
                json!({ "id": id.0, "name": name, "components": components }),
            )
        })
        .collect();
    found.sort_by_key(|(id, _)| *id);
    found.into_iter().map(|(_, value)| value).collect()
}

/// What a request about a component names.
struct Target {
    entity: Entity,
    /// `module.Type`.
    component: String,
    member: String,
}

fn target(world: &World, header: &Value, member: &str) -> Result<Target, String> {
    let id = header["entity"].as_u64().ok_or("`entity` is a scene id")?;
    let entity = entity_for_id(world, id)
        .ok_or_else(|| format!("no entity in this scene has the id {id}"))?;
    let named = header["component"].as_str().unwrap_or_default();
    let host = world
        .resource::<ScriptHost>()
        .ok_or("this game has no gameplay modules")?;
    let component = host
        .type_names()
        .into_iter()
        .find(|name| name == named || name.rsplit('.').next() == Some(named))
        .ok_or_else(|| format!("the game has no component `{named}`"))?;
    Ok(Target {
        entity,
        component,
        member: header[member].as_str().unwrap_or_default().to_owned(),
    })
}

fn property_type(world: &World, target: &Target) -> Result<ackee_reflect::TypeDesc, String> {
    let host = world.resource::<ScriptHost>().ok_or("no modules")?;
    host.property_types(&target.component)
        .into_iter()
        .find(|(name, _)| *name == target.member)
        .map(|(_, ty)| ty)
        .ok_or_else(|| format!("`{}` has no property `{}`", target.component, target.member))
}

fn property(world: &World, target: &Target) -> Result<Map<String, Value>, String> {
    let ty = property_type(world, target)?;
    let host = world.resource::<ScriptHost>().ok_or("no modules")?;
    let value = host
        .get_property(world, target.entity, &target.component, &target.member)
        .ok_or_else(|| format!("the entity has no `{}`", target.component))?;
    Ok(object(json!({
        "name": target.member,
        "type": value_json::type_json(&ty),
        "value": value_json::to_json_typed(&value, &ty, &WorldEntities(world)),
    })))
}

fn call_function(world: &mut World, header: &Value) -> Result<Map<String, Value>, String> {
    let target = target(world, header, "function")?;
    let host = world.resource::<ScriptHost>().ok_or("no modules")?;
    let function = host
        .functions(&target.component)
        .into_iter()
        .find(|desc| desc.name == target.member)
        .ok_or_else(|| format!("`{}` has no function `{}`", target.component, target.member))?;
    let given = header["args"].as_array().cloned().unwrap_or_default();
    if function.params.len() != given.len() {
        return Err(format!(
            "`{}` takes {} argument(s), not {}",
            target.member,
            function.params.len(),
            given.len()
        ));
    }
    let args = function
        .params
        .iter()
        .zip(&given)
        .map(|(param, value)| value_json::from_json(&param.ty, value, &WorldEntities(world)))
        .collect::<Result<Vec<_>, String>>()?;
    let returned = world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.call_function(
                world,
                target.entity,
                &target.component,
                &target.member,
                &args,
            )
        })
        .map_err(|e| e.to_string())?;
    let returned = returned.as_ref().map_or(Value::Null, |v| {
        value_json::to_json(v, &WorldEntities(world))
    });
    Ok(object(json!({ "returned": returned })))
}

fn events(world: &mut World, header: &Value) -> Result<Map<String, Value>, String> {
    let link = world.resource_mut::<DeviceLink>().ok_or("no link")?;
    let collected = Arc::clone(&link.events);
    let mut fresh = Vec::new();
    for name in header["subscribe"].as_array().into_iter().flatten() {
        if let Some(name) = name.as_str()
            && !link.watching.iter().any(|watched| watched == name)
        {
            link.watching.push(name.to_owned());
            fresh.push(name.to_owned());
        }
    }
    let watching = link.watching.clone();
    let drained = std::mem::take(
        &mut *collected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    if let Some(host) = world.resource_mut::<ScriptHost>() {
        for name in fresh {
            let collected = Arc::clone(&collected);
            host.subscribe(name, move |event| {
                let mut events = collected
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if events.len() < MAX_EVENTS {
                    events.push(event.clone());
                }
            });
        }
    }
    let entities = WorldEntities(world);
    let events: Vec<Value> = drained
        .iter()
        .map(|event| {
            json!({
                "entity": scene_id_of(world, event.entity),
                "component": event.component,
                "name": event.name,
                "args": event.args.iter()
                    .map(|arg| value_json::to_json(arg, &entities))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(object(json!({ "events": events, "watching": watching })))
}

// ----- The developer's side --------------------------------------------------------------------

/// How to reach a game: what `.ackee/device_link.json` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// The device's name, for people.
    pub device: String,
    pub host: String,
    pub port: u16,
    pub token: String,
}

impl Endpoint {
    /// Writes it under `project`, for this user alone to read.
    pub fn write(&self, project: &Path) -> Result<(), String> {
        let path = project.join(ENDPOINT_FILE);
        let text = json!({
            "version": VERSION,
            "device": self.device,
            "host": self.host,
            "port": self.port,
            "token": self.token,
        })
        .to_string();
        let write = || -> io::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&path)?.write_all(text.as_bytes())
        };
        write().map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }

    /// Reads what a running `ackee run --device --live` wrote.
    pub fn read(project: &Path) -> Result<Self, String> {
        let path = project.join(ENDPOINT_FILE);
        let text = std::fs::read_to_string(&path).map_err(|_| {
            "no game is linked: start it with `ackee run --device --live`".to_owned()
        })?;
        let bad = || format!("`{}` does not say how to reach a game", path.display());
        let value: Value = serde_json::from_str(&text).map_err(|_| bad())?;
        let text = |name: &str| value[name].as_str().map(str::to_owned).ok_or_else(bad);
        Ok(Self {
            device: text("device")?,
            host: text("host")?,
            port: value["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .ok_or_else(bad)?,
            token: text("token")?,
        })
    }

    pub fn remove(project: &Path) {
        let _ = std::fs::remove_file(project.join(ENDPOINT_FILE));
    }
}

/// A connection to a game.
#[derive(Debug)]
pub struct Client {
    stream: TcpStream,
}

impl Client {
    pub fn connect(endpoint: &Endpoint) -> Result<Self, String> {
        let unreachable =
            |why: String| format!("cannot reach the game on {}: {why}", endpoint.device);
        let addresses = (endpoint.host.as_str(), endpoint.port)
            .to_socket_addrs()
            .map_err(|e| unreachable(e.to_string()))?;
        let mut last = "it has no address".to_owned();
        for address in addresses {
            match TcpStream::connect_timeout(&address, Duration::from_secs(3)) {
                Ok(stream) => {
                    let setup = || -> io::Result<()> {
                        stream.set_nodelay(true)?;
                        // Past how long the game itself waits for a frame.
                        stream.set_read_timeout(Some(ANSWER + Duration::from_secs(5)))?;
                        stream.set_write_timeout(Some(ANSWER))
                    };
                    setup().map_err(|e| unreachable(e.to_string()))?;
                    let mut client = Self { stream };
                    let hello = json!({"op": "hello", "version": VERSION, "token": endpoint.token});
                    client
                        .request(&hello, &[])
                        .map_err(|e| unreachable(e.to_string()))?;
                    return Ok(client);
                }
                Err(error) => last = error.to_string(),
            }
        }
        Err(unreachable(last))
    }

    /// Asks the game something. An error that [`RequestError::lost`] is the connection's.
    pub fn request(&mut self, header: &Value, body: &[u8]) -> Result<Value, RequestError> {
        let answer = write_message(&mut self.stream, header, body)
            .and_then(|()| read_message(&mut self.stream, MAX_HEADER * 64, 0));
        match answer {
            Ok((answer, _)) if answer["ok"] == true => Ok(answer),
            Ok((answer, _)) => Err(RequestError {
                message: answer["error"].as_str().unwrap_or("refused").to_owned(),
                lost: false,
            }),
            Err(error) => Err(RequestError {
                message: error.to_string(),
                lost: true,
            }),
        }
    }
}

/// Why a request came to nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestError {
    pub message: String,
    /// The connection is gone, rather than the game having refused.
    pub lost: bool,
}

impl std::fmt::Display for RequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RequestError {}

/// A directory of the project whose files go to the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRoot {
    pub directory: PathBuf,
    /// The graph module it is, or `None` for the game's content.
    pub graph: Option<String>,
}

/// Watches a project's files and sends the game those saved since the run began.
#[derive(Debug)]
pub struct FileSync {
    roots: Vec<SyncRoot>,
    /// Every file as it was last seen, by root and path.
    seen: BTreeMap<(usize, String), SystemTime>,
    /// Files saved since the run began, all sent again on a new connection.
    changed: BTreeSet<(usize, String)>,
    /// Those the game does not have yet.
    unsent: BTreeSet<(usize, String)>,
}

/// What a round of [`FileSync::send`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    File { path: String, took: Duration },
    Refused { path: String, why: String },
}

/// Directories that hold no content: builds, saves and tools' own.
const SKIPPED: &[&str] = &[
    "target",
    "dist",
    "build",
    "build-ios",
    "saves",
    "node_modules",
];

impl FileSync {
    /// Notes every file as the game's build has it: what is saved from now on is sent.
    pub fn new(roots: Vec<SyncRoot>) -> Self {
        let mut sync = Self {
            roots,
            seen: BTreeMap::new(),
            changed: BTreeSet::new(),
            unsent: BTreeSet::new(),
        };
        sync.seen = sync.list();
        sync
    }

    fn list(&self) -> BTreeMap<(usize, String), SystemTime> {
        fn walk(
            directory: &Path,
            prefix: &str,
            graph: bool,
            found: &mut impl FnMut(String, SystemTime),
        ) {
            for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(meta) = entry.metadata() else { continue };
                if name.starts_with('.') || name.ends_with('~') || name.ends_with(".tmp") {
                    continue;
                }
                let path = format!("{prefix}{name}");
                if meta.is_dir() {
                    if !SKIPPED.contains(&name.as_str()) {
                        walk(&entry.path(), &format!("{path}/"), graph, found);
                    }
                } else if !graph || name.ends_with(ackee_graph::GRAPH_EXTENSION) {
                    found(path, meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
                }
            }
        }
        let mut files = BTreeMap::new();
        for (index, root) in self.roots.iter().enumerate() {
            walk(
                &root.directory,
                "",
                root.graph.is_some(),
                &mut |path, time| {
                    files.insert((index, path), time);
                },
            );
        }
        files
    }

    /// Looks for files saved, added or removed since it last looked; whether any is waiting to
    /// be sent.
    pub fn scan(&mut self) -> bool {
        let now = self.list();
        let removed = self.seen.keys().filter(|file| !now.contains_key(*file));
        let saved = now
            .iter()
            .filter(|(file, time)| self.seen.get(*file) != Some(*time))
            .map(|(file, _)| file);
        let files: Vec<_> = removed.chain(saved).cloned().collect();
        self.changed.extend(files.iter().cloned());
        self.unsent.extend(files);
        self.seen = now;
        !self.unsent.is_empty()
    }

    /// A new connection: the game may be a new run, which has only what it was built with.
    pub fn reconnected(&mut self) {
        self.unsent = self.changed.clone();
    }

    /// Sends what is waiting. An error is the connection lost; what it left is sent next time.
    pub fn send(&mut self, client: &mut Client) -> Result<Vec<Sent>, RequestError> {
        let mut sent = Vec::new();
        while let Some(file) = self.unsent.first().cloned() {
            let (index, path) = &file;
            let root = &self.roots[*index];
            let started = Instant::now();
            let mut header = json!({ "path": path });
            if let Some(graph) = &root.graph {
                header["graph"] = json!(graph);
            }
            // Read whole before it is sent; a file that is gone is taken away there too.
            let bytes = std::fs::read(root.directory.join(path));
            header["op"] = json!(if bytes.is_ok() { "put" } else { "remove" });
            match client.request(&header, &bytes.unwrap_or_default()) {
                Ok(_) => sent.push(Sent::File {
                    path: path.clone(),
                    took: started.elapsed(),
                }),
                Err(error) if error.lost => return Err(error),
                Err(error) => sent.push(Sent::Refused {
                    path: path.clone(),
                    why: error.message,
                }),
            }
            self.unsent.remove(&file);
        }
        Ok(sent)
    }

    /// Keeps a game in step until `stop`: connects, sends what is saved as it is saved, and
    /// connects again when the link drops. `say` hears what happens, for people.
    pub fn run(
        mut self,
        endpoint: impl Fn() -> Option<Endpoint>,
        stop: &AtomicBool,
        mut say: impl FnMut(&str),
    ) {
        const LOOK: Duration = Duration::from_millis(250);
        let mut client: Option<Client> = None;
        let mut next_try = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(LOOK);
            self.scan();
            if client.is_none() && Instant::now() >= next_try {
                next_try = Instant::now() + Duration::from_secs(1);
                if let Some(found) = endpoint().and_then(|e| Client::connect(&e).ok()) {
                    client = Some(found);
                    self.reconnected();
                    say("live link connected; saved files go to the device");
                }
            }
            let Some(connected) = client.as_mut() else {
                continue;
            };
            // Nothing to send is still worth a word now and then: it is how a dropped link
            // is noticed before the next save.
            let round = match self.unsent.is_empty() {
                false => self.send(connected),
                true if Instant::now() >= next_try => {
                    next_try = Instant::now() + Duration::from_secs(2);
                    match connected.request(&json!({"op": "ping"}), &[]) {
                        Err(error) if error.lost => Err(error),
                        _ => Ok(Vec::new()),
                    }
                }
                true => Ok(Vec::new()),
            };
            match round {
                Ok(sent) => {
                    for sent in sent {
                        match sent {
                            Sent::File { path, took } => {
                                say(&format!("sent {path} ({} ms)", took.as_millis()));
                            }
                            Sent::Refused { path, why } => say(&format!("{path}: {why}")),
                        }
                    }
                }
                Err(_) => {
                    client = None;
                    say("live link lost; trying again");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_stays_inside_the_game() {
        assert!(inside("materials/stone.ron").is_some());
        for bad in [
            "",
            "/etc/passwd",
            "../up",
            "a/../../b",
            "C:/x",
            "a\\b",
            "a//b",
            "a\0",
        ] {
            assert_eq!(inside(bad), None, "{bad:?}");
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ackee_link_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs the game's frames on a thread until dropped, as a device would.
    struct Game {
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
        port: u16,
    }

    impl Game {
        fn start(dir: &Path, port: u16, token: &str) -> Self {
            let mut graphs = vec![("vault".to_owned(), dir.join("graphs"))];
            std::fs::create_dir_all(dir.join("graphs")).unwrap();
            std::fs::write(dir.join("graphs/Door.graph.ron"), "old").unwrap();
            let files =
                LinkedFiles::prepare(&dir.join("link"), Some(&dir.join("pack")), &mut graphs)
                    .unwrap();
            assert_eq!(
                std::fs::read(graphs[0].1.join("Door.graph.ron")).unwrap(),
                b"old"
            );
            let link = DeviceLink::start(port, token, files, true).unwrap();
            let port = link.address().port();
            let stop = Arc::new(AtomicBool::new(false));
            let stopping = Arc::clone(&stop);
            let thread = std::thread::spawn(move || {
                let mut world = World::new();
                world.insert_resource(link);
                while !stopping.load(Ordering::Relaxed) {
                    serve(&mut world);
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
            Self {
                stop,
                thread: Some(thread),
                port,
            }
        }
    }

    impl Drop for Game {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            let _ = self.thread.take().unwrap().join();
        }
    }

    fn endpoint(port: u16, token: &str) -> Endpoint {
        Endpoint {
            device: "this machine".into(),
            host: "127.0.0.1".into(),
            port,
            token: token.into(),
        }
    }

    #[test]
    fn only_the_runs_token_opens_the_link() {
        let dir = scratch("token");
        let token = fresh_token();
        assert_eq!(token.len(), 32);
        assert_ne!(token, fresh_token());
        let game = Game::start(&dir, 0, &token);
        let wrong = Client::connect(&endpoint(game.port, &fresh_token())).unwrap_err();
        assert!(wrong.contains("token"), "{wrong}");
        // Nor does anything but a hello.
        let mut stream = TcpStream::connect(("127.0.0.1", game.port)).unwrap();
        write_message(&mut stream, &json!({"op": "state"}), &[]).unwrap();
        let (answer, _) = read_message(&mut stream, MAX_HEADER, 0).unwrap();
        assert_eq!(answer["ok"], false);
        let mut right = Client::connect(&endpoint(game.port, &token)).unwrap();
        let outside = right.request(&json!({"op": "put", "path": "../x"}), b"x");
        assert!(!outside.unwrap_err().lost);
        assert!(DeviceLink::start(0, "short", LinkedFiles::default(), true).is_err());
    }

    #[test]
    fn a_saved_file_is_the_games_over_its_packs_and_the_link_comes_back() {
        let dir = scratch("files");
        let project = dir.join("project");
        std::fs::create_dir_all(project.join("materials")).unwrap();
        std::fs::create_dir_all(project.join("graphs")).unwrap();
        std::fs::write(project.join("materials/stone.ron"), "grey").unwrap();
        std::fs::write(project.join("graphs/Door.graph.ron"), "old").unwrap();
        let mut sync = FileSync::new(vec![
            SyncRoot {
                directory: project.join("materials"),
                graph: None,
            },
            SyncRoot {
                directory: project.join("graphs"),
                graph: Some("vault".into()),
            },
        ]);
        assert!(!sync.scan(), "nothing is saved yet");

        let token = fresh_token();
        let game = Game::start(&dir, 0, &token);
        let port = game.port;
        let seen_as = dir.join("pack/stone.ron");
        assert!(ackee_vfs::modified(&seen_as).is_none());
        std::fs::write(project.join("materials/stone.ron"), "red stone").unwrap();
        std::fs::write(project.join("graphs/Door.graph.ron"), "new").unwrap();
        let later = SystemTime::now() + Duration::from_secs(2);
        for file in ["materials/stone.ron", "graphs/Door.graph.ron"] {
            let file = std::fs::File::options()
                .write(true)
                .open(project.join(file))
                .unwrap();
            file.set_modified(later).unwrap();
        }
        assert!(sync.scan());
        let mut client = Client::connect(&endpoint(port, &token)).unwrap();
        assert_eq!(sync.send(&mut client).unwrap().len(), 2);
        assert_eq!(ackee_vfs::read(&seen_as).unwrap(), b"red stone");
        assert!(
            ackee_vfs::modified(&seen_as).is_some(),
            "its watcher sees it"
        );
        assert_eq!(
            std::fs::read(dir.join("link/graphs/vault/Door.graph.ron")).unwrap(),
            b"new"
        );
        assert!(sync.send(&mut client).unwrap().is_empty(), "sent once");

        // The game ends: the link is lost, and a save waits for the next run, which is sent
        // everything saved since the first one began.
        drop(game);
        std::fs::remove_file(project.join("materials/stone.ron")).unwrap();
        std::fs::write(project.join("materials/wood.ron"), "oak").unwrap();
        assert!(sync.scan());
        let stop = Arc::new(AtomicBool::new(false));
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let (stopping, saying, token_there) = (Arc::clone(&stop), Arc::clone(&said), token.clone());
        let thread = std::thread::spawn(move || {
            sync.run(
                || Some(endpoint(port, &token_there)),
                &stopping,
                |line| saying.lock().unwrap().push(line.to_owned()),
            );
        });
        let game = Game::start(&dir, port, &token);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !said
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.starts_with("sent wood.ron"))
        {
            assert!(Instant::now() < deadline, "{:?}", said.lock().unwrap());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(ackee_vfs::read(dir.join("pack/wood.ron")).unwrap(), b"oak");
        assert!(ackee_vfs::read(&seen_as).is_err(), "removed there too");
        stop.store(true, Ordering::Relaxed);
        thread.join().unwrap();
        drop(game);
        ackee_vfs::unmount(dir.join("pack"));
    }

    #[test]
    fn the_endpoint_round_trips() {
        let dir = scratch("endpoint");
        assert!(Endpoint::read(&dir).is_err());
        let written = endpoint(7, &fresh_token());
        written.write(&dir).unwrap();
        assert_eq!(Endpoint::read(&dir).unwrap(), written);
        Endpoint::remove(&dir);
        assert!(Endpoint::read(&dir).is_err());
    }
}

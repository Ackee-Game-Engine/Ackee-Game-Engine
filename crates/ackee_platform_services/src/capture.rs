//! Capturing a store session and replaying it without the store (Phase 69a).
//!
//! [`CapturingServices`] wraps any backend -- Steam, on a machine where it runs -- and writes
//! down every call gameplay and the engine make, with its arguments and the store's answer, in
//! order, into a [`Transcript`]: achievements, stats, leaderboards and their downloads, presence,
//! cloud files, the overlay, DLC, lobbies and their search, invites, auth tickets and their
//! checks, and every datagram the store's relay carried each way. [`ReplayServices`] answers
//! the same calls from a transcript, with no store at all, and writes down what it answered, so a
//! run against the replay that asks what the captured run asked gives the same transcript, byte
//! for byte; one that asks something else is told nothing and the difference is kept
//! ([`ReplayServices::mismatches`]).
//!
//! A transcript is JSON Lines: one call a line, `{"call":..,"args":[..],"answer":..}`, bytes as
//! hexadecimal text. [`Transcript::redacted`] replaces names and ids before a transcript made
//! against a real account is kept anywhere.
//!
//! Not captured: Steam Input (controllers come through gilrs in a replay), and the reason a
//! backend gives for being off.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::{
    AuthState, AuthTickets, DatagramRelay, LeaderboardEntry, Lobby, LobbyListing, LobbyQuery,
    OverlayPage, PlatformServices, ScoreRange, WorkshopItem, WorkshopState, WorkshopStatus,
    WorkshopUpload,
};

/// One call and the store's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub call: String,
    pub args: Vec<Value>,
    pub answer: Value,
}

impl Entry {
    /// One line: the call first, then its arguments and its answer where it has them.
    fn to_line(&self) -> String {
        let mut line = format!("{{\"call\":{}", Value::String(self.call.clone()));
        if !self.args.is_empty() {
            line.push_str(&format!(",\"args\":{}", Value::Array(self.args.clone())));
        }
        if !self.answer.is_null() {
            line.push_str(&format!(",\"answer\":{}", self.answer));
        }
        line.push('}');
        line
    }

    fn from_line(line: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let call = value["call"]
            .as_str()
            .ok_or("a line without a call")?
            .to_owned();
        let args = match &value["args"] {
            Value::Array(args) => args.clone(),
            Value::Null => Vec::new(),
            _ => return Err("args are not a list".into()),
        };
        Ok(Self {
            call,
            args,
            answer: value["answer"].clone(),
        })
    }
}

/// Every call of a session, in order: see the module's documentation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcript {
    pub entries: Vec<Entry>,
}

impl Transcript {
    /// The transcript as JSON Lines, each line ending in a newline.
    pub fn to_text(&self) -> String {
        self.entries
            .iter()
            .map(|entry| entry.to_line() + "\n")
            .collect()
    }

    /// A transcript from JSON Lines (blank lines and `#` comments skipped).
    pub fn parse(text: &str) -> Result<Self, String> {
        let entries = text
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty() && !line.starts_with('#'))
            .map(|(n, line)| Entry::from_line(line).map_err(|e| format!("line {}: {e}", n + 1)))
            .collect::<Result<_, _>>()?;
        Ok(Self { entries })
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.to_text())
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }

    /// The transcript with every text equal to or containing one of `names`' first parts given
    /// the second instead, and every number equal to one of `ids`' first parts the second: a
    /// player's name and Steam id, before a transcript made against their account is kept.
    pub fn redacted(&self, names: &[(&str, &str)], ids: &[(u64, u64)]) -> Self {
        fn walk(value: &mut Value, names: &[(&str, &str)], ids: &[(u64, u64)]) {
            match value {
                Value::String(text) => {
                    for (from, to) in names {
                        if !from.is_empty() && text.contains(from) {
                            *text = text.replace(from, to);
                        }
                    }
                    // Ids are written as text where they are object keys or hexadecimal bytes.
                    for (from, to) in ids {
                        if *text == from.to_string() {
                            *text = to.to_string();
                        }
                    }
                }
                Value::Number(number) => {
                    if let Some(n) = number.as_u64()
                        && let Some((_, to)) = ids.iter().find(|(from, _)| *from == n)
                    {
                        *number = (*to).into();
                    }
                }
                Value::Array(items) => items.iter_mut().for_each(|v| walk(v, names, ids)),
                Value::Object(map) => map.values_mut().for_each(|v| walk(v, names, ids)),
                Value::Null | Value::Bool(_) => {}
            }
        }
        let mut out = self.clone();
        for entry in &mut out.entries {
            entry.args.iter_mut().for_each(|v| walk(v, names, ids));
            walk(&mut entry.answer, names, ids);
        }
        out
    }

    /// How many entries are calls named `call`.
    pub fn count(&self, call: &str) -> usize {
        self.entries.iter().filter(|e| e.call == call).count()
    }
}

/// Bytes as hexadecimal text.
fn hex(bytes: &[u8]) -> Value {
    Value::String(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn unhex(value: &Value) -> Option<Vec<u8>> {
    let text = value.as_str()?;
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

fn entries_value(rows: &[LeaderboardEntry]) -> Value {
    rows.iter()
        .map(|row| json!({ "rank": row.rank, "user": row.user, "score": row.score }))
        .collect()
}

fn entries_from(value: &Value) -> Option<Vec<LeaderboardEntry>> {
    value
        .as_array()?
        .iter()
        .map(|row| {
            Some(LeaderboardEntry {
                rank: u32::try_from(row["rank"].as_u64()?).ok()?,
                user: row["user"].as_str()?.to_owned(),
                score: row["score"].as_i64()?,
            })
        })
        .collect()
}

fn data_value(data: &BTreeMap<String, String>) -> Value {
    Value::Object(
        data.iter()
            .map(|(k, v)| (k.clone(), Value::String(v.clone())))
            .collect(),
    )
}

fn data_from(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

fn lobby_value(lobby: &Lobby) -> Value {
    json!({
        "id": lobby.id,
        "owner": lobby.owner,
        "members": lobby.members,
        "max_members": lobby.max_members,
        "data": data_value(&lobby.data),
    })
}

fn lobby_from(value: &Value) -> Option<Lobby> {
    Some(Lobby {
        id: value["id"].as_u64()?,
        owner: value["owner"].as_str()?.to_owned(),
        members: value["members"]
            .as_array()?
            .iter()
            .filter_map(|m| Some(m.as_str()?.to_owned()))
            .collect(),
        max_members: u32::try_from(value["max_members"].as_u64()?).ok()?,
        data: data_from(&value["data"]),
    })
}

fn listing_value(listing: &LobbyListing) -> Value {
    json!({
        "id": listing.id,
        "members": listing.members,
        "max_members": listing.max_members,
        "data": data_value(&listing.data),
    })
}

fn listing_from(value: &Value) -> Option<LobbyListing> {
    Some(LobbyListing {
        id: value["id"].as_u64()?,
        members: u32::try_from(value["members"].as_u64()?).ok()?,
        max_members: u32::try_from(value["max_members"].as_u64()?).ok()?,
        data: data_from(&value["data"]),
    })
}

fn range_value(range: ScoreRange) -> Value {
    match range {
        ScoreRange::Top { first, last } => json!(["top", first, last]),
        ScoreRange::AroundPlayer { before, after } => json!(["around", before, after]),
        ScoreRange::Friends => json!(["friends"]),
    }
}

fn query_value(query: &LobbyQuery) -> Value {
    Value::String(format!("{query:?}"))
}

fn auth_value(state: &AuthState) -> Value {
    match state {
        AuthState::Pending => json!("pending"),
        AuthState::Valid => json!("valid"),
        AuthState::Invalid(why) => json!({ "invalid": why }),
    }
}

fn auth_from(value: &Value) -> AuthState {
    match value {
        Value::String(s) if s == "pending" => AuthState::Pending,
        Value::String(s) if s == "valid" => AuthState::Valid,
        _ => AuthState::Invalid(
            value["invalid"]
                .as_str()
                .unwrap_or("the replay had no answer")
                .to_owned(),
        ),
    }
}

fn opt<T>(value: Option<T>, to: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Null, to)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A transcript being written, shared with the relay and the ticket check it hands out.
type Log = Arc<Mutex<Transcript>>;

fn record(log: &Log, call: &str, args: Vec<Value>, answer: Value) {
    lock(log).entries.push(Entry {
        call: call.to_owned(),
        args,
        answer,
    });
}

const STATES: [(WorkshopState, &str); 5] = [
    (WorkshopState::Idle, "idle"),
    (WorkshopState::Working, "working"),
    (WorkshopState::Done, "done"),
    (WorkshopState::Failed, "failed"),
    (WorkshopState::NeedsAgreement, "needs agreement"),
];

fn state_name(state: WorkshopState) -> &'static str {
    (STATES.iter().find(|(s, _)| *s == state)).map_or("idle", |(_, name)| name)
}

/// An upload without its folder, which says where a player's files are.
fn upload_args(upload: &WorkshopUpload) -> Vec<Value> {
    vec![
        json!(upload.item),
        json!(upload.title),
        json!(upload.description),
        json!(upload.tags),
        json!(upload.visibility),
        json!(upload.note),
    ]
}

/// A backend that writes down every call to another and its answer: see the module's
/// documentation.
pub struct CapturingServices {
    inner: Box<dyn PlatformServices>,
    log: Log,
}

impl fmt::Debug for CapturingServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CapturingServices")
            .field("inner", &self.inner)
            .field("calls", &lock(&self.log).entries.len())
            .finish()
    }
}

impl CapturingServices {
    /// Captures `inner`, starting with its name and the player's.
    pub fn new(inner: Box<dyn PlatformServices>) -> Self {
        let log: Log = Arc::default();
        record(&log, "backend", Vec::new(), json!(inner.backend()));
        Self { inner, log }
    }

    /// The calls so far.
    pub fn transcript(&self) -> Transcript {
        lock(&self.log).clone()
    }

    /// A handle on the transcript that stays valid after the services are dropped (a game
    /// keeps them in its world until it ends).
    pub fn shared_transcript(&self) -> Arc<Mutex<Transcript>> {
        Arc::clone(&self.log)
    }

    fn note(&self, call: &str, args: Vec<Value>, answer: Value) {
        record(&self.log, call, args, answer);
    }
}

impl PlatformServices for CapturingServices {
    fn backend(&self) -> &str {
        self.inner.backend()
    }
    fn user_name(&self) -> Option<String> {
        let name = self.inner.user_name();
        self.note("user_name", vec![], opt(name.clone(), Value::String));
        name
    }
    fn update(&mut self) {
        self.inner.update();
        self.note("update", vec![], Value::Null);
    }
    fn unavailable_reason(&self) -> Option<&str> {
        self.inner.unavailable_reason()
    }
    fn unlock_achievement(&mut self, id: &str) -> bool {
        let answer = self.inner.unlock_achievement(id);
        self.note("unlock_achievement", vec![json!(id)], json!(answer));
        answer
    }
    fn achievement(&self, id: &str) -> Option<bool> {
        let answer = self.inner.achievement(id);
        self.note("achievement", vec![json!(id)], opt(answer, Value::Bool));
        answer
    }
    fn clear_achievement(&mut self, id: &str) -> bool {
        let answer = self.inner.clear_achievement(id);
        self.note("clear_achievement", vec![json!(id)], json!(answer));
        answer
    }
    fn set_stat(&mut self, name: &str, value: f64) -> bool {
        let answer = self.inner.set_stat(name, value);
        self.note("set_stat", vec![json!(name), json!(value)], json!(answer));
        answer
    }
    fn stat(&self, name: &str) -> Option<f64> {
        let answer = self.inner.stat(name);
        self.note("stat", vec![json!(name)], opt(answer, |v| json!(v)));
        answer
    }
    fn store_stats(&mut self) -> bool {
        let answer = self.inner.store_stats();
        self.note("store_stats", vec![], json!(answer));
        answer
    }
    fn submit_score(&mut self, board: &str, score: i64) -> bool {
        let answer = self.inner.submit_score(board, score);
        self.note(
            "submit_score",
            vec![json!(board), json!(score)],
            json!(answer),
        );
        answer
    }
    fn scores(&self, board: &str) -> Option<Vec<LeaderboardEntry>> {
        let answer = self.inner.scores(board);
        self.note(
            "scores",
            vec![json!(board)],
            opt(answer.as_deref(), entries_value),
        );
        answer
    }
    fn request_scores(&mut self, board: &str, range: ScoreRange) -> bool {
        let answer = self.inner.request_scores(board, range);
        self.note(
            "request_scores",
            vec![json!(board), range_value(range)],
            json!(answer),
        );
        answer
    }
    fn set_presence(&mut self, key: &str, value: &str) -> bool {
        let answer = self.inner.set_presence(key, value);
        self.note(
            "set_presence",
            vec![json!(key), json!(value)],
            json!(answer),
        );
        answer
    }
    fn clear_presence(&mut self) {
        self.inner.clear_presence();
        self.note("clear_presence", vec![], Value::Null);
    }
    fn cloud_write(&mut self, name: &str, data: &[u8]) -> bool {
        let answer = self.inner.cloud_write(name, data);
        self.note("cloud_write", vec![json!(name), hex(data)], json!(answer));
        answer
    }
    fn cloud_read(&self, name: &str) -> Option<Vec<u8>> {
        let answer = self.inner.cloud_read(name);
        self.note("cloud_read", vec![json!(name)], opt(answer.as_deref(), hex));
        answer
    }
    fn cloud_files(&self) -> Vec<String> {
        let answer = self.inner.cloud_files();
        self.note("cloud_files", vec![], json!(answer));
        answer
    }
    fn cloud_delete(&mut self, name: &str) -> bool {
        let answer = self.inner.cloud_delete(name);
        self.note("cloud_delete", vec![json!(name)], json!(answer));
        answer
    }
    fn overlay_active(&self) -> bool {
        let answer = self.inner.overlay_active();
        self.note("overlay_active", vec![], json!(answer));
        answer
    }
    fn open_overlay(&mut self, page: OverlayPage) -> bool {
        let answer = self.inner.open_overlay(page);
        self.note(
            "open_overlay",
            vec![json!(page.steam_name())],
            json!(answer),
        );
        answer
    }
    fn dlc_owned(&self, app_id: u32) -> bool {
        let answer = self.inner.dlc_owned(app_id);
        self.note("dlc_owned", vec![json!(app_id)], json!(answer));
        answer
    }
    fn open_store(&mut self, app_id: u32, add_to_cart: bool) -> bool {
        let answer = self.inner.open_store(app_id, add_to_cart);
        self.note(
            "open_store",
            vec![json!(app_id), json!(add_to_cart)],
            json!(answer),
        );
        answer
    }
    fn take_dlc_installed(&mut self) -> Option<u32> {
        let answer = self.inner.take_dlc_installed();
        self.note("take_dlc_installed", vec![], opt(answer, |v| json!(v)));
        answer
    }
    fn workshop_publish(&mut self, upload: &WorkshopUpload) -> bool {
        let answer = self.inner.workshop_publish(upload);
        self.note("workshop_publish", upload_args(upload), json!(answer));
        answer
    }
    fn workshop_status(&self) -> Option<WorkshopStatus> {
        let answer = self.inner.workshop_status();
        let said = opt(answer, |s| {
            json!([state_name(s.state), s.item, s.bytes_sent, s.bytes])
        });
        self.note("workshop_status", vec![], said);
        answer
    }
    fn workshop_subscribe(&mut self, item: u64, on: bool) -> bool {
        let answer = self.inner.workshop_subscribe(item, on);
        self.note(
            "workshop_subscribe",
            vec![json!(item), json!(on)],
            json!(answer),
        );
        answer
    }
    fn workshop_items(&self) -> Vec<WorkshopItem> {
        let answer = self.inner.workshop_items();
        let said: Vec<Value> = (answer.iter())
            .map(|i| json!([i.item, i.installed, i.fetching]))
            .collect();
        self.note("workshop_items", vec![], json!(said));
        answer
    }
    fn open_workshop(&mut self, item: u64) -> bool {
        let answer = self.inner.open_workshop(item);
        self.note("open_workshop", vec![json!(item)], json!(answer));
        answer
    }
    fn create_lobby(&mut self, max_members: u32, public: bool) -> Option<u64> {
        let answer = self.inner.create_lobby(max_members, public);
        self.note(
            "create_lobby",
            vec![json!(max_members), json!(public)],
            opt(answer, |v| json!(v)),
        );
        answer
    }
    fn join_lobby(&mut self, id: u64) -> bool {
        let answer = self.inner.join_lobby(id);
        self.note("join_lobby", vec![json!(id)], json!(answer));
        answer
    }
    fn leave_lobby(&mut self) {
        self.inner.leave_lobby();
        self.note("leave_lobby", vec![], Value::Null);
    }
    fn lobby(&self) -> Option<Lobby> {
        let answer = self.inner.lobby();
        self.note("lobby", vec![], opt(answer.as_ref(), lobby_value));
        answer
    }
    fn set_lobby_data(&mut self, key: &str, value: &str) -> bool {
        let answer = self.inner.set_lobby_data(key, value);
        self.note(
            "set_lobby_data",
            vec![json!(key), json!(value)],
            json!(answer),
        );
        answer
    }
    fn hand_lobby_to(&mut self, relay_id: u64) -> bool {
        let answer = self.inner.hand_lobby_to(relay_id);
        self.note("hand_lobby_to", vec![json!(relay_id)], json!(answer));
        answer
    }
    fn invite(&mut self, friend: Option<&str>) -> bool {
        let answer = self.inner.invite(friend);
        self.note("invite", vec![opt(friend, |f| json!(f))], json!(answer));
        answer
    }
    fn take_invite(&mut self) -> Option<u64> {
        let answer = self.inner.take_invite();
        self.note("take_invite", vec![], opt(answer, |v| json!(v)));
        answer
    }
    fn relay(&self) -> Option<Box<dyn DatagramRelay>> {
        let relay = self.inner.relay();
        self.note("relay", vec![], json!(relay.is_some()));
        relay.map(|inner| {
            Box::new(CapturingRelay {
                inner,
                log: Arc::clone(&self.log),
            }) as Box<dyn DatagramRelay>
        })
    }
    fn lobby_host_relay_id(&self) -> Option<u64> {
        let answer = self.inner.lobby_host_relay_id();
        self.note("lobby_host_relay_id", vec![], opt(answer, |v| json!(v)));
        answer
    }
    fn search_lobbies(&mut self, query: &LobbyQuery) -> Option<Vec<LobbyListing>> {
        let answer = self.inner.search_lobbies(query);
        self.note(
            "search_lobbies",
            vec![query_value(query)],
            opt(answer.as_deref(), |found| {
                found.iter().map(listing_value).collect()
            }),
        );
        answer
    }
    fn auth_ticket(&mut self) -> Option<(u64, Vec<u8>)> {
        let answer = self.inner.auth_ticket();
        self.note(
            "auth_ticket",
            vec![],
            opt(answer.as_ref(), |(id, ticket)| json!([id, hex(ticket)])),
        );
        answer
    }
    fn ticket_checker(&self) -> Option<Box<dyn AuthTickets>> {
        let checker = self.inner.ticket_checker();
        self.note("ticket_checker", vec![], json!(checker.is_some()));
        checker.map(|inner| {
            Box::new(CapturingTickets {
                inner,
                log: Arc::clone(&self.log),
            }) as Box<dyn AuthTickets>
        })
    }
}

/// The store's relay, written down datagram by datagram.
struct CapturingRelay {
    inner: Box<dyn DatagramRelay>,
    log: Log,
}

impl fmt::Debug for CapturingRelay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CapturingRelay").finish_non_exhaustive()
    }
}

impl DatagramRelay for CapturingRelay {
    fn self_id(&self) -> u64 {
        let id = self.inner.self_id();
        record(&self.log, "relay.self_id", vec![], json!(id));
        id
    }
    fn send(&mut self, to: u64, packet: &[u8]) {
        self.inner.send(to, packet);
        record(
            &self.log,
            "relay.send",
            vec![json!(to), hex(packet)],
            Value::Null,
        );
    }
    fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
        let answer = self.inner.receive();
        // Empty polls are many and say nothing: only datagrams that came are kept.
        if let Some((from, packet)) = &answer {
            record(
                &self.log,
                "relay.receive",
                vec![],
                json!([from, hex(packet)]),
            );
        }
        answer
    }
}

/// The store's ticket check, written down.
struct CapturingTickets {
    inner: Box<dyn AuthTickets>,
    log: Log,
}

impl fmt::Debug for CapturingTickets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CapturingTickets").finish_non_exhaustive()
    }
}

impl AuthTickets for CapturingTickets {
    fn begin(&mut self, user: u64, ticket: &[u8]) -> Result<(), String> {
        let answer = self.inner.begin(user, ticket);
        record(
            &self.log,
            "tickets.begin",
            vec![json!(user), hex(ticket)],
            match &answer {
                Ok(()) => json!(true),
                Err(why) => json!({ "error": why }),
            },
        );
        answer
    }
    fn poll(&mut self, user: u64) -> AuthState {
        let answer = self.inner.poll(user);
        record(
            &self.log,
            "tickets.poll",
            vec![json!(user)],
            auth_value(&answer),
        );
        answer
    }
    fn end(&mut self, user: u64) {
        self.inner.end(user);
        record(&self.log, "tickets.end", vec![json!(user)], Value::Null);
    }
}

/// Where a replay is in its transcript, and what it answered.
#[derive(Debug, Default)]
struct Cursor {
    script: VecDeque<Entry>,
    /// What the replay answered, as a capture of it would have written.
    served: Transcript,
    /// Calls the transcript did not have next, with what it had.
    mismatches: Vec<String>,
}

type Shared = Arc<Mutex<Cursor>>;

/// Answers `call` from the transcript: its answer when it is the next entry, `Null` (and a
/// mismatch) otherwise. Relay polls that find no datagram next answer `None` without one.
fn answer(cursor: &Shared, call: &str, args: Vec<Value>) -> Value {
    let mut cursor = lock(cursor);
    let next = cursor.script.front();
    let answer = match next {
        Some(entry) if entry.call == call && entry.args == args => {
            let entry = cursor.script.pop_front().expect("looked at above");
            entry.answer
        }
        // An empty relay poll is not written down: one with no datagram next is just that.
        _ if call == "relay.receive" => return Value::Null,
        _ => {
            let had = next.map_or_else(|| "the end".to_owned(), Entry::to_line);
            let asked = Entry {
                call: call.to_owned(),
                args: args.clone(),
                answer: Value::Null,
            };
            cursor.mismatches.push(format!(
                "asked {} where the transcript has {had}",
                asked.to_line()
            ));
            Value::Null
        }
    };
    cursor.served.entries.push(Entry {
        call: call.to_owned(),
        args,
        answer: answer.clone(),
    });
    answer
}

/// A backend that answers from a [`Transcript`], with no store: see the module's
/// documentation.
#[derive(Debug)]
pub struct ReplayServices {
    cursor: Shared,
    backend: String,
}

impl ReplayServices {
    pub fn new(transcript: &Transcript) -> Self {
        let mut script: VecDeque<Entry> = transcript.entries.iter().cloned().collect();
        let backend = match script.front() {
            Some(entry) if entry.call == "backend" => {
                let entry = script.pop_front().expect("looked at above");
                entry.answer.as_str().unwrap_or("replay").to_owned()
            }
            _ => "replay".to_owned(),
        };
        let mut served = Transcript::default();
        served.entries.push(Entry {
            call: "backend".into(),
            args: Vec::new(),
            answer: json!(backend),
        });
        Self {
            cursor: Arc::new(Mutex::new(Cursor {
                script,
                served,
                mismatches: Vec::new(),
            })),
            backend,
        }
    }

    /// What the replay answered, written as a capture of it would have been: the same bytes as
    /// the transcript it replays when the run asked the same.
    pub fn transcript(&self) -> Transcript {
        lock(&self.cursor).served.clone()
    }

    /// A handle on the replay's state that stays valid after the services are dropped.
    pub fn handle(&self) -> ReplayHandle {
        ReplayHandle(Arc::clone(&self.cursor))
    }

    /// Calls the transcript did not have where they were asked.
    pub fn mismatches(&self) -> Vec<String> {
        lock(&self.cursor).mismatches.clone()
    }

    /// Entries the run never asked for.
    pub fn unplayed(&self) -> usize {
        lock(&self.cursor).script.len()
    }

    fn ask(&self, call: &str, args: Vec<Value>) -> Value {
        answer(&self.cursor, call, args)
    }
}

/// The state of a [`ReplayServices`] after a game has dropped it.
#[derive(Debug, Clone)]
pub struct ReplayHandle(Shared);

impl ReplayHandle {
    pub fn transcript(&self) -> Transcript {
        lock(&self.0).served.clone()
    }
    pub fn mismatches(&self) -> Vec<String> {
        lock(&self.0).mismatches.clone()
    }
    pub fn unplayed(&self) -> usize {
        lock(&self.0).script.len()
    }
}

impl PlatformServices for ReplayServices {
    fn backend(&self) -> &str {
        &self.backend
    }
    fn user_name(&self) -> Option<String> {
        self.ask("user_name", vec![]).as_str().map(str::to_owned)
    }
    fn update(&mut self) {
        self.ask("update", vec![]);
    }
    fn unlock_achievement(&mut self, id: &str) -> bool {
        self.ask("unlock_achievement", vec![json!(id)]) == json!(true)
    }
    fn achievement(&self, id: &str) -> Option<bool> {
        self.ask("achievement", vec![json!(id)]).as_bool()
    }
    fn clear_achievement(&mut self, id: &str) -> bool {
        self.ask("clear_achievement", vec![json!(id)]) == json!(true)
    }
    fn set_stat(&mut self, name: &str, value: f64) -> bool {
        self.ask("set_stat", vec![json!(name), json!(value)]) == json!(true)
    }
    fn stat(&self, name: &str) -> Option<f64> {
        self.ask("stat", vec![json!(name)]).as_f64()
    }
    fn store_stats(&mut self) -> bool {
        self.ask("store_stats", vec![]) == json!(true)
    }
    fn submit_score(&mut self, board: &str, score: i64) -> bool {
        self.ask("submit_score", vec![json!(board), json!(score)]) == json!(true)
    }
    fn scores(&self, board: &str) -> Option<Vec<LeaderboardEntry>> {
        entries_from(&self.ask("scores", vec![json!(board)]))
    }
    fn request_scores(&mut self, board: &str, range: ScoreRange) -> bool {
        self.ask("request_scores", vec![json!(board), range_value(range)]) == json!(true)
    }
    fn set_presence(&mut self, key: &str, value: &str) -> bool {
        self.ask("set_presence", vec![json!(key), json!(value)]) == json!(true)
    }
    fn clear_presence(&mut self) {
        self.ask("clear_presence", vec![]);
    }
    fn cloud_write(&mut self, name: &str, data: &[u8]) -> bool {
        self.ask("cloud_write", vec![json!(name), hex(data)]) == json!(true)
    }
    fn cloud_read(&self, name: &str) -> Option<Vec<u8>> {
        unhex(&self.ask("cloud_read", vec![json!(name)]))
    }
    fn cloud_files(&self) -> Vec<String> {
        self.ask("cloud_files", vec![])
            .as_array()
            .map(|files| {
                files
                    .iter()
                    .filter_map(|f| Some(f.as_str()?.to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    }
    fn cloud_delete(&mut self, name: &str) -> bool {
        self.ask("cloud_delete", vec![json!(name)]) == json!(true)
    }
    fn overlay_active(&self) -> bool {
        self.ask("overlay_active", vec![]) == json!(true)
    }
    fn open_overlay(&mut self, page: OverlayPage) -> bool {
        self.ask("open_overlay", vec![json!(page.steam_name())]) == json!(true)
    }
    fn dlc_owned(&self, app_id: u32) -> bool {
        self.ask("dlc_owned", vec![json!(app_id)]) == json!(true)
    }
    fn open_store(&mut self, app_id: u32, add_to_cart: bool) -> bool {
        self.ask("open_store", vec![json!(app_id), json!(add_to_cart)]) == json!(true)
    }
    fn take_dlc_installed(&mut self) -> Option<u32> {
        self.ask("take_dlc_installed", vec![])
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
    }
    fn workshop_publish(&mut self, upload: &WorkshopUpload) -> bool {
        self.ask("workshop_publish", upload_args(upload)) == json!(true)
    }
    fn workshop_status(&self) -> Option<WorkshopStatus> {
        let said = self.ask("workshop_status", vec![]);
        Some(WorkshopStatus {
            state: (STATES.iter()).find(|(_, name)| said[0] == json!(name))?.0,
            item: said[1].as_u64()?,
            bytes_sent: said[2].as_u64()?,
            bytes: said[3].as_u64()?,
        })
    }
    fn workshop_subscribe(&mut self, item: u64, on: bool) -> bool {
        self.ask("workshop_subscribe", vec![json!(item), json!(on)]) == json!(true)
    }
    fn workshop_items(&self) -> Vec<WorkshopItem> {
        let said = self.ask("workshop_items", vec![]);
        (said.as_array().into_iter().flatten())
            .filter_map(|i| {
                Some(WorkshopItem {
                    item: i[0].as_u64()?,
                    installed: i[1].as_bool()?,
                    fetching: i[2].as_bool()?,
                    folder: None,
                })
            })
            .collect()
    }
    fn open_workshop(&mut self, item: u64) -> bool {
        self.ask("open_workshop", vec![json!(item)]) == json!(true)
    }
    fn create_lobby(&mut self, max_members: u32, public: bool) -> Option<u64> {
        self.ask("create_lobby", vec![json!(max_members), json!(public)])
            .as_u64()
    }
    fn join_lobby(&mut self, id: u64) -> bool {
        self.ask("join_lobby", vec![json!(id)]) == json!(true)
    }
    fn leave_lobby(&mut self) {
        self.ask("leave_lobby", vec![]);
    }
    fn lobby(&self) -> Option<Lobby> {
        lobby_from(&self.ask("lobby", vec![]))
    }
    fn set_lobby_data(&mut self, key: &str, value: &str) -> bool {
        self.ask("set_lobby_data", vec![json!(key), json!(value)]) == json!(true)
    }
    fn hand_lobby_to(&mut self, relay_id: u64) -> bool {
        self.ask("hand_lobby_to", vec![json!(relay_id)]) == json!(true)
    }
    fn invite(&mut self, friend: Option<&str>) -> bool {
        self.ask("invite", vec![opt(friend, |f| json!(f))]) == json!(true)
    }
    fn take_invite(&mut self) -> Option<u64> {
        self.ask("take_invite", vec![]).as_u64()
    }
    fn relay(&self) -> Option<Box<dyn DatagramRelay>> {
        (self.ask("relay", vec![]) == json!(true)).then(|| {
            Box::new(ReplayRelay {
                cursor: Arc::clone(&self.cursor),
            }) as Box<dyn DatagramRelay>
        })
    }
    fn lobby_host_relay_id(&self) -> Option<u64> {
        self.ask("lobby_host_relay_id", vec![]).as_u64()
    }
    fn search_lobbies(&mut self, query: &LobbyQuery) -> Option<Vec<LobbyListing>> {
        self.ask("search_lobbies", vec![query_value(query)])
            .as_array()
            .map(|found| found.iter().filter_map(listing_from).collect())
    }
    fn auth_ticket(&mut self) -> Option<(u64, Vec<u8>)> {
        let answer = self.ask("auth_ticket", vec![]);
        Some((answer[0].as_u64()?, unhex(&answer[1])?))
    }
    fn ticket_checker(&self) -> Option<Box<dyn AuthTickets>> {
        (self.ask("ticket_checker", vec![]) == json!(true)).then(|| {
            Box::new(ReplayTickets {
                cursor: Arc::clone(&self.cursor),
            }) as Box<dyn AuthTickets>
        })
    }
}

#[derive(Debug)]
struct ReplayRelay {
    cursor: Shared,
}

impl DatagramRelay for ReplayRelay {
    fn self_id(&self) -> u64 {
        answer(&self.cursor, "relay.self_id", vec![])
            .as_u64()
            .unwrap_or(0)
    }
    fn send(&mut self, to: u64, packet: &[u8]) {
        answer(&self.cursor, "relay.send", vec![json!(to), hex(packet)]);
    }
    fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
        let answer = answer(&self.cursor, "relay.receive", vec![]);
        Some((answer[0].as_u64()?, unhex(&answer[1])?))
    }
}

#[derive(Debug)]
struct ReplayTickets {
    cursor: Shared,
}

impl AuthTickets for ReplayTickets {
    fn begin(&mut self, user: u64, ticket: &[u8]) -> Result<(), String> {
        let answer = answer(
            &self.cursor,
            "tickets.begin",
            vec![json!(user), hex(ticket)],
        );
        match answer {
            Value::Bool(true) => Ok(()),
            other => Err(other["error"]
                .as_str()
                .unwrap_or("the replay had no answer")
                .to_owned()),
        }
    }
    fn poll(&mut self, user: u64) -> AuthState {
        auth_from(&answer(&self.cursor, "tickets.poll", vec![json!(user)]))
    }
    fn end(&mut self, user: u64) {
        answer(&self.cursor, "tickets.end", vec![json!(user)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LobbyComparison, RecordingServices};

    /// A session a game might have with a store: everything the trait offers, once or twice.
    fn session(services: &mut dyn PlatformServices) -> Vec<String> {
        let mut seen = Vec::new();
        services.update();
        seen.push(format!("{:?}", services.user_name()));
        seen.push(format!("{}", services.unlock_achievement("first_kill")));
        seen.push(format!("{:?}", services.achievement("first_kill")));
        seen.push(format!("{:?}", services.achievement("nope")));
        seen.push(format!("{}", services.set_stat("kills", 3.5)));
        seen.push(format!("{:?}", services.stat("kills")));
        seen.push(format!("{}", services.store_stats()));
        services.submit_score("time", 90);
        seen.push(format!(
            "{}",
            services.request_scores("time", ScoreRange::Top { first: 1, last: 10 })
        ));
        seen.push(format!("{:?}", services.scores("time")));
        seen.push(format!(
            "{}",
            services.set_presence("status", "In the ring")
        ));
        seen.push(format!(
            "{}",
            services.cloud_write("saves/a.ron", b"\x00save\xff")
        ));
        seen.push(format!("{:?}", services.cloud_read("saves/a.ron")));
        seen.push(format!("{:?}", services.cloud_files()));
        seen.push(format!(
            "{}",
            services.open_overlay(OverlayPage::Achievements)
        ));
        seen.push(format!("{}", services.dlc_owned(1001)));
        let lobby = services.create_lobby(4, true);
        seen.push(format!("{lobby:?}"));
        seen.push(format!("{}", services.set_lobby_data("mode", "coop")));
        seen.push(format!("{:?}", services.lobby()));
        seen.push(format!(
            "{:?}",
            services.search_lobbies(&LobbyQuery::default().text(
                "mode",
                LobbyComparison::Equal,
                "coop"
            ))
        ));
        seen.push(format!("{:?}", services.auth_ticket()));
        if let Some(mut checker) = services.ticket_checker() {
            seen.push(format!("{:?}", checker.begin(7, b"recording ticket 7")));
            seen.push(format!("{:?}", checker.poll(7)));
            checker.end(7);
        }
        seen.push(format!("{}", services.cloud_delete("saves/a.ron")));
        services.leave_lobby();
        seen
    }

    fn store() -> RecordingServices {
        RecordingServices {
            tickets: true,
            user_id: 76_561_198_000_000_042,
            ..RecordingServices::new(&["first_kill"])
        }
    }

    #[test]
    fn a_captured_session_replays_byte_for_byte() {
        let mut capture = CapturingServices::new(Box::new(store()));
        let live = session(&mut capture);
        let text = capture.transcript().to_text();
        assert!(text.starts_with("{\"call\":\"backend\",\"answer\":\"recording\"}\n"));

        let transcript = Transcript::parse(&text).unwrap();
        let mut replay = ReplayServices::new(&transcript);
        assert_eq!(replay.backend(), "recording");
        let replayed = session(&mut replay);
        assert_eq!(replayed, live, "the same answers");
        assert_eq!(replay.mismatches(), Vec::<String>::new());
        assert_eq!(replay.unplayed(), 0);
        assert_eq!(replay.transcript().to_text(), text, "byte for byte");
    }

    #[test]
    fn a_replay_says_where_a_run_asked_something_else() {
        let mut capture = CapturingServices::new(Box::new(store()));
        capture.unlock_achievement("first_kill");
        capture.set_stat("kills", 1.0);
        let mut replay = ReplayServices::new(&capture.transcript());
        assert!(
            !replay.unlock_achievement("other"),
            "not in the transcript: no answer"
        );
        let mismatches = replay.mismatches();
        assert_eq!(mismatches.len(), 1);
        assert!(mismatches[0].contains("\"other\""), "{mismatches:?}");
        assert!(mismatches[0].contains("first_kill"), "{mismatches:?}");
    }

    #[test]
    fn a_relays_datagrams_replay_in_order() {
        #[derive(Debug)]
        struct Echo(VecDeque<(u64, Vec<u8>)>);
        impl DatagramRelay for Echo {
            fn self_id(&self) -> u64 {
                5
            }
            fn send(&mut self, to: u64, packet: &[u8]) {
                self.0.push_back((to, packet.to_vec()));
            }
            fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
                self.0.pop_front()
            }
        }
        #[derive(Debug, Default)]
        struct WithRelay(RecordingServices);
        impl PlatformServices for WithRelay {
            fn backend(&self) -> &str {
                "steam"
            }
            fn unlock_achievement(&mut self, id: &str) -> bool {
                self.0.unlock_achievement(id)
            }
            fn achievement(&self, id: &str) -> Option<bool> {
                self.0.achievement(id)
            }
            fn clear_achievement(&mut self, id: &str) -> bool {
                self.0.clear_achievement(id)
            }
            fn set_stat(&mut self, n: &str, v: f64) -> bool {
                self.0.set_stat(n, v)
            }
            fn stat(&self, n: &str) -> Option<f64> {
                self.0.stat(n)
            }
            fn store_stats(&mut self) -> bool {
                true
            }
            fn submit_score(&mut self, b: &str, s: i64) -> bool {
                self.0.submit_score(b, s)
            }
            fn set_presence(&mut self, k: &str, v: &str) -> bool {
                self.0.set_presence(k, v)
            }
            fn clear_presence(&mut self) {}
            fn cloud_write(&mut self, n: &str, d: &[u8]) -> bool {
                self.0.cloud_write(n, d)
            }
            fn cloud_read(&self, n: &str) -> Option<Vec<u8>> {
                self.0.cloud_read(n)
            }
            fn cloud_files(&self) -> Vec<String> {
                self.0.cloud_files()
            }
            fn relay(&self) -> Option<Box<dyn DatagramRelay>> {
                Some(Box::new(Echo(VecDeque::new())))
            }
        }
        let drive = |services: &dyn PlatformServices| {
            let mut relay = services.relay().unwrap();
            let mut got = vec![relay.self_id().to_string()];
            relay.send(9, b"hello");
            got.push(format!("{:?}", relay.receive()));
            got.push(format!("{:?}", relay.receive()));
            relay.send(9, b"again");
            got.push(format!("{:?}", relay.receive()));
            got
        };
        let capture = CapturingServices::new(Box::new(WithRelay::default()));
        let live = drive(&capture);
        let transcript = capture.transcript();
        assert_eq!(
            transcript.count("relay.receive"),
            2,
            "empty polls are not kept"
        );
        let replay = ReplayServices::new(&transcript);
        assert_eq!(drive(&replay), live);
        assert!(replay.mismatches().is_empty(), "{:?}", replay.mismatches());
        assert_eq!(replay.transcript().to_text(), transcript.to_text());
    }

    #[test]
    fn redaction_replaces_names_and_ids_everywhere() {
        let mut capture = CapturingServices::new(Box::new(RecordingServices {
            user: "Real Name".into(),
            tickets: true,
            user_id: 76_561_198_012_345_678,
            ..RecordingServices::new(&[])
        }));
        capture.user_name();
        capture.auth_ticket();
        let text = capture
            .transcript()
            .redacted(
                &[("Real Name", "player")],
                &[(76_561_198_012_345_678, 76_561_197_960_265_729)],
            )
            .to_text();
        assert!(
            !text.contains("Real Name") && !text.contains("76561198012345678"),
            "{text}"
        );
        assert!(
            text.contains("\"player\"") && text.contains("76561197960265729"),
            "{text}"
        );
    }
}

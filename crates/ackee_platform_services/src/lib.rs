//! Platform services (Phase 44b): what a store's client gives a game -- achievements, stats,
//! leaderboards, rich presence, cloud saves, an overlay and the DLC the player owns -- behind one
//! trait, so gameplay and the engine call the same functions whichever store, if any, the game
//! was started from.
//!
//! # Backends
//!
//! - [`NullServices`]: no store. Everything answers "not there": nothing unlocks, nothing is
//!   stored, the overlay never opens. A game started outside a store, and every game whose store
//!   library is missing, runs on it.
//! - [`RecordingServices`]: keeps everything in memory and writes down every call, in order. Tests
//!   and replays run on it, so what a run unlocked can be checked without a store.
//! - [`steam::SteamServices`]: Valve's Steamworks, through `ackee_steam`, a shim loaded at run
//!   time as `ackee_ngx` is for DLSS (ADR 0082). No part of Valve's SDK is in this repository or
//!   linked into the engine: the shim is built only where `STEAMWORKS_SDK` names the SDK, and a
//!   game without the shim, without `steam_api64.dll`/`libsteam_api.so` beside it, or started
//!   without Steam running, falls back to the null backend with the reason.
//!
//! Every call is made on the main thread, once a frame or when gameplay asks; a backend that
//! hears back later (Steam's callbacks) does so in [`PlatformServices::update`].
//!
//! # DLC without a store
//!
//! `ACKEE_FAKE_DLC=<id>,<id>,...` makes [`Services::dlc_owned`] true for those app ids whatever
//! the backend, and [`Services::open_store`] answer that the store opened without reaching one,
//! so a game's tests and screenshots can show what a player who bought the DLC sees. Every DLC
//! asked about and every store page opened is in the run's record either way.

pub mod controllers;
pub mod steam;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;

pub use controllers::{
    CapabilityBits, Controller, ControllerInput, ControllerKind, RecordingControllers, TriggerFeel,
};

/// One row of a leaderboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaderboardEntry {
    pub rank: u32,
    pub user: String,
    pub score: i64,
}

/// A page of the store's overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayPage {
    Friends,
    Achievements,
    Store,
    Settings,
}

impl OverlayPage {
    /// The name Steam's overlay knows the page by.
    pub fn steam_name(self) -> &'static str {
        match self {
            OverlayPage::Friends => "Friends",
            OverlayPage::Achievements => "Achievements",
            OverlayPage::Store => "Store",
            OverlayPage::Settings => "Settings",
        }
    }
}

/// A lobby: a list of players who mean to play together, with the host's address in it
/// (Phase 44c).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lobby {
    pub id: u64,
    pub owner: String,
    pub members: Vec<String>,
    pub max_members: u32,
    /// What the members can read: the host puts its address here.
    pub data: BTreeMap<String, String>,
}

/// The services a store gives a game. See the crate's documentation.
pub trait PlatformServices: Send + Sync + Debug {
    /// The backend's name: `null`, `recording`, `steam`.
    fn backend(&self) -> &str;
    /// The player's name on the store, where there is one.
    fn user_name(&self) -> Option<String> {
        None
    }
    /// Once a frame: hears back from the store.
    fn update(&mut self) {}
    /// Why there is no store, where this backend stands in for one that is off (ABI 1.49's
    /// `platform_services_reason`); `None` for a store that is there.
    fn unavailable_reason(&self) -> Option<&str> {
        None
    }

    // ----- Achievements and stats -----------------------------------------------------------
    /// Unlocks an achievement. Whether the store took it (an unlocked one stays unlocked).
    fn unlock_achievement(&mut self, id: &str) -> bool;
    /// Whether an achievement is unlocked; `None` when the store has no such achievement.
    fn achievement(&self, id: &str) -> Option<bool>;
    /// Locks an achievement again (for testing a game). Whether the store took it.
    fn clear_achievement(&mut self, id: &str) -> bool;
    /// Sets a stat. Whether the store took it.
    fn set_stat(&mut self, name: &str, value: f64) -> bool;
    /// A stat's value; `None` when the store has no such stat.
    fn stat(&self, name: &str) -> Option<f64>;
    /// Sends the achievements and stats changed since the last time to the store.
    fn store_stats(&mut self) -> bool;

    // ----- Leaderboards ---------------------------------------------------------------------
    /// Submits a score, kept where it beats the player's best. Whether the store took it.
    fn submit_score(&mut self, board: &str, score: i64) -> bool;
    /// The leaderboard as last downloaded, best first; `None` before it has been.
    fn scores(&self, _board: &str) -> Option<Vec<LeaderboardEntry>> {
        None
    }

    // ----- Rich presence --------------------------------------------------------------------
    /// What the player's friends see they are doing: `status` and the store's own keys.
    fn set_presence(&mut self, key: &str, value: &str) -> bool;
    fn clear_presence(&mut self);

    // ----- Cloud saves ----------------------------------------------------------------------
    /// Writes a file to the player's cloud storage. Whether it was written.
    fn cloud_write(&mut self, name: &str, data: &[u8]) -> bool;
    /// Reads a file from it.
    fn cloud_read(&self, name: &str) -> Option<Vec<u8>>;
    /// The files in it.
    fn cloud_files(&self) -> Vec<String>;
    /// Deletes a file from it. Whether it was there and is gone.
    fn cloud_delete(&mut self, _name: &str) -> bool {
        false
    }

    // ----- The overlay ----------------------------------------------------------------------
    /// Whether the store's overlay is over the game (a game pauses for it).
    fn overlay_active(&self) -> bool {
        false
    }
    /// Opens a page of the overlay. Whether there is an overlay to open.
    fn open_overlay(&mut self, _page: OverlayPage) -> bool {
        false
    }

    // ----- DLC ------------------------------------------------------------------------------
    /// Whether the player owns DLC `app_id` and has it installed (Steam's `BIsDlcInstalled`).
    fn dlc_owned(&self, _app_id: u32) -> bool {
        false
    }
    /// Opens the store's overlay on DLC `app_id`'s page, with it put in the cart when
    /// `add_to_cart`. Whether there was an overlay to open.
    fn open_store(&mut self, _app_id: u32, _add_to_cart: bool) -> bool {
        false
    }
    /// A DLC that finished installing since the last call (bought while the game runs), one at a
    /// time.
    fn take_dlc_installed(&mut self) -> Option<u32> {
        None
    }

    // ----- Lobbies (Phase 44c) --------------------------------------------------------------
    /// Creates a lobby with the player in it; its id, `None` without lobbies.
    fn create_lobby(&mut self, _max_members: u32, _public: bool) -> Option<u64> {
        None
    }
    /// Joins a lobby (one the player was invited to, or found). Whether it could.
    fn join_lobby(&mut self, _id: u64) -> bool {
        false
    }
    /// Leaves the lobby the player is in.
    fn leave_lobby(&mut self) {}
    /// The lobby the player is in.
    fn lobby(&self) -> Option<Lobby> {
        None
    }
    /// Sets a value of the lobby's data, as its owner. Whether it could.
    fn set_lobby_data(&mut self, _key: &str, _value: &str) -> bool {
        false
    }
    /// Hands the lobby to the member with this relay id, as its owner (Phase 61): after a host
    /// migration the store may have given the lobby to a player who is not the new host, and
    /// that player passes it on so the host owns it again. Whether the store did.
    fn hand_lobby_to(&mut self, _relay_id: u64) -> bool {
        false
    }
    /// Invites a friend to the lobby (opens the store's invite page without a name).
    fn invite(&mut self, _friend: Option<&str>) -> bool {
        false
    }
    /// An invite the player accepted from outside the game since the last call: the lobby to
    /// join.
    fn take_invite(&mut self) -> Option<u64> {
        None
    }
    /// The store's relay, for a listen server behind NAT (Phase 44c): `ackee_net`'s relay
    /// transport runs over it.
    fn relay(&self) -> Option<Box<dyn DatagramRelay>> {
        None
    }
    /// The relay id of the lobby's owner, who hosts: what a client connects to.
    fn lobby_host_relay_id(&self) -> Option<u64> {
        None
    }

    /// The platform's controller layer (Phase 60b), when it has one and it is on: Steam Input.
    fn controller_input(&mut self) -> Option<&mut dyn ControllerInput> {
        None
    }
}

/// A store's datagram relay (Steam Datagram Relay): what `ackee_net::Relay` runs over, kept
/// here so this crate need not know the network layer.
pub trait DatagramRelay: Send + Sync + Debug {
    fn self_id(&self) -> u64;
    fn send(&mut self, to: u64, packet: &[u8]);
    fn receive(&mut self) -> Option<(u64, Vec<u8>)>;
}

/// No store: see the crate's documentation.
#[derive(Debug, Default)]
pub struct NullServices {
    /// Why there is no store, for the log and the report.
    pub reason: Option<String>,
}

impl PlatformServices for NullServices {
    fn backend(&self) -> &str {
        "null"
    }
    fn unavailable_reason(&self) -> Option<&str> {
        Some(self.reason.as_deref().unwrap_or("no store"))
    }
    fn unlock_achievement(&mut self, _: &str) -> bool {
        false
    }
    fn achievement(&self, _: &str) -> Option<bool> {
        None
    }
    fn clear_achievement(&mut self, _: &str) -> bool {
        false
    }
    fn set_stat(&mut self, _: &str, _: f64) -> bool {
        false
    }
    fn stat(&self, _: &str) -> Option<f64> {
        None
    }
    fn store_stats(&mut self) -> bool {
        false
    }
    fn submit_score(&mut self, _: &str, _: i64) -> bool {
        false
    }
    fn set_presence(&mut self, _: &str, _: &str) -> bool {
        false
    }
    fn clear_presence(&mut self) {}
    fn cloud_write(&mut self, _: &str, _: &[u8]) -> bool {
        false
    }
    fn cloud_read(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn cloud_files(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Everything in memory, every call written down: see the crate's documentation.
///
/// Achievements and stats are known by the names it was made with ([`RecordingServices::new`]),
/// as a store knows the ones the game declared to it, so a misspelt id fails here as it would
/// there. With no names given, every name is known.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RecordingServices {
    /// Every call, in order: `unlock first_blood`, `stat kills 3`, ...
    pub calls: Vec<String>,
    pub known_achievements: Option<BTreeSet<String>>,
    pub unlocked: BTreeSet<String>,
    pub stats: BTreeMap<String, f64>,
    /// Each board's scores by player, best kept.
    pub boards: BTreeMap<String, BTreeMap<String, i64>>,
    pub presence: BTreeMap<String, String>,
    pub cloud: BTreeMap<String, Vec<u8>>,
    /// Whether the overlay is up (a test sets it).
    pub overlay: bool,
    pub stores: u32,
    pub lobbies: BTreeMap<u64, Lobby>,
    pub in_lobby: Option<u64>,
    /// Invites waiting for [`PlatformServices::take_invite`] (a test pushes them).
    pub invites: Vec<u64>,
    /// The DLC the player owns.
    pub dlc: BTreeSet<u32>,
    /// DLC finishing installing, for [`PlatformServices::take_dlc_installed`] (a test pushes
    /// them); each is owned once taken.
    pub dlc_installs: Vec<u32>,
    /// The player's name.
    pub user: String,
    /// A controller layer, when a test gives it one (Phase 60b).
    pub controllers: Option<RecordingControllers>,
}

impl RecordingServices {
    /// A store that knows exactly these achievements.
    pub fn new(achievements: &[&str]) -> Self {
        Self {
            known_achievements: Some(achievements.iter().map(|a| (*a).to_owned()).collect()),
            user: "player".into(),
            ..Self::default()
        }
    }

    fn knows(&self, id: &str) -> bool {
        self.known_achievements
            .as_ref()
            .is_none_or(|known| known.contains(id))
    }
}

impl PlatformServices for RecordingServices {
    fn controller_input(&mut self) -> Option<&mut dyn ControllerInput> {
        self.controllers
            .as_mut()
            .map(|c| c as &mut dyn ControllerInput)
    }

    fn backend(&self) -> &str {
        "recording"
    }
    fn user_name(&self) -> Option<String> {
        Some(self.user.clone())
    }
    fn unlock_achievement(&mut self, id: &str) -> bool {
        self.calls.push(format!("unlock {id}"));
        self.knows(id) && {
            self.unlocked.insert(id.to_owned());
            true
        }
    }
    fn achievement(&self, id: &str) -> Option<bool> {
        self.knows(id).then(|| self.unlocked.contains(id))
    }
    fn clear_achievement(&mut self, id: &str) -> bool {
        self.calls.push(format!("clear {id}"));
        self.knows(id) && {
            self.unlocked.remove(id);
            true
        }
    }
    fn set_stat(&mut self, name: &str, value: f64) -> bool {
        self.calls.push(format!("stat {name} {value}"));
        if !value.is_finite() {
            return false;
        }
        self.stats.insert(name.to_owned(), value);
        true
    }
    fn stat(&self, name: &str) -> Option<f64> {
        self.stats.get(name).copied()
    }
    fn store_stats(&mut self) -> bool {
        self.calls.push("store".into());
        self.stores += 1;
        true
    }
    fn submit_score(&mut self, board: &str, score: i64) -> bool {
        self.calls.push(format!("score {board} {score}"));
        let best = self
            .boards
            .entry(board.to_owned())
            .or_default()
            .entry(self.user.clone())
            .or_insert(score);
        *best = (*best).max(score);
        true
    }
    fn scores(&self, board: &str) -> Option<Vec<LeaderboardEntry>> {
        let board = self.boards.get(board)?;
        let mut rows: Vec<(&String, &i64)> = board.iter().collect();
        rows.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        Some(
            rows.into_iter()
                .enumerate()
                .map(|(i, (user, score))| LeaderboardEntry {
                    rank: i as u32 + 1,
                    user: user.clone(),
                    score: *score,
                })
                .collect(),
        )
    }
    fn set_presence(&mut self, key: &str, value: &str) -> bool {
        self.calls.push(format!("presence {key} {value}"));
        self.presence.insert(key.to_owned(), value.to_owned());
        true
    }
    fn clear_presence(&mut self) {
        self.calls.push("presence cleared".into());
        self.presence.clear();
    }
    fn cloud_write(&mut self, name: &str, data: &[u8]) -> bool {
        self.calls
            .push(format!("cloud write {name} {}", data.len()));
        self.cloud.insert(name.to_owned(), data.to_vec());
        true
    }
    fn cloud_read(&self, name: &str) -> Option<Vec<u8>> {
        self.cloud.get(name).cloned()
    }
    fn cloud_files(&self) -> Vec<String> {
        self.cloud.keys().cloned().collect()
    }
    fn cloud_delete(&mut self, name: &str) -> bool {
        self.calls.push(format!("cloud delete {name}"));
        self.cloud.remove(name).is_some()
    }
    fn overlay_active(&self) -> bool {
        self.overlay
    }
    fn open_overlay(&mut self, page: OverlayPage) -> bool {
        self.calls.push(format!("overlay {}", page.steam_name()));
        true
    }
    fn create_lobby(&mut self, max_members: u32, public: bool) -> Option<u64> {
        self.calls
            .push(format!("lobby create {max_members} {public}"));
        let id = self.lobbies.keys().next_back().map_or(1, |id| id + 1);
        self.lobbies.insert(
            id,
            Lobby {
                id,
                owner: self.user.clone(),
                members: vec![self.user.clone()],
                max_members: max_members.max(1),
                data: BTreeMap::new(),
            },
        );
        self.in_lobby = Some(id);
        Some(id)
    }
    fn join_lobby(&mut self, id: u64) -> bool {
        self.calls.push(format!("lobby join {id}"));
        let user = self.user.clone();
        let Some(lobby) = self.lobbies.get_mut(&id) else {
            return false;
        };
        if lobby.members.len() as u32 >= lobby.max_members {
            return false;
        }
        if !lobby.members.contains(&user) {
            lobby.members.push(user);
        }
        self.in_lobby = Some(id);
        true
    }
    fn leave_lobby(&mut self) {
        self.calls.push("lobby leave".into());
        if let Some(id) = self.in_lobby.take()
            && let Some(lobby) = self.lobbies.get_mut(&id)
        {
            lobby.members.retain(|m| *m != self.user);
        }
    }
    fn lobby(&self) -> Option<Lobby> {
        self.lobbies.get(&self.in_lobby?).cloned()
    }
    fn set_lobby_data(&mut self, key: &str, value: &str) -> bool {
        self.calls.push(format!("lobby data {key} {value}"));
        let user = self.user.clone();
        match self.in_lobby.and_then(|id| self.lobbies.get_mut(&id)) {
            Some(lobby) if lobby.owner == user => {
                lobby.data.insert(key.to_owned(), value.to_owned());
                true
            }
            _ => false,
        }
    }
    fn invite(&mut self, friend: Option<&str>) -> bool {
        self.calls
            .push(format!("invite {}", friend.unwrap_or("(overlay)")));
        self.in_lobby.is_some()
    }
    fn take_invite(&mut self) -> Option<u64> {
        (!self.invites.is_empty()).then(|| self.invites.remove(0))
    }
    fn dlc_owned(&self, app_id: u32) -> bool {
        self.dlc.contains(&app_id)
    }
    fn open_store(&mut self, app_id: u32, add_to_cart: bool) -> bool {
        self.calls.push(match add_to_cart {
            true => format!("store {app_id} cart"),
            false => format!("store {app_id}"),
        });
        true
    }
    fn take_dlc_installed(&mut self) -> Option<u32> {
        let app_id = (!self.dlc_installs.is_empty()).then(|| self.dlc_installs.remove(0))?;
        self.dlc.insert(app_id);
        Some(app_id)
    }
}

/// The backend a game runs on and the run's own record of what gameplay asked of it: a world
/// resource in the engine.
///
/// **The record is the run's, not the store's.** What gameplay unlocked, the stats it set and
/// the scores it submitted are kept whatever the backend said, so a replay on the null backend
/// reports what a run against Steam did, and two machines report the same: what the store says
/// it already had from earlier sessions is not in it.
#[derive(Debug)]
pub struct Services {
    pub backend: Box<dyn PlatformServices>,
    /// The achievements gameplay unlocked in this run.
    pub unlocked: BTreeSet<String>,
    /// The stats gameplay set in this run, at their last values.
    pub stats: BTreeMap<String, f64>,
    /// The best score gameplay submitted to each leaderboard in this run.
    pub scores: BTreeMap<String, i64>,
    /// The rich presence gameplay set.
    pub presence: BTreeMap<String, String>,
    /// Each DLC gameplay asked about in this run, and the last answer: what `dlc_owned` said,
    /// or true once it finished installing.
    pub dlc: BTreeMap<u32, bool>,
    /// The store pages gameplay opened in this run, in order: the DLC and whether it went into
    /// the cart.
    pub store_opens: Vec<(u32, bool)>,
    /// The DLC `ACKEE_FAKE_DLC` names, owned whatever the backend says; `None` without it.
    pub fake_dlc: Option<BTreeSet<u32>>,
    /// Achievements or stats changed since the last [`Services::take_dirty`].
    dirty: bool,
}

/// The environment variable that fakes owning DLC: app ids, separated by commas.
pub const FAKE_DLC_VAR: &str = "ACKEE_FAKE_DLC";

/// Reads `ACKEE_FAKE_DLC`'s value: the app ids it names, and the parts that are not app ids.
pub fn parse_fake_dlc(text: &str) -> (BTreeSet<u32>, Vec<String>) {
    let mut ids = BTreeSet::new();
    let mut bad = Vec::new();
    for part in text.split([',', ';', ' ']).map(str::trim) {
        match part.parse::<u32>() {
            _ if part.is_empty() => {}
            Ok(id) if id != 0 => {
                ids.insert(id);
            }
            _ => bad.push(part.to_owned()),
        }
    }
    (ids, bad)
}

/// The DLC `ACKEE_FAKE_DLC` names in this process's environment; `None` when it is unset.
pub fn fake_dlc_from_env() -> Option<BTreeSet<u32>> {
    let text = std::env::var(FAKE_DLC_VAR).ok()?;
    Some(parse_fake_dlc(&text).0)
}

impl Services {
    pub fn new(backend: Box<dyn PlatformServices>) -> Self {
        Self {
            backend,
            unlocked: BTreeSet::new(),
            stats: BTreeMap::new(),
            scores: BTreeMap::new(),
            presence: BTreeMap::new(),
            dlc: BTreeMap::new(),
            store_opens: Vec::new(),
            fake_dlc: fake_dlc_from_env(),
            dirty: false,
        }
    }

    /// Fakes owning `ids` as `ACKEE_FAKE_DLC` does (for tests, which cannot set the variable
    /// for one world); `None` turns the fake off.
    pub fn with_fake_dlc(mut self, ids: Option<&[u32]>) -> Self {
        self.fake_dlc = ids.map(|ids| ids.iter().copied().collect());
        self
    }

    /// The null backend, saying why.
    pub fn null(reason: &str) -> Self {
        Self::new(Box::new(NullServices {
            reason: Some(reason.to_owned()),
        }))
    }

    /// Unlocks an achievement: in the record, and at the store. Whether this run had not
    /// unlocked it before; whether the store took it is [`PlatformServices::achievement`]'s.
    pub fn unlock_achievement(&mut self, id: &str) -> bool {
        self.backend.unlock_achievement(id);
        self.dirty = true;
        self.unlocked.insert(id.to_owned())
    }

    /// Whether an achievement is unlocked: in this run, or by the store's account.
    pub fn achievement_unlocked(&self, id: &str) -> bool {
        self.unlocked.contains(id) || self.backend.achievement(id) == Some(true)
    }

    /// Sets a stat; non-finite values are refused. Whether it was set.
    pub fn set_stat(&mut self, name: &str, value: f64) -> bool {
        if !value.is_finite() {
            return false;
        }
        self.backend.set_stat(name, value);
        self.stats.insert(name.to_owned(), value);
        self.dirty = true;
        true
    }

    /// A stat: as this run set it, or as the store has it.
    pub fn stat(&self, name: &str) -> Option<f64> {
        self.stats
            .get(name)
            .copied()
            .or_else(|| self.backend.stat(name))
    }

    /// Submits a score to a leaderboard.
    pub fn submit_score(&mut self, board: &str, score: i64) {
        self.backend.submit_score(board, score);
        let best = self.scores.entry(board.to_owned()).or_insert(score);
        *best = (*best).max(score);
    }

    /// Sets what the player's friends see they are doing; an empty value clears the key.
    pub fn set_presence(&mut self, key: &str, value: &str) {
        self.backend.set_presence(key, value);
        if value.is_empty() {
            self.presence.remove(key);
        } else {
            self.presence.insert(key.to_owned(), value.to_owned());
        }
    }

    /// Whether the player owns DLC `app_id`: faked by `ACKEE_FAKE_DLC`, or by the store's
    /// account. The question and its answer go into the record.
    pub fn dlc_owned(&mut self, app_id: u32) -> bool {
        let faked = self
            .fake_dlc
            .as_ref()
            .is_some_and(|fake| fake.contains(&app_id));
        let owned = faked || self.backend.dlc_owned(app_id);
        self.dlc.insert(app_id, owned);
        owned
    }

    /// Opens the store on DLC `app_id`'s page, in the cart when `add_to_cart`; recorded either
    /// way. Under `ACKEE_FAKE_DLC` no store is reached and it says it opened. Whether it did.
    pub fn open_store(&mut self, app_id: u32, add_to_cart: bool) -> bool {
        self.store_opens.push((app_id, add_to_cart));
        self.fake_dlc.is_some() || self.backend.open_store(app_id, add_to_cart)
    }

    /// A DLC that finished installing since the last call; owned from then on in the record.
    pub fn take_dlc_installed(&mut self) -> Option<u32> {
        let app_id = self.backend.take_dlc_installed()?;
        self.dlc.insert(app_id, true);
        Some(app_id)
    }

    /// Whether anything was unlocked or set since the last call.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }
}

/// A networked session over the store's relay that gameplay asked for this frame (Phase 44c),
/// which the engine starts after the scripts: a world resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayRequest {
    /// Host a listen server for the lobby this player owns.
    Host,
    /// Join the lobby's host.
    Join,
}

/// Which backend a game asks for (`game.toml`'s `[platform]`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServicesConfig {
    /// The game's Steam app id; Steam is tried only with one.
    pub steam_app_id: Option<u32>,
    /// Where to look for `ackee_steam`, and only there; without one, beside the executable.
    pub shim_dir: Option<std::path::PathBuf>,
}

/// The backend for `config`: Steam where the game has an app id and everything Steam needs is
/// there, the null backend otherwise, with the reason Steam was not used.
pub fn load(config: &ServicesConfig) -> Box<dyn PlatformServices> {
    let Some(app_id) = config.steam_app_id else {
        return Box::new(NullServices {
            reason: Some("the game has no Steam app id".into()),
        });
    };
    match steam::SteamServices::load(app_id, config.shim_dir.as_deref()) {
        Ok(steam) => Box::new(steam),
        Err(reason) => Box::new(NullServices {
            reason: Some(reason),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_null_backend_has_nothing() {
        let mut null = NullServices::default();
        assert!(!null.unlock_achievement("first_blood"));
        assert_eq!(null.achievement("first_blood"), None);
        assert!(!null.set_stat("kills", 1.0) && null.stat("kills").is_none());
        assert!(!null.cloud_write("saves/one.ron", b"x") && null.cloud_files().is_empty());
        assert!(null.create_lobby(4, true).is_none() && !null.overlay_active());
    }

    #[test]
    fn the_recording_backend_keeps_and_writes_down_everything() {
        let mut rec = RecordingServices::new(&["first_blood", "survivor"]);
        assert!(rec.unlock_achievement("first_blood"));
        assert!(
            !rec.unlock_achievement("frist_blood"),
            "a misspelt id fails, as in a store"
        );
        assert_eq!(rec.achievement("first_blood"), Some(true));
        assert_eq!(rec.achievement("survivor"), Some(false));
        assert_eq!(rec.achievement("nope"), None);
        assert!(rec.set_stat("kills", 3.0) && !rec.set_stat("kills", f64::NAN));
        assert!(rec.store_stats());
        rec.submit_score("time", 90);
        rec.submit_score("time", 70);
        assert_eq!(rec.scores("time").unwrap()[0].score, 90, "the best is kept");
        assert!(rec.cloud_write("saves/one.ron", b"save"));
        assert_eq!(
            rec.cloud_read("saves/one.ron").as_deref(),
            Some(&b"save"[..])
        );
        assert_eq!(
            rec.calls,
            [
                "unlock first_blood",
                "unlock frist_blood",
                "stat kills 3",
                "stat kills NaN",
                "store",
                "score time 90",
                "score time 70",
                "cloud write saves/one.ron 4",
            ]
        );
    }

    #[test]
    fn the_null_backend_owns_no_dlc_and_opens_no_store() {
        let mut null = NullServices::default();
        assert!(!null.dlc_owned(1001));
        assert!(!null.open_store(1001, true));
        assert_eq!(null.take_dlc_installed(), None);
        let mut services = Services::null("a test").with_fake_dlc(None);
        assert!(!services.dlc_owned(1001));
        assert!(!services.open_store(1001, false));
        assert_eq!(services.take_dlc_installed(), None);
        assert_eq!(services.dlc, BTreeMap::from([(1001, false)]));
        assert_eq!(
            services.store_opens,
            [(1001, false)],
            "recorded all the same"
        );
    }

    #[test]
    fn the_fake_owns_what_it_names_on_any_backend_and_opens_no_store() {
        for backend in [
            Box::new(NullServices::default()) as Box<dyn PlatformServices>,
            Box::new(RecordingServices::new(&[])),
        ] {
            let mut services = Services::new(backend).with_fake_dlc(Some(&[1001, 1003]));
            assert!(services.dlc_owned(1001) && services.dlc_owned(1003));
            assert!(!services.dlc_owned(1002), "only what it names");
            assert!(services.open_store(1002, true), "the fake store opens");
            assert_eq!(
                services.dlc,
                BTreeMap::from([(1001, true), (1002, false), (1003, true)])
            );
            assert_eq!(services.store_opens, [(1002, true)]);
            assert!(
                !format!("{:?}", services.backend).contains("store 1002"),
                "no store was reached: {:?}",
                services.backend
            );
        }
    }

    #[test]
    fn the_fake_reads_app_ids_and_says_what_it_could_not() {
        let (ids, bad) = parse_fake_dlc("1001, 1003,,2460010;nope 0");
        assert_eq!(ids, BTreeSet::from([1001, 1003, 2460010]));
        assert_eq!(bad, ["nope", "0"]);
        assert_eq!(parse_fake_dlc("").0, BTreeSet::new());
    }

    #[test]
    fn the_recording_backend_owns_its_dlc_and_hears_installs() {
        let mut rec = RecordingServices::new(&[]);
        rec.dlc.insert(1001);
        rec.dlc_installs.push(1002);
        let mut services = Services::new(Box::new(rec)).with_fake_dlc(None);
        assert!(services.dlc_owned(1001) && !services.dlc_owned(1002));
        assert!(services.open_store(1002, true));
        assert_eq!(services.take_dlc_installed(), Some(1002));
        assert_eq!(services.take_dlc_installed(), None);
        assert!(services.dlc_owned(1002), "owned once installed");
        assert_eq!(services.dlc, BTreeMap::from([(1001, true), (1002, true)]));
        assert!(format!("{:?}", services.backend).contains("\"store 1002 cart\""));
    }

    #[test]
    fn lobbies_hold_their_members_and_the_owners_data() {
        let mut host = RecordingServices::new(&[]);
        let id = host.create_lobby(2, false).unwrap();
        assert!(host.set_lobby_data("address", "10.0.0.2:7777"));
        let mut guest = RecordingServices {
            user: "guest".into(),
            lobbies: host.lobbies.clone(),
            ..RecordingServices::default()
        };
        assert!(guest.join_lobby(id));
        assert!(
            !guest.set_lobby_data("address", "elsewhere"),
            "only the owner sets data"
        );
        let lobby = guest.lobby().unwrap();
        assert_eq!(lobby.members, ["player", "guest"]);
        assert_eq!(lobby.data["address"], "10.0.0.2:7777");
        let mut third = RecordingServices {
            user: "third".into(),
            lobbies: guest.lobbies.clone(),
            ..RecordingServices::default()
        };
        assert!(!third.join_lobby(id), "full");
        guest.invites.push(id);
        assert_eq!(guest.take_invite(), Some(id));
        assert_eq!(guest.take_invite(), None);
    }

    #[test]
    fn a_game_without_an_app_id_or_a_shim_runs_on_the_null_backend_and_says_why() {
        let services = load(&ServicesConfig::default());
        assert_eq!(services.backend(), "null");
        let services = load(&ServicesConfig {
            steam_app_id: Some(480),
            shim_dir: Some(std::env::temp_dir().join("ackee-no-steam-here")),
        });
        assert_eq!(services.backend(), "null");
        assert!(
            format!("{services:?}").contains("ackee_steam"),
            "{services:?}"
        );
    }
}

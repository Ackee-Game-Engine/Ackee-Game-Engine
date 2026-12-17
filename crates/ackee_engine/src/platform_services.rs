//! Platform services in the engine (Phase 44b): the backend a game runs on
//! (`ackee_platform_services`), and the engine's own record of what gameplay asked of it.
//!
//! **The record is the run's, not the store's.** What gameplay unlocked, the stats it set and
//! the scores it submitted are kept here whatever the backend said, and written into the game
//! report ([`crate::game::GameReport`]), so a replay checks them on the null backend exactly as
//! a run against Steam made them: a misspelt achievement is in the report, and the backend's
//! refusal is in the log. What the store says it already had (an achievement from an earlier
//! session) is not in the record, so two machines replay the same report.
//!
//! **Once a frame** the backend hears back from its store ([`update_platform_services`], first
//! in the frame), and whatever gameplay changed in the frame before is sent in one
//! `store_stats`, as Steam asks games to batch it.
//!
//! **Cloud saves.** A save slot (39a) that is written is also written to the player's cloud
//! storage as `saves/<slot file>`, and when the services are installed, each cloud save the save
//! directory does not have is written there, so a save made on another machine is there to load.
//!
//! **DLC** (Phase 44f). What gameplay asked of the store about DLC -- each DLC it asked about
//! and the answer, each store page it opened -- is in the record and the report too.
//! `ACKEE_FAKE_DLC=<id>,<id>` owns those DLC on any backend and opens store pages without a
//! store, for a game's tests and screenshots; [`install`] logs it.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ackee_ecs::World;
/// The Steam shim's file name on this platform (`ackee_steam.dll`, `libackee_steam.so`).
pub use ackee_platform_services::steam::library_name as steam_library_name;
/// Restarting through Steam (Phase 69b): whether a run should ask, and asking.
pub use ackee_platform_services::steam::{
    restart_if_necessary as steam_restart_if_necessary,
    should_check_restart as steam_should_check_restart,
};
pub use ackee_platform_services::{
    DatagramRelay, LeaderboardEntry, Lobby, LobbyComparison, LobbyDistance, LobbyListing,
    LobbyQuery, NullServices, OverlayPage, PlatformServices, RecordingServices, ScoreRange,
    Services, ServicesConfig, load as load_backend,
};
/// Anti-cheat services and Epic Online Services (Phase 88e).
pub use ackee_platform_services::{anti_cheat, eos};

/// Installs a backend, logging which and, for the null backend, why there is no store, and
/// fetches the cloud saves `save_dir` lacks.
pub fn install(world: &mut World, backend: Box<dyn PlatformServices>, save_dir: Option<&Path>) {
    match backend.backend() {
        "null" => ackee_core::log::info!(services = ?backend, "no platform services"),
        name => {
            ackee_core::log::info!(backend = name, user = ?backend.user_name(), "platform services")
        }
    }
    if let Some(dir) = save_dir {
        fetch_cloud_saves(backend.as_ref(), dir);
    }
    if let Some(text) = ackee_core::cvar::text_given("platform.fake_dlc") {
        let (ids, bad) = ackee_platform_services::parse_fake_dlc(&text);
        ackee_core::log::info!(dlc = ?ids, "ACKEE_FAKE_DLC: these DLC are owned, and store pages open without a store");
        if !bad.is_empty() {
            ackee_core::log::warn!(?bad, "ACKEE_FAKE_DLC names something that is not an app id");
        }
    }
    world.insert_resource(Services::new(backend));
    if let Some(store) = store() {
        world.insert_resource(store);
    }
}

/// The store in-app purchases go through (Phase 100A25): a test one where `ACKEE_TEST_STORE`
/// names what it sells, the App Store in an iOS app with the shim, and otherwise none.
fn store() -> Option<ackee_platform_services::purchases::Store> {
    use ackee_platform_services::purchases::Store;
    if let Some(text) = ackee_core::cvar::text_given("platform.test_store") {
        ackee_core::log::info!(products = %text, "ACKEE_TEST_STORE: purchases go to a test store");
        return Some(Store::test(&text));
    }
    #[cfg(target_os = "ios")]
    if let Some(store) = ackee_platform_services::storekit::StoreKit::registered() {
        ackee_core::log::info!("purchases go to the App Store");
        return Some(Store::new(Box::new(store)));
    }
    None
}

/// The installed services, made (null) where there are none.
pub fn services(world: &mut World) -> &mut Services {
    if world.resource::<Services>().is_none() {
        world.insert_resource(Services::null("no services were installed"));
    }
    world.resource_mut::<Services>().expect("inserted above")
}

/// Unlocks an achievement. Whether this run had not unlocked it before.
pub fn unlock_achievement(world: &mut World, id: &str) -> bool {
    let services = services(world);
    let newly = services.unlock_achievement(id);
    if services.backend.backend() != "null" && services.backend.achievement(id) != Some(true) {
        ackee_core::log::warn!(
            achievement = id,
            backend = services.backend.backend(),
            "the store did not take the achievement"
        );
    }
    newly
}

/// Whether an achievement is unlocked: in this run, or by the store's account.
pub fn achievement_unlocked(world: &World, id: &str) -> bool {
    world
        .resource::<Services>()
        .is_some_and(|services| services.achievement_unlocked(id))
}

/// Sets a stat; non-finite values are refused. Whether it was set.
pub fn set_stat(world: &mut World, name: &str, value: f64) -> bool {
    services(world).set_stat(name, value)
}

/// A stat: as this run set it, or as the store has it; `None` when neither has it.
pub fn stat(world: &World, name: &str) -> Option<f64> {
    world.resource::<Services>()?.stat(name)
}

/// Submits a score to a leaderboard.
pub fn submit_score(world: &mut World, board: &str, score: i64) {
    services(world).submit_score(board, score);
}

/// Asks the store for a range of a leaderboard's rows (Phase 69b): the top, those around the
/// player, or the player's friends. [`scores`] has them once they arrive. Outside the record:
/// what a store's board holds differs between players and days.
pub fn request_scores(world: &mut World, board: &str, range: ScoreRange) -> bool {
    services(world).backend.request_scores(board, range)
}

/// A leaderboard's rows as last downloaded, best first; `None` until they arrive.
pub fn scores(world: &World, board: &str) -> Option<Vec<LeaderboardEntry>> {
    world.resource::<Services>()?.backend.scores(board)
}

/// Finds lobbies whose data matches `query` (Phase 69b), as a game's server browser does;
/// `None` without lobbies or an answer.
pub fn search_lobbies(world: &mut World, query: &LobbyQuery) -> Option<Vec<LobbyListing>> {
    services(world).backend.search_lobbies(query)
}

/// Sets what the player's friends see they are doing; an empty value clears the key.
pub fn set_presence(world: &mut World, key: &str, value: &str) {
    services(world).set_presence(key, value);
}

/// Whether the store's overlay is over the game.
pub fn overlay_active(world: &World) -> bool {
    world
        .resource::<Services>()
        .is_some_and(|services| services.backend.overlay_active())
}

/// Opens a page of the overlay. Whether there is one to open.
pub fn open_overlay(world: &mut World, page: OverlayPage) -> bool {
    services(world).backend.open_overlay(page)
}

/// Whether the player owns DLC `app_id` (or `ACKEE_FAKE_DLC` names it); in the record.
pub fn dlc_owned(world: &mut World, app_id: u32) -> bool {
    services(world).dlc_owned(app_id)
}

/// Opens the store on DLC `app_id`'s page, in the cart when `add_to_cart`; in the record.
/// Whether it opened.
pub fn open_store(world: &mut World, app_id: u32, add_to_cart: bool) -> bool {
    let services = services(world);
    let opened = services.open_store(app_id, add_to_cart);
    if !opened {
        ackee_core::log::warn!(
            dlc = app_id,
            backend = services.backend.backend(),
            "the store's page could not be opened"
        );
    }
    opened
}

/// A DLC that finished installing since the last call.
pub fn take_dlc_installed(world: &mut World) -> Option<u32> {
    services(world).take_dlc_installed()
}

/// First in every frame: the backend hears back from its store, and what changed in the frame
/// before goes to it in one batch.
pub fn update_platform_services(world: &mut World) {
    let Some(services) = world.resource_mut::<Services>() else {
        return;
    };
    services.backend.update();
    if services.take_dirty() {
        services.backend.store_stats();
    }
}

/// The name a save slot's file has in cloud storage.
fn cloud_name(file: &Path) -> Option<String> {
    ackee_scene::save_slot::cloud_name(file)
}

/// After a save slot is written: the same bytes to cloud storage.
pub fn upload_save(world: &mut World, path: &Path) {
    let (Some(name), Ok(data)) = (cloud_name(path), std::fs::read(path)) else {
        return;
    };
    let Some(services) = world.resource_mut::<Services>() else {
        return;
    };
    if services.backend.backend() != "null" && !services.backend.cloud_write(&name, &data) {
        ackee_core::log::warn!(save = %name, "the save was not written to the cloud");
    }
}

/// Writes each cloud save `dir` does not have into it.
fn fetch_cloud_saves(backend: &dyn PlatformServices, dir: &Path) {
    for name in backend.cloud_files() {
        let Some(file) = name.strip_prefix("saves/") else {
            continue;
        };
        let local = dir.join(file);
        if file.contains(['/', '\\']) || file.starts_with('.') || local.exists() {
            continue;
        }
        if let Some(data) = backend.cloud_read(&name) {
            // Written as a save slot is (Phase 39a), so a crash while fetching leaves no half a
            // slot that would then count as there and never be fetched again.
            let written = String::from_utf8(data)
                .map_err(|_| "it is not text".to_string())
                .and_then(|text| {
                    ackee_scene::save_slot::write_text(&local, &text).map_err(|e| e.to_string())
                });
            match written {
                Ok(()) => ackee_core::log::info!(save = %local.display(), "a cloud save fetched"),
                Err(error) => {
                    ackee_core::log::warn!(%error, save = %local.display(), "a cloud save could not be written")
                }
            }
        }
    }
}

// ----- Lobbies and the relay (Phase 44c) ---------------------------------------------------

/// The store's datagram relay as the network layer's [`ackee_net::Relay`].
#[derive(Debug)]
pub struct ServicesRelay(pub Box<dyn ackee_platform_services::DatagramRelay>);

impl ackee_net::Relay for ServicesRelay {
    fn self_id(&self) -> u64 {
        self.0.self_id()
    }
    fn send(&mut self, to: u64, packet: &[u8]) {
        self.0.send(to, packet);
    }
    fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
        self.0.receive()
    }
}

/// One handle on the store's relay, shared by every connection this machine makes over it
/// (Phase 61): a store knows a player by one relay id whichever connection uses it (Steam's
/// relay is the process's), so a client that reconnects, or that takes over as the host, does
/// so under the id the others know it by. Cloning gives another handle on the same relay.
#[derive(Debug, Clone)]
pub struct SharedRelay(Arc<Mutex<Box<dyn ackee_platform_services::DatagramRelay>>>);

impl SharedRelay {
    pub fn new(relay: Box<dyn ackee_platform_services::DatagramRelay>) -> Self {
        Self(Arc::new(Mutex::new(relay)))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Box<dyn ackee_platform_services::DatagramRelay>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl ackee_net::Relay for SharedRelay {
    fn self_id(&self) -> u64 {
        self.lock().self_id()
    }
    fn send(&mut self, to: u64, packet: &[u8]) {
        self.lock().send(to, packet);
    }
    fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
        self.lock().receive()
    }
}

/// The relay a session over the store runs on, while it does: a world resource, so the
/// client that takes over from a host that left can tell the lobby where it is.
#[derive(Debug, Clone)]
pub struct RelaySession {
    pub relay: SharedRelay,
    /// The relay id of the host this machine last connected to (its own when it hosts),
    /// updated as the session moves to a successor (Phase 61).
    host: Arc<AtomicU64>,
    /// The host this machine last handed the lobby to, so it is handed once.
    handed_to: u64,
}

impl RelaySession {
    fn new(relay: SharedRelay, host: Arc<AtomicU64>) -> Self {
        Self {
            relay,
            host,
            handed_to: 0,
        }
    }

    /// The relay id of the session's host: this machine's own when it hosts.
    pub fn host(&self) -> u64 {
        self.host.load(Ordering::Relaxed)
    }
}

/// The lobby data key a host puts its relay id under.
pub const LOBBY_HOST_KEY: &str = "ackee_host";

/// Hosts a listen server over the store's relay, for the players in the lobby: the server is
/// reached by this player's relay id, which goes into the lobby's data. Fails without a relay
/// or a lobby this player owns.
pub fn host_over_relay(world: &mut World) -> Result<(), String> {
    let services = services(world);
    let relay = SharedRelay::new(
        services
            .backend
            .relay()
            .ok_or("the platform services have no relay")?,
    );
    let id = ackee_net::Relay::self_id(&relay);
    if !services
        .backend
        .set_lobby_data(LOBBY_HOST_KEY, &id.to_string())
    {
        return Err("not the owner of a lobby".into());
    }
    let transport = ackee_net::RelayServer::new(relay.clone());
    // Connect tokens for the store's checked tickets where it checks them (Phase 69c).
    let admission = crate::netplay::security::relay_admission(world);
    crate::netplay::start_server_with(
        world,
        transport,
        ackee_net::NetRole::ListenServer,
        admission,
    )?;
    world.insert_resource(RelaySession::new(relay, Arc::new(AtomicU64::new(id))));
    Ok(())
}

/// Joins the lobby's host over the store's relay. As the project's `[net]` settings say
/// (Phase 61): with a `rejoin_grace`, a client that loses the host says hello to it again
/// under the same relay id and takes its seat back; with `host_migration` as well, when the
/// host leaves, the client with the lowest id hosts on its own relay id (which the host's plan
/// gave everyone) and the others join it there.
pub fn join_over_relay(world: &mut World) -> Result<(), String> {
    let services = services(world);
    let relay = SharedRelay::new(
        services
            .backend
            .relay()
            .ok_or("the platform services have no relay")?,
    );
    let lobby = services.backend.lobby().ok_or("not in a lobby")?;
    let host = lobby
        .data
        .get(LOBBY_HOST_KEY)
        .and_then(|id| id.parse().ok())
        .or_else(|| services.backend.lobby_host_relay_id())
        .ok_or("the lobby has no host yet")?;
    let config = world
        .resource::<ackee_net::NetConfig>()
        .cloned()
        .unwrap_or_default();
    let transport = ackee_net::RelayClient::new(relay.clone(), host);
    let host_now = Arc::new(AtomicU64::new(host));
    // The store's auth ticket, for a host that asks (Phase 69c).
    let credential = crate::netplay::security::network_credential(world);
    world.insert_resource(crate::netplay::NetCredential(credential));
    if config.rejoin_grace.is_zero() {
        crate::netplay::start_client(world, transport)?;
    } else {
        let again = relay.clone();
        let connect: crate::netplay::ConnectAgain = Box::new(move || {
            Ok(Box::new(ackee_net::RelayClient::new(again.clone(), host))
                as Box<dyn ackee_net::Transport>)
        });
        if config.host_migration {
            let migration = relay_migration(&relay, &host_now);
            crate::netplay::start_client_migrating(world, transport, connect, migration)?;
        } else {
            crate::netplay::start_client_rejoining(world, transport, connect)?;
        }
    }
    // The host may be in another level than this machine was started in.
    if let Some(session) = world.resource_mut::<crate::netplay::ClientSession>() {
        session.session.follow();
    }
    world.insert_resource(RelaySession::new(relay, host_now));
    Ok(())
}

/// Switches host migration on or off at run time, as `[net] host_migration` does at the start:
/// for sessions joined over the store's relay from now on, and for a client of one running now
/// that reconnects (not one joined with `rejoin_grace = 0`, which has no ticket to bring). What
/// a gameplay call will reach. Whether the switch applies to the running session, if any.
pub fn set_host_migration(world: &mut World, on: bool) -> bool {
    if let Some(config) = world.resource_mut::<ackee_net::NetConfig>() {
        config.host_migration = on;
    } else {
        world.insert_resource(ackee_net::NetConfig {
            host_migration: on,
            ..Default::default()
        });
    }
    let Some((relay, host)) = world
        .resource::<RelaySession>()
        .map(|s| (s.relay.clone(), s.host.clone()))
    else {
        return false;
    };
    let Some(session) = world.resource_mut::<crate::netplay::ClientSession>() else {
        return false;
    };
    if session.reconnect.is_none() {
        return false;
    }
    match (on, session.migration.is_some()) {
        (true, false) => session.migration = Some(relay_migration(&relay, &host)),
        (false, true) => session.migration = None,
        _ => {}
    }
    true
}

/// How a client of a lobby's listen server carries on when the host leaves, over the store's
/// relay: the successor serves on its own relay id, and the others connect to the address the
/// old host's plan gave for it. `host` follows where the session went.
fn relay_migration(relay: &SharedRelay, host: &Arc<AtomicU64>) -> crate::netplay::HostMigration {
    let (host_relay, join_relay) = (relay.clone(), relay.clone());
    let (hosting, joining) = (host.clone(), host.clone());
    crate::netplay::HostMigration::new(
        Box::new(move || {
            hosting.store(ackee_net::Relay::self_id(&host_relay), Ordering::Relaxed);
            Ok(Box::new(ackee_net::RelayServer::new(host_relay.clone()))
                as Box<dyn ackee_net::Transport>)
        }),
        Box::new(move |successor: crate::netplay::Successor| {
            let address = successor.address.ok_or_else(|| {
                format!(
                    "the host's plan gave no relay id for client {}",
                    successor.id
                )
            })?;
            joining.store(address, Ordering::Relaxed);
            Ok(
                Box::new(ackee_net::RelayClient::new(join_relay.clone(), address))
                    as Box<dyn ackee_net::Transport>,
            )
        }),
    )
}

/// After a client took over as the host of a session over the relay: the lobby is told where
/// the host is now, for players who join later. The store may let only the lobby's owner write
/// its data (Steam does, and picks the new owner itself), so a refusal is logged, not an error:
/// the players already in the game found the new host through the old one's plan.
fn publish_new_host(world: &mut World) {
    let became_host = world
        .resource::<crate::netplay::ConnectionEvents>()
        .is_some_and(|events| events.became_host);
    let Some(session) = world.resource::<RelaySession>().filter(|_| became_host) else {
        return;
    };
    let id = ackee_net::Relay::self_id(&session.relay);
    let services = services(world);
    if services
        .backend
        .set_lobby_data(LOBBY_HOST_KEY, &id.to_string())
    {
        ackee_core::log::info!(relay = id, "the lobby knows the new host");
    } else {
        ackee_core::log::warn!(
            relay = id,
            "took over as the host, but the lobby's data is not this player's to change"
        );
    }
}

/// A client the store made the lobby's owner while another player hosts -- Steam picks the
/// new owner itself when the old host leaves, and need not pick the successor -- names the
/// host in the lobby's data and hands the lobby to it (Phase 61), so players who join later
/// find the game and the host owns its lobby again. Once a host; only while joined to it.
fn hand_lobby_to_host(world: &mut World) {
    let joined = world
        .resource::<crate::netplay::ClientSession>()
        .is_some_and(|session| {
            matches!(
                session.session.state(),
                ackee_net::ClientState::Joined { .. }
            )
        });
    let Some(session) = world.resource::<RelaySession>().filter(|_| joined) else {
        return;
    };
    let (me, host) = (ackee_net::Relay::self_id(&session.relay), session.host());
    if host == 0 || host == me || session.handed_to == host {
        return;
    }
    let services = services(world);
    if services.backend.lobby_host_relay_id() != Some(me) {
        return;
    }
    let named = services
        .backend
        .set_lobby_data(LOBBY_HOST_KEY, &host.to_string());
    let handed = services.backend.hand_lobby_to(host);
    match (named, handed) {
        (_, true) => ackee_core::log::info!(relay = host, "handed the lobby to its host"),
        (true, false) => ackee_core::log::info!(
            relay = host,
            "the lobby names its host; the store would not hand it over"
        ),
        (false, false) => {
            ackee_core::log::warn!(relay = host, "could not point the lobby at its host")
        }
    }
    world
        .resource_mut::<RelaySession>()
        .expect("checked above")
        .handed_to = host;
}

/// After the scripts: starts the session over the relay gameplay asked for this frame
/// (`net_host_relay`, `net_join_relay`), and tells the lobby about a host that took over.
pub fn start_relay_sessions(world: &mut World) {
    publish_new_host(world);
    hand_lobby_to_host(world);
    let Some(request) = world.remove_resource::<ackee_platform_services::RelayRequest>() else {
        return;
    };
    let result = match request {
        ackee_platform_services::RelayRequest::Host => host_over_relay(world),
        ackee_platform_services::RelayRequest::Join => join_over_relay(world),
    };
    match result {
        Ok(()) => ackee_core::log::info!(?request, "a session over the relay started"),
        Err(error) => ackee_core::log::error!(%error, ?request, "no session over the relay"),
    }
}

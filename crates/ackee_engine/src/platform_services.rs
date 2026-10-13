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

use ackee_ecs::World;
pub use ackee_platform_services::{
    LeaderboardEntry, Lobby, NullServices, OverlayPage, PlatformServices, RecordingServices,
    Services, ServicesConfig, load as load_backend,
};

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
    if let Ok(text) = std::env::var(ackee_platform_services::FAKE_DLC_VAR) {
        let (ids, bad) = ackee_platform_services::parse_fake_dlc(&text);
        ackee_core::log::info!(dlc = ?ids, "ACKEE_FAKE_DLC: these DLC are owned, and store pages open without a store");
        if !bad.is_empty() {
            ackee_core::log::warn!(?bad, "ACKEE_FAKE_DLC names something that is not an app id");
        }
    }
    world.insert_resource(Services::new(backend));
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
    Some(format!("saves/{}", file.file_name()?.to_string_lossy()))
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
            let _ = std::fs::create_dir_all(dir);
            match std::fs::write(&local, data) {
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

/// The lobby data key a host puts its relay id under.
pub const LOBBY_HOST_KEY: &str = "ackee_host";

/// Hosts a listen server over the store's relay, for the players in the lobby: the server is
/// reached by this player's relay id, which goes into the lobby's data. Fails without a relay
/// or a lobby this player owns.
pub fn host_over_relay(world: &mut World) -> Result<(), String> {
    let services = services(world);
    let relay = services
        .backend
        .relay()
        .ok_or("the platform services have no relay")?;
    let id = relay.self_id();
    if !services
        .backend
        .set_lobby_data(LOBBY_HOST_KEY, &id.to_string())
    {
        return Err("not the owner of a lobby".into());
    }
    let transport = ackee_net::RelayServer::new(ServicesRelay(relay));
    crate::netplay::start_server(world, transport, ackee_net::NetRole::ListenServer)
}

/// Joins the lobby's host over the store's relay.
pub fn join_over_relay(world: &mut World) -> Result<(), String> {
    let services = services(world);
    let relay = services
        .backend
        .relay()
        .ok_or("the platform services have no relay")?;
    let lobby = services.backend.lobby().ok_or("not in a lobby")?;
    let host = lobby
        .data
        .get(LOBBY_HOST_KEY)
        .and_then(|id| id.parse().ok())
        .or_else(|| services.backend.lobby_host_relay_id())
        .ok_or("the lobby has no host yet")?;
    crate::netplay::start_client(
        world,
        ackee_net::RelayClient::new(ServicesRelay(relay), host),
    )
}

/// After the scripts: starts the session over the relay gameplay asked for this frame
/// (`net_host_relay`, `net_join_relay`).
pub fn start_relay_sessions(world: &mut World) {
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

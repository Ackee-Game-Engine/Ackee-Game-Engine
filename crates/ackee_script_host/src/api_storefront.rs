//! ABI 1.30 engine functions (Phase 44): platform services, lobbies, the relay, and tests; and
//! ABI 1.50's DLC (Phase 44f).
//!
//! The platform services' calls go to the world's [`Services`] (made with the null backend where
//! the engine installed none), which keeps the run's record whatever the store says. A session
//! over the relay is asked for here and started by the engine after the scripts
//! ([`RelayRequest`]). A test's verdict goes to the world's [`TestState`] while a test runs.

use crate::api::HostState;
use ackee_abi_core::{OptOut, TextOut};

use ackee_ecs::World;
use ackee_platform_services::{RelayRequest, Services};
use ackee_script_api::*;

/// Why there are no services where the engine installed none.
const NO_SERVICES: &str = "no services were installed";

/// The services, made (null) where the engine installed none.
pub(crate) fn services(world: &mut World) -> &mut Services {
    if world.resource::<Services>().is_none() {
        world.insert_resource(Services::null(NO_SERVICES));
    }
    world.resource_mut::<Services>().expect("inserted above")
}

/// The test running in this world (Phase 44d), and how it is going. A world resource the test
/// runner inserts; without it, gameplay's verdicts are logged and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestState {
    /// The test's name.
    pub name: String,
    /// The first failure: the frame it came in and its message.
    pub failure: Option<(u64, String)>,
    /// The test said it passed.
    pub passed: bool,
}

pub(crate) fn achievement_unlock(_: &mut HostState, world: &mut World, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let services = services(world);
    let newly = services.unlock_achievement(id);
    // The record keeps it whatever the store said; a store that refused it (a misspelt id,
    // one not declared to the store) is worth a line in the log, as the engine's own call
    // writes one.
    let backend = &services.backend;
    if backend.backend() != "null" && backend.achievement(id) != Some(true) {
        ackee_core::log::warn!(
            achievement = id,
            backend = backend.backend(),
            "the store did not take the achievement"
        );
    }
    newly
}

pub(crate) fn achievement_unlocked(_: &mut HostState, world: &mut World, id: &str) -> bool {
    services(world).achievement_unlocked(id)
}

pub(crate) fn stat_set(_: &mut HostState, world: &mut World, name: &str, value: f64) -> bool {
    if name.is_empty() {
        return false;
    }
    services(world).set_stat(name, value)
}

pub(crate) fn stat_get(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    out: OptOut<'_, f64>,
) -> bool {
    match services(world).stat(name) {
        Some(value) => out.set(value),
        None => false,
    }
}

pub(crate) fn leaderboard_submit(_: &mut HostState, world: &mut World, board: &str, score: i64) {
    if board.is_empty() {
        return;
    }
    services(world).submit_score(board, score)
}

pub(crate) fn presence_set(_: &mut HostState, world: &mut World, key: &str, value: &str) {
    if key.is_empty() {
        return;
    }
    services(world).set_presence(key, value);
}

pub(crate) fn overlay_active(_: &mut HostState, world: &mut World) -> bool {
    services(world).backend.overlay_active()
}

pub(crate) fn dlc_owned(_: &mut HostState, world: &mut World, app_id: u32) -> bool {
    app_id != 0 && services(world).dlc_owned(app_id)
}

pub(crate) fn store_open(
    _: &mut HostState,
    world: &mut World,
    app_id: u32,
    add_to_cart: bool,
) -> bool {
    app_id != 0 && services(world).open_store(app_id, add_to_cart)
}

pub(crate) fn dlc_take_installed(_: &mut HostState, world: &mut World) -> u32 {
    services(world).take_dlc_installed().unwrap_or(0)
}

pub(crate) fn lobby_create(
    _: &mut HostState,
    world: &mut World,
    max_members: u32,
    public: bool,
) -> u64 {
    services(world)
        .backend
        .create_lobby(max_members, public)
        .unwrap_or(0)
}

pub(crate) fn lobby_join(_: &mut HostState, world: &mut World, id: u64) -> bool {
    id != 0 && services(world).backend.join_lobby(id)
}

pub(crate) fn lobby_leave(_: &mut HostState, world: &mut World) {
    services(world).backend.leave_lobby()
}

pub(crate) fn lobby_invite(_: &mut HostState, world: &mut World) -> bool {
    services(world).backend.invite(None)
}

pub(crate) fn lobby_take_invite(_: &mut HostState, world: &mut World) -> u64 {
    services(world).backend.take_invite().unwrap_or(0)
}

fn relay_request(world: &mut World, request: RelayRequest) -> AckeeStatus {
    let services = services(world);
    let ready = services.backend.relay().is_some() && services.backend.lobby().is_some();
    if !ready || world.resource::<RelayRequest>().is_some() {
        return ACKEE_ERROR;
    }
    world.insert_resource(request);
    ACKEE_OK
}

pub(crate) fn net_host_relay(_: &mut HostState, world: &mut World) -> AckeeStatus {
    relay_request(world, RelayRequest::Host)
}

pub(crate) fn net_join_relay(_: &mut HostState, world: &mut World) -> AckeeStatus {
    relay_request(world, RelayRequest::Join)
}

pub(crate) fn test_fail(_: &mut HostState, world: &mut World, message: Option<&str>) {
    let message = message.unwrap_or("(no message)").to_owned();
    let frame = world
        .resource::<ackee_core::Time>()
        .map_or(0, ackee_core::Time::frame);
    match world.resource_mut::<TestState>() {
        Some(state) => {
            if state.failure.is_none() {
                state.failure = Some((frame, message));
            }
        }
        None => ackee_core::log::error!(%message, frame, "a test failed outside a test run"),
    }
}

pub(crate) fn test_pass(_: &mut HostState, world: &mut World) {
    if let Some(state) = world.resource_mut::<TestState>() {
        state.passed = true;
    }
}

// ----- ABI 1.49 (Phase 44): why the store is off, and deleting a save ------------------------

pub(crate) fn platform_services_reason(
    _: &mut HostState,
    world: &mut World,
    out: TextOut<'_>,
) -> usize {
    let reason = match world.resource::<Services>() {
        Some(services) => services
            .backend
            .unavailable_reason()
            .unwrap_or_default()
            .to_owned(),
        None => NO_SERVICES.to_owned(),
    };
    out.put(&reason)
}

pub(crate) fn save_delete(_: &mut HostState, world: &mut World, slot: &str) -> bool {
    if slot.is_empty() {
        return false;
    }
    let Some(dir) = world
        .resource::<ackee_scene::SaveDir>()
        .map(|d| d.0.clone())
    else {
        return false;
    };
    let path = ackee_scene::save_slot::slot_path(&dir, slot);
    let mut deleted = ackee_scene::save_slot::delete(&path);
    // And the cloud's copy, which the next start would otherwise fetch back.
    if let (Some(name), Some(services)) = (
        ackee_scene::save_slot::cloud_name(&path),
        world.resource_mut::<Services>(),
    ) && services.backend.backend() != "null"
    {
        deleted |= services.backend.cloud_delete(&name);
    }
    deleted
}

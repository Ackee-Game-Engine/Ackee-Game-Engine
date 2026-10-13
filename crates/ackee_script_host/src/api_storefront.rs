//! ABI 1.30 engine functions (Phase 44): platform services, lobbies, the relay, and tests; and
//! ABI 1.44's DLC (Phase 44f).
//!
//! The platform services' calls go to the world's [`Services`] (made with the null backend where
//! the engine installed none), which keeps the run's record whatever the store says. A session
//! over the relay is asked for here and started by the engine after the scripts
//! ([`RelayRequest`]). A test's verdict goes to the world's [`TestState`] while a test runs.

use std::ffi::{c_char, c_void};

use ackee_ecs::World;
use ackee_platform_services::{RelayRequest, Services};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;

/// The services, made (null) where the engine installed none.
fn services(world: &mut World) -> &mut Services {
    if world.resource::<Services>().is_none() {
        world.insert_resource(Services::null("no services were installed"));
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

pub(crate) unsafe extern "C" fn achievement_unlock(
    host: *mut c_void,
    id: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(id) = (unsafe { text(id, length) }).filter(|id| !id.is_empty()) else {
        return false;
    };
    with_host(host, false, |_, world| {
        services(world).unlock_achievement(id)
    })
}

pub(crate) unsafe extern "C" fn achievement_unlocked(
    host: *mut c_void,
    id: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(id) = (unsafe { text(id, length) }) else {
        return false;
    };
    with_host(host, false, |_, world| {
        services(world).achievement_unlocked(id)
    })
}

pub(crate) unsafe extern "C" fn stat_set(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
    value: f64,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }).filter(|n| !n.is_empty()) else {
        return false;
    };
    with_host(host, false, |_, world| {
        services(world).set_stat(name, value)
    })
}

pub(crate) unsafe extern "C" fn stat_get(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
    out: *mut f64,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    let Some(value) = with_host(host, None, |_, world| services(world).stat(name)) else {
        return false;
    };
    // SAFETY: the module passes null or a writable value.
    match unsafe { out.as_mut() } {
        Some(out) => {
            *out = value;
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn leaderboard_submit(
    host: *mut c_void,
    board: *const c_char,
    length: usize,
    score: i64,
) {
    // SAFETY: the module passes a valid string.
    let Some(board) = (unsafe { text(board, length) }).filter(|b| !b.is_empty()) else {
        return;
    };
    with_host(host, (), |_, world| {
        services(world).submit_score(board, score)
    });
}

pub(crate) unsafe extern "C" fn presence_set(
    host: *mut c_void,
    key: *const c_char,
    key_length: usize,
    value: *const c_char,
    value_length: usize,
) {
    // SAFETY: the module passes valid strings.
    let (Some(key), Some(value)) = (unsafe { text(key, key_length) }, unsafe {
        text(value, value_length)
    }) else {
        return;
    };
    if key.is_empty() {
        return;
    }
    with_host(host, (), |_, world| {
        services(world).set_presence(key, value)
    });
}

pub(crate) unsafe extern "C" fn overlay_active(host: *mut c_void) -> bool {
    with_host(host, false, |_, world| {
        services(world).backend.overlay_active()
    })
}

pub(crate) unsafe extern "C" fn dlc_owned(host: *mut c_void, app_id: u32) -> bool {
    with_host(host, false, |_, world| {
        app_id != 0 && services(world).dlc_owned(app_id)
    })
}

pub(crate) unsafe extern "C" fn store_open(
    host: *mut c_void,
    app_id: u32,
    add_to_cart: bool,
) -> bool {
    with_host(host, false, |_, world| {
        app_id != 0 && services(world).open_store(app_id, add_to_cart)
    })
}

pub(crate) unsafe extern "C" fn dlc_take_installed(host: *mut c_void) -> u32 {
    with_host(host, 0, |_, world| {
        services(world).take_dlc_installed().unwrap_or(0)
    })
}

pub(crate) unsafe extern "C" fn lobby_create(
    host: *mut c_void,
    max_members: u32,
    public: bool,
) -> u64 {
    with_host(host, 0, |_, world| {
        services(world)
            .backend
            .create_lobby(max_members, public)
            .unwrap_or(0)
    })
}

pub(crate) unsafe extern "C" fn lobby_join(host: *mut c_void, id: u64) -> bool {
    with_host(host, false, |_, world| {
        id != 0 && services(world).backend.join_lobby(id)
    })
}

pub(crate) unsafe extern "C" fn lobby_leave(host: *mut c_void) {
    with_host(host, (), |_, world| services(world).backend.leave_lobby());
}

pub(crate) unsafe extern "C" fn lobby_invite(host: *mut c_void) -> bool {
    with_host(host, false, |_, world| services(world).backend.invite(None))
}

pub(crate) unsafe extern "C" fn lobby_take_invite(host: *mut c_void) -> u64 {
    with_host(host, 0, |_, world| {
        services(world).backend.take_invite().unwrap_or(0)
    })
}

fn relay_request(host: *mut c_void, request: RelayRequest) -> AckeeStatus {
    with_host(host, ACKEE_ERROR, |_, world| {
        let services = services(world);
        let ready = services.backend.relay().is_some() && services.backend.lobby().is_some();
        if !ready || world.resource::<RelayRequest>().is_some() {
            return ACKEE_ERROR;
        }
        world.insert_resource(request);
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn net_host_relay(host: *mut c_void) -> AckeeStatus {
    relay_request(host, RelayRequest::Host)
}

pub(crate) unsafe extern "C" fn net_join_relay(host: *mut c_void) -> AckeeStatus {
    relay_request(host, RelayRequest::Join)
}

pub(crate) unsafe extern "C" fn test_fail(
    host: *mut c_void,
    message: *const c_char,
    length: usize,
) {
    // SAFETY: the module passes a valid string.
    let message = unsafe { text(message, length) }
        .unwrap_or("(no message)")
        .to_owned();
    with_host(host, (), |_, world| {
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
    });
}

pub(crate) unsafe extern "C" fn test_pass(host: *mut c_void) {
    with_host(host, (), |_, world| {
        if let Some(state) = world.resource_mut::<TestState>() {
            state.passed = true;
        }
    });
}

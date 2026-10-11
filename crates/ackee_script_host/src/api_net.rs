//! ABI 1.7 engine functions: networking roles, authority, ownership and networked spawns.
//! (`net_call_rpc` lives with `call_function` in `api_reflect`.)
//!
//! Everything reads the world: the `NetRole` resource (standalone when there is none), the
//! `LocalClient` resource a joined client has, and entities' `Replicated` components.

use std::ffi::{c_char, c_void};

use ackee_ecs::{Entity, World};
use ackee_net::{LocalClient, NetRole, Owner, PeerId, Replicated, SpawnOwner};
use ackee_scene::{PrefabRequest, Transform};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::{requests, text, vec3};
use crate::{from_abi_entity, to_abi_entity};

fn role(world: &World) -> NetRole {
    world.resource::<NetRole>().copied().unwrap_or_default()
}

fn mode_constant(role: NetRole) -> u32 {
    match role {
        NetRole::Standalone => ACKEE_NET_STANDALONE,
        NetRole::DedicatedServer => ACKEE_NET_DEDICATED_SERVER,
        NetRole::ListenServer => ACKEE_NET_LISTEN_SERVER,
        NetRole::Client => ACKEE_NET_CLIENT,
    }
}

/// This client's id, while joined.
fn local_client(world: &World) -> Option<PeerId> {
    (role(world) == NetRole::Client)
        .then(|| world.resource::<LocalClient>().map(|c| c.0))
        .flatten()
}

fn owner_id(owner: Owner) -> u32 {
    match owner {
        Owner::Server => ACKEE_NET_SERVER,
        Owner::Client(peer) => u32::try_from(peer.0).unwrap_or(ACKEE_NET_NO_OWNER),
    }
}

fn owner_from_id(id: u32) -> Owner {
    if id == ACKEE_NET_SERVER {
        Owner::Server
    } else {
        Owner::Client(PeerId(u64::from(id)))
    }
}

/// Whether this machine's player controls `entity` (see `AckeeApi::net_is_locally_controlled`).
pub(crate) fn is_locally_controlled(world: &World, entity: Entity) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    let owner = world
        .get::<Replicated>(entity)
        .map_or(Owner::Server, |r| r.owner);
    match role(world) {
        NetRole::Standalone | NetRole::ListenServer => owner == Owner::Server,
        NetRole::DedicatedServer => false,
        NetRole::Client => local_client(world).is_some_and(|me| owner == Owner::Client(me)),
    }
}

pub(crate) unsafe extern "C" fn net_mode(host: *mut c_void) -> u32 {
    with_host(host, ACKEE_NET_STANDALONE, |_, world| {
        mode_constant(role(world))
    })
}

pub(crate) unsafe extern "C" fn net_is_server(host: *mut c_void) -> bool {
    with_host(host, false, |_, world| role(world).is_server())
}

pub(crate) unsafe extern "C" fn net_local_client(host: *mut c_void) -> u32 {
    with_host(host, ACKEE_NET_SERVER, |_, world| {
        local_client(world).map_or(ACKEE_NET_SERVER, |me| owner_id(Owner::Client(me)))
    })
}

pub(crate) unsafe extern "C" fn net_has_authority(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_host(host, false, |_, world| {
        world.is_alive(from_abi_entity(entity)) && role(world).has_authority()
    })
}

pub(crate) unsafe extern "C" fn net_is_locally_controlled(
    host: *mut c_void,
    entity: AckeeEntity,
) -> bool {
    with_host(host, false, |_, world| {
        is_locally_controlled(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn net_owner(host: *mut c_void, entity: AckeeEntity) -> u32 {
    with_host(host, ACKEE_NET_NO_OWNER, |_, world| {
        world
            .get::<Replicated>(from_abi_entity(entity))
            .map_or(ACKEE_NET_NO_OWNER, |r| owner_id(r.owner))
    })
}

pub(crate) unsafe extern "C" fn net_set_owner(
    host: *mut c_void,
    entity: AckeeEntity,
    owner: u32,
) -> AckeeStatus {
    if owner == ACKEE_NET_NO_OWNER {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
        if !role(world).has_authority() {
            ackee_core::log::warn!(target: "script", "net_set_owner: only the server gives entities away");
            return ACKEE_ERROR;
        }
        match world.get_mut::<Replicated>(from_abi_entity(entity)) {
            Some(replicated) => {
                replicated.owner = owner_from_id(owner);
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn net_spawn(
    host: *mut c_void,
    prefab: *const c_char,
    prefab_length: usize,
    position: *const AckeeVec3,
    owner: u32,
    out: *mut AckeeEntity,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string and null or a readable vector.
    let (Some(path), position) = (unsafe { text(prefab, prefab_length) }, unsafe {
        vec3(position)
    }) else {
        return ACKEE_ERROR;
    };
    if path.is_empty() || owner == ACKEE_NET_NO_OWNER {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
        if !role(world).has_authority() {
            ackee_core::log::warn!(target: "script", "net_spawn: only the server spawns networked entities");
            return ACKEE_ERROR;
        }
        let transform = Transform::from_translation(position.unwrap_or_default());
        let entity = world.spawn_bundle((transform, SpawnOwner(owner_from_id(owner))));
        requests(world).prefabs.push(PrefabRequest {
            entity,
            path: path.to_owned(),
            transform,
        });
        if !out.is_null() {
            // SAFETY: `out` is writable (module contract).
            unsafe { out.write(to_abi_entity(entity)) };
        }
        ACKEE_OK
    })
}

// ----- ABI 1.49 (Phase 61): host migration switched from gameplay ----------------------------

/// Keeps host migration's setting in the world's `NetConfig`, the one the next relay session
/// is joined with, inserting the default configuration where there is none.
pub(crate) fn store_host_migration(world: &mut World, on: bool) {
    match world.resource_mut::<ackee_net::NetConfig>() {
        Some(config) => config.host_migration = on,
        None => {
            world.insert_resource(ackee_net::NetConfig {
                host_migration: on,
                ..Default::default()
            });
        }
    }
}

pub(crate) unsafe extern "C" fn net_set_host_migration(host: *mut c_void, on: bool) -> bool {
    with_host(host, false, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        match unsafe { state.script_host.as_ref() }.and_then(crate::ScriptHost::connection_api) {
            Some(api) => api.set_host_migration(world, on),
            None => {
                store_host_migration(world, on);
                false
            }
        }
    })
}

pub(crate) unsafe extern "C" fn net_host_migration(host: *mut c_void) -> bool {
    crate::api::with_host_parallel_safe(host, false, |_, world| {
        world
            .resource::<ackee_net::NetConfig>()
            .is_some_and(|config| config.host_migration)
    })
}

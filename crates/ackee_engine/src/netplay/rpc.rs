//! RPCs in networked play: where calls to `server`, `client` and `multicast` functions go,
//! and the checks a machine makes before running one another machine sent.
//!
//! While a session runs, the script host asks [`NetFunctionRouter`] about every call to an
//! RPC-flagged function, whether it comes from gameplay code or the engine:
//! - on a server, a `server` RPC runs there; a `client` RPC is sent to the client that owns
//!   the entity (it runs on the server when the server owns it); a `multicast` runs there
//!   and is sent to every client the entity was relevant to in its last snapshot;
//! - on a client, a `server` RPC is sent to the server if this client owns the entity, and
//!   refused otherwise; `client` and `multicast` RPCs are the server's to call.
//!
//! A server holds each client to a rate limit, and runs a client's call only if it is a
//! `server` RPC on an entity that client owns. A client's call carries the server tick it
//! was showing, and ray casts during it see replicated bodies where they were then (see the
//! `lag` module). A client runs only `client` and `multicast`
//! RPCs. Calls that run elsewhere have no result where they were made.

use ackee_ecs::{Entity, World};
use ackee_net::rpc::{RpcCall, RpcDesc, RpcKind, RpcSchema};
use ackee_net::{NetEntityMap, NetId, NetRole, Owner, PeerId, Replicated};
use ackee_reflect::{FunctionDesc, PropertyValue};
use ackee_script_host::{CallRoute, FunctionRouter, ScriptHost};

use super::{ClientSession, Offense, ServerSession};

/// The RPCs of every loaded gameplay type.
pub(super) fn rpc_schema(world: &World) -> RpcSchema {
    let Some(host) = world.resource::<ScriptHost>() else {
        return RpcSchema::default();
    };
    let mut functions = Vec::new();
    for type_name in host.type_names() {
        for function in host.functions(&type_name) {
            functions.push((type_name.clone(), function));
        }
    }
    RpcSchema::new(functions)
}

pub(super) fn set_function_router(world: &mut World, on: bool) {
    if let Some(host) = world.resource_mut::<ScriptHost>() {
        host.set_function_router(
            on.then(|| Box::new(NetFunctionRouter) as Box<dyn FunctionRouter>),
        );
    }
}

/// Sends RPCs where their flags say they run (see the module documentation).
#[derive(Debug)]
struct NetFunctionRouter;

impl FunctionRouter for NetFunctionRouter {
    fn route(
        &self,
        world: &mut World,
        entity: Entity,
        component: &str,
        function: &FunctionDesc,
        args: &[PropertyValue],
    ) -> CallRoute {
        let Some(kind) = RpcKind::of(function.flags) else {
            return CallRoute::Local;
        };
        if world.resource::<ServerSession>().is_some() {
            server_route(world, entity, component, &function.name, kind, args)
        } else if world.resource::<ClientSession>().is_some() {
            let route = client_route(world, entity, component, &function.name, kind, args);
            if let CallRoute::Denied(reason) = &route {
                ackee_core::log::warn!(function = function.name, %reason, "RPC refused");
                if let Some(session) = world.resource_mut::<ClientSession>() {
                    session.rpc_stats.denied += 1;
                }
            }
            route
        } else if world.resource::<NetRole>() == Some(&NetRole::Client) {
            CallRoute::Denied("the client session is busy".into())
        } else {
            CallRoute::Local
        }
    }
}

fn owner_of(world: &World, entity: Entity) -> Option<Owner> {
    world.get::<Replicated>(entity).map(|r| r.owner)
}

fn entity_of(world: &World, id: NetId) -> Option<Entity> {
    world.resource::<NetEntityMap>()?.entity(world, id)
}

fn server_route(
    world: &mut World,
    entity: Entity,
    component: &str,
    function: &str,
    kind: RpcKind,
    args: &[PropertyValue],
) -> CallRoute {
    if kind == RpcKind::Server {
        return CallRoute::Local;
    }
    // Nobody else has an entity without a network id.
    let Some(id) = world.get::<NetId>(entity).copied() else {
        return CallRoute::Local;
    };
    let Some(session) = world.resource::<ServerSession>() else {
        return CallRoute::Local;
    };
    let clients = session.session.clients();
    let (peers, route) = match kind {
        RpcKind::Client => match owner_of(world, entity) {
            Some(Owner::Client(peer)) => (
                clients.into_iter().filter(|p| *p == peer).collect(),
                CallRoute::Remote,
            ),
            _ => return CallRoute::Local,
        },
        _ => (
            clients
                .into_iter()
                .filter(|p| session.snapshots.is_relevant(*p, id))
                .collect::<Vec<_>>(),
            CallRoute::LocalAndRemote,
        ),
    };
    let Some(mut session) = world.remove_resource::<ServerSession>() else {
        return CallRoute::Local;
    };
    let result = encode(&session.rpcs, world, id, component, function, args, None);
    let route = match result {
        Ok((bytes, desc_channel)) => {
            // Multicasts are what a spectator would hear (Phase 88d).
            if kind == RpcKind::Multicast {
                session.record_reliable(desc_channel, &bytes);
            }
            for peer in peers {
                match session
                    .session
                    .transport_mut()
                    .send(peer, desc_channel, &bytes)
                {
                    Ok(()) => session.rpc_stats.sent += 1,
                    Err(error) => {
                        ackee_core::log::warn!(%peer, %error, function, "could not send an RPC")
                    }
                }
            }
            route
        }
        Err(reason) => {
            session.rpc_stats.denied += 1;
            ackee_core::log::warn!(function, %reason, "RPC refused");
            CallRoute::Denied(reason)
        }
    };
    world.insert_resource(session);
    route
}

fn client_route(
    world: &mut World,
    entity: Entity,
    component: &str,
    function: &str,
    kind: RpcKind,
    args: &[PropertyValue],
) -> CallRoute {
    if kind != RpcKind::Server {
        return CallRoute::Denied(format!(
            "{kind} RPCs are called by the server, not by a client"
        ));
    }
    let Some(session) = world.resource::<ClientSession>() else {
        return CallRoute::Denied("no client session".into());
    };
    let Some(me) = session
        .session
        .client_id()
        .filter(|_| session.session.is_joined())
    else {
        return CallRoute::Denied("not connected to a server".into());
    };
    let Some(id) = world.get::<NetId>(entity).copied() else {
        return CallRoute::Denied("the entity is not replicated".into());
    };
    if owner_of(world, entity) != Some(Owner::Client(me)) {
        return CallRoute::Denied(
            "only the client that owns the entity may call its server RPCs".into(),
        );
    }
    // Re-simulating a predicted tick runs its calls again; they were sent the first time.
    if session.replaying.is_some() {
        return CallRoute::Remote;
    }
    let Some(mut session) = world.remove_resource::<ClientSession>() else {
        return CallRoute::Denied("no client session".into());
    };
    // The server judges the call against the world as this client is showing it.
    let view_tick = session
        .remote_clock
        .as_ref()
        .and_then(ackee_net::RemoteClock::render_tick);
    let route = match encode(
        &session.rpcs,
        world,
        id,
        component,
        function,
        args,
        view_tick,
    ) {
        Ok((bytes, channel)) => {
            match session
                .session
                .transport_mut()
                .send(PeerId::SERVER, channel, &bytes)
            {
                Ok(()) => session.rpc_stats.sent += 1,
                Err(error) => {
                    ackee_core::log::warn!(%error, function, "could not send an RPC")
                }
            }
            CallRoute::Remote
        }
        Err(reason) => CallRoute::Denied(reason),
    };
    world.insert_resource(session);
    route
}

fn encode(
    schema: &RpcSchema,
    world: &World,
    id: NetId,
    component: &str,
    function: &str,
    args: &[PropertyValue],
    view_tick: Option<f64>,
) -> Result<(Vec<u8>, ackee_net::Channel), String> {
    let index = schema
        .index_of(component, function)
        .ok_or_else(|| format!("`{component}.{function}` is not in the RPC schema"))?;
    let channel = schema
        .get(index)
        .map_or(ackee_net::Channel::ReliableOrdered, RpcDesc::channel);
    let bytes = RpcCall {
        id,
        index,
        args: args.to_vec(),
        view_tick,
    }
    .encode(schema, world)
    .map_err(|e| e.to_string())?;
    Ok((bytes, channel))
}

/// On a server, while receiving (the session out of the world): a client's RPC message,
/// counted, rate limited and decoded. Checks against the world come when it runs.
pub(super) fn server_accept(
    session: &mut ServerSession,
    world: &World,
    peer: PeerId,
    bytes: &[u8],
) -> Option<(PeerId, RpcCall)> {
    session.rpc_stats.received += 1;
    let template = &session.rpc_limit;
    let limiter = session
        .rpc_limiters
        .entry(peer)
        .or_insert_with(|| template.clone());
    if !limiter.try_take() {
        session.rpc_stats.rate_limited += 1;
        session.strike(peer, Offense::RateLimited);
        return None;
    }
    match RpcCall::decode(bytes, &session.rpcs, world)? {
        Ok(call) => Some((peer, call)),
        Err(error) => {
            session.rpc_stats.rejected += 1;
            session.strike(peer, Offense::Malformed);
            ackee_core::log::debug!(%peer, %error, "bad RPC message");
            None
        }
    }
}

/// On a server, with the session back in the world: runs the calls clients made that pass
/// the checks (a `server` RPC, on an entity the caller owns).
pub(super) fn server_run(world: &mut World, calls: Vec<(PeerId, RpcCall)>) {
    for (peer, call) in calls {
        if world
            .resource::<ServerSession>()
            .is_none_or(|session| session.is_kicked(peer))
        {
            continue;
        }
        // A call the client may not make is its fault; one that fails running is not.
        let outcome = match check_server_call(world, peer, &call) {
            Err(reason) => Err((reason, true)),
            Ok((entity, desc)) => {
                // Ray casts in the call see the world the client was showing (lag
                // compensation).
                let rewound = call
                    .view_tick
                    .and_then(|view| super::lag::rewind(world, view, Some(entity)));
                let result = invoke(world, entity, &desc, &call.args);
                if rewound.is_some() {
                    super::lag::restore(world);
                }
                result.map_err(|reason| (reason, false))
            }
        };
        let Some(session) = world.resource_mut::<ServerSession>() else {
            return;
        };
        match outcome {
            Ok(()) => session.rpc_stats.invoked += 1,
            Err((reason, offense)) => {
                session.rpc_stats.rejected += 1;
                if offense {
                    session.strike(peer, Offense::Refused);
                }
                ackee_core::log::debug!(%peer, %reason, "RPC from a client not run");
            }
        }
    }
}

fn check_server_call(
    world: &World,
    peer: PeerId,
    call: &RpcCall,
) -> Result<(Entity, RpcDesc), String> {
    let session = world
        .resource::<ServerSession>()
        .ok_or("no server session")?;
    let desc = session
        .rpcs
        .get(call.index)
        .ok_or("an unknown RPC")?
        .clone();
    if desc.kind != RpcKind::Server {
        return Err(format!("a client sent a {} RPC", desc.kind));
    }
    let entity = entity_of(world, call.id).ok_or("no such entity")?;
    if owner_of(world, entity) != Some(Owner::Client(peer)) {
        return Err(format!(
            "`{}` on an entity the caller does not own",
            desc.function
        ));
    }
    Ok((entity, desc))
}

/// On a client, with the session in the world: runs a `client` or `multicast` RPC the
/// server sent.
pub(super) fn client_run(world: &mut World, bytes: &[u8]) {
    let decoded = {
        let Some(session) = world.resource::<ClientSession>() else {
            return;
        };
        RpcCall::decode(bytes, &session.rpcs, world)
    };
    let Some(decoded) = decoded else {
        return;
    };
    let outcome = decoded.map_err(|e| e.to_string()).and_then(|call| {
        let desc = world
            .resource::<ClientSession>()
            .and_then(|s| s.rpcs.get(call.index).cloned())
            .ok_or("an unknown RPC")?;
        if desc.kind == RpcKind::Server {
            return Err("the server sent a server RPC".to_string());
        }
        let entity = entity_of(world, call.id).ok_or("no such entity")?;
        invoke(world, entity, &desc, &call.args)
    });
    let Some(session) = world.resource_mut::<ClientSession>() else {
        return;
    };
    session.rpc_stats.received += 1;
    match outcome {
        Ok(()) => session.rpc_stats.invoked += 1,
        Err(reason) => {
            session.rpc_stats.rejected += 1;
            ackee_core::log::debug!(%reason, "RPC from the server not run");
        }
    }
}

fn invoke(
    world: &mut World,
    entity: Entity,
    desc: &RpcDesc,
    args: &[PropertyValue],
) -> Result<(), String> {
    if world.resource::<ScriptHost>().is_none() {
        return Err("no script host".into());
    }
    world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.invoke_function(world, entity, &desc.component, &desc.function, args)
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

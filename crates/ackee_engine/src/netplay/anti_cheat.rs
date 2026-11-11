//! Anti-cheat in networked play (Phase 88e): the engine carries an anti-cheat service's
//! messages between each client and the server as [`wire::ANTI_CHEAT`] (reliable ordered),
//! registers clients with the server's half as they join and leave, and disconnects a client
//! the service says to. Which service runs is the game's choice ([`use_anti_cheat_server`],
//! [`use_anti_cheat_client`]): Easy Anti-Cheat through the EOS shim, or none, the default,
//! which sends nothing and changes nothing on the wire.

use ackee_ecs::World;
use ackee_net::{Channel, NetClient, PeerId, wire};
use ackee_platform_services::anti_cheat::{AntiCheatAction, AntiCheatClient, AntiCheatServer};

use super::ServerSession;

/// The anti-cheat service a session uses, and what it did.
#[derive(Debug, Default)]
pub struct NetAntiCheat {
    server: Option<Box<dyn AntiCheatServer>>,
    client: Option<Box<dyn AntiCheatClient>>,
    began: bool,
    /// Clients disconnected on the service's word (server).
    pub kicks: u64,
    /// What the service found wrong with this machine (client), oldest first.
    pub violations: Vec<String>,
}

/// The server's half of an anti-cheat service, for the session this world serves.
pub fn use_anti_cheat_server(world: &mut World, service: Box<dyn AntiCheatServer>) {
    ackee_core::log::info!(backend = service.backend(), "anti-cheat on the server");
    resource(world).server = Some(service);
}

/// The client's half, for the session this world joins.
pub fn use_anti_cheat_client(world: &mut World, service: Box<dyn AntiCheatClient>) {
    ackee_core::log::info!(backend = service.backend(), "anti-cheat on this client");
    resource(world).client = Some(service);
}

/// What the anti-cheat service did, if one runs.
pub fn anti_cheat(world: &World) -> Option<&NetAntiCheat> {
    world.resource::<NetAntiCheat>()
}

fn resource(world: &mut World) -> &mut NetAntiCheat {
    if world.resource::<NetAntiCheat>().is_none() {
        world.insert_resource(NetAntiCheat::default());
    }
    world
        .resource_mut::<NetAntiCheat>()
        .expect("inserted above")
}

fn message(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.len() > wire::MAX_ANTI_CHEAT_BYTES {
        ackee_core::log::warn!(
            bytes = payload.len(),
            "an anti-cheat message is too long to send"
        );
        return None;
    }
    let mut bytes = Vec::with_capacity(payload.len() + 1);
    bytes.push(wire::ANTI_CHEAT);
    bytes.extend_from_slice(payload);
    Some(bytes)
}

/// Server: a client joined (or came back as `peer`).
pub(super) fn joined(world: &mut World, peer: PeerId) {
    if let Some(service) = world
        .resource_mut::<NetAntiCheat>()
        .and_then(|a| a.server.as_mut())
    {
        service.register(peer.0, &peer.0.to_string());
    }
}

/// Server: a client left.
pub(super) fn left(world: &mut World, peer: PeerId) {
    if let Some(service) = world
        .resource_mut::<NetAntiCheat>()
        .and_then(|a| a.server.as_mut())
    {
        service.unregister(peer.0);
    }
}

/// Server: a client's anti-cheat message. Without a service it is dropped.
pub(super) fn server_message(world: &mut World, peer: PeerId, bytes: &[u8]) {
    if let Some(service) = world
        .resource_mut::<NetAntiCheat>()
        .and_then(|a| a.server.as_mut())
    {
        service.receive(peer.0, &bytes[1..]);
    }
}

/// Server, each frame: the service's messages to its clients, and its kicks.
pub(super) fn server_send(world: &mut World, session: &mut ServerSession) {
    let Some(anti_cheat) = world.resource_mut::<NetAntiCheat>() else {
        return;
    };
    let Some(service) = anti_cheat.server.as_mut() else {
        return;
    };
    service.update();
    while let Some((client, payload)) = service.take_message() {
        if let Some(bytes) = message(&payload) {
            super::send(
                &mut session.session,
                PeerId(client),
                Channel::ReliableOrdered,
                &bytes,
            );
        }
    }
    let mut kicked = 0;
    while let Some(action) = service.take_action() {
        match action {
            AntiCheatAction::Kick { client, reason } => {
                let peer = PeerId(client);
                ackee_core::log::warn!(%peer, %reason, "anti-cheat: disconnecting a client");
                if !session.kicked.contains(&peer) {
                    session.session.disconnect(peer);
                    session.kicked.insert(peer);
                    session.stats.kicked += 1;
                    kicked += 1;
                }
            }
        }
    }
    anti_cheat.kicks += kicked;
}

/// Client: joined the server.
pub(super) fn client_joined(world: &mut World) {
    if let Some(anti_cheat) = world.resource_mut::<NetAntiCheat>()
        && let Some(service) = anti_cheat.client.as_mut()
        && !anti_cheat.began
    {
        service.begin();
        anti_cheat.began = true;
    }
}

/// Client: left the server.
pub(super) fn client_left(world: &mut World) {
    if let Some(anti_cheat) = world.resource_mut::<NetAntiCheat>()
        && let Some(service) = anti_cheat.client.as_mut()
        && anti_cheat.began
    {
        service.end();
        anti_cheat.began = false;
    }
}

/// Client: the server's anti-cheat message.
pub(super) fn client_message(world: &mut World, bytes: &[u8]) {
    if let Some(service) = world
        .resource_mut::<NetAntiCheat>()
        .and_then(|a| a.client.as_mut())
    {
        service.receive(&bytes[1..]);
    }
}

/// Client, each frame: the service's messages to the server, and what it found.
pub(super) fn client_send(world: &mut World, session: &mut NetClient) {
    let Some(anti_cheat) = world.resource_mut::<NetAntiCheat>() else {
        return;
    };
    let Some(service) = anti_cheat.client.as_mut() else {
        return;
    };
    service.update();
    while let Some(payload) = service.take_message() {
        if let Some(bytes) = message(&payload)
            && let Err(error) =
                session
                    .transport_mut()
                    .send(PeerId::SERVER, Channel::ReliableOrdered, &bytes)
        {
            ackee_core::log::warn!(%error, "could not send an anti-cheat message");
        }
    }
    // A service may say the same thing every frame; it is kept once.
    if let Some(violation) = service.take_violation()
        && anti_cheat.violations.last() != Some(&violation)
    {
        ackee_core::log::warn!(%violation, "anti-cheat");
        anti_cheat.violations.push(violation);
    }
}

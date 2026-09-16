//! Sessions over the loopback: joining through the handshake, refusals (protocol, schema,
//! terrain, full server, no or bad hello), leaving both ways, ticks, and the channels staying
//! free for the layers above.

use std::time::Duration;

use ackee_net::{
    Channel, ClientState, ConnectionState, DisconnectReason, HANDSHAKE_TIMEOUT, LeaveReason,
    LoopbackClient, LoopbackHub, NetClient, NetConfig, NetServer, PROTOCOL_VERSION, PeerId,
    Refusal, SessionEvent, Transport,
};

const TICK: Duration = Duration::from_millis(16);
const SCHEMA: u64 = 0x5EED_1234_ABCD_0001;
const TERRAIN: u64 = 0x1515_0000_9999_ABCD;

/// The end of one frame and the start of the next for every end.
fn step(server: &mut NetServer, clients: &mut [NetClient]) {
    server.flush();
    for client in clients.iter_mut() {
        client.flush();
    }
    server.update(TICK);
    for client in clients.iter_mut() {
        client.update(TICK);
    }
}

fn steps(server: &mut NetServer, clients: &mut [NetClient], count: usize) {
    for _ in 0..count {
        step(server, clients);
    }
}

fn server_events(server: &mut NetServer) -> Vec<SessionEvent> {
    let mut events: Vec<SessionEvent> = std::iter::from_fn(|| server.poll_event()).collect();
    events.sort_by_key(|e| format!("{e:?}"));
    events
}

fn client_events(client: &mut NetClient) -> Vec<SessionEvent> {
    std::iter::from_fn(|| client.poll_event()).collect()
}

fn server(hub: &LoopbackHub, config: NetConfig) -> NetServer {
    NetServer::new(hub.server().expect("no server yet"), config, SCHEMA)
}

#[test]
fn clients_join_through_the_handshake() {
    let hub = LoopbackHub::new();
    let mut server = server(&hub, NetConfig::default());
    let mut clients = vec![
        NetClient::new(hub.client(), SCHEMA),
        NetClient::new(hub.client(), SCHEMA),
    ];
    assert_eq!(*clients[0].state(), ClientState::Connecting);
    // Connect, hello, welcome: one step each.
    steps(&mut server, &mut clients, 3);
    assert_eq!(server.clients(), vec![PeerId(1), PeerId(2)]);
    assert_eq!(
        server_events(&mut server),
        vec![
            SessionEvent::Joined(PeerId(1)),
            SessionEvent::Joined(PeerId(2))
        ]
    );
    for (client, id) in clients.iter_mut().zip([1u64, 2]) {
        assert_eq!(
            client_events(client),
            vec![SessionEvent::Joined(PeerId::SERVER)]
        );
        assert_eq!(
            *client.state(),
            ClientState::Joined {
                client_id: id,
                tick: 0,
                tick_rate: 60,
                snapshot_rate: 30,
            }
        );
        assert!(client.is_joined());
        assert_eq!(client.client_id(), Some(PeerId(id)));
    }
    assert!(server.is_joined(PeerId(1)));
    assert!(!server.is_joined(PeerId(3)));

    // Ticks count on the server; a later client is told where the clock stands.
    assert_eq!(server.advance_tick(), 1);
    assert_eq!(server.advance_tick(), 2);
    assert_eq!(server.tick(), 2);
    clients.push(NetClient::new(hub.client(), SCHEMA));
    steps(&mut server, &mut clients, 3);
    assert!(matches!(
        clients[2].state(),
        ClientState::Joined {
            client_id: 3,
            tick: 2,
            ..
        }
    ));
    assert_eq!(server.clients(), vec![PeerId(1), PeerId(2), PeerId(3)]);

    // A client leaves.
    clients[0].disconnect();
    steps(&mut server, &mut clients, 2);
    assert_eq!(
        server_events(&mut server),
        vec![
            SessionEvent::Joined(PeerId(3)),
            SessionEvent::Left {
                peer: PeerId(1),
                reason: DisconnectReason::Remote
            }
        ]
    );
    assert_eq!(server.clients(), vec![PeerId(2), PeerId(3)]);
    assert_eq!(
        client_events(&mut clients[0]),
        vec![SessionEvent::Left {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Local
        }]
    );
    assert_eq!(
        *clients[0].state(),
        ClientState::Ended(LeaveReason::Disconnected(DisconnectReason::Local))
    );

    // The server drops one.
    server.disconnect(PeerId(2));
    steps(&mut server, &mut clients, 3);
    assert_eq!(
        server_events(&mut server),
        vec![SessionEvent::Left {
            peer: PeerId(2),
            reason: DisconnectReason::Local
        }]
    );
    assert_eq!(
        client_events(&mut clients[1]),
        vec![SessionEvent::Left {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Remote
        }]
    );
    assert!(!clients[1].is_joined());
    assert_eq!(server.clients(), vec![PeerId(3)]);
}

#[test]
fn another_schema_or_protocol_is_refused() {
    let hub = LoopbackHub::new();
    let mut server = server(&hub, NetConfig::default());
    let mut clients = vec![
        NetClient::new(hub.client(), SCHEMA + 1),
        NetClient::with_protocol(hub.client(), SCHEMA, PROTOCOL_VERSION + 1),
        NetClient::new(hub.client(), SCHEMA),
    ];
    steps(&mut server, &mut clients, 3);
    let schema = Refusal::Schema {
        server: SCHEMA,
        client: SCHEMA + 1,
    };
    let protocol = Refusal::Protocol {
        server: PROTOCOL_VERSION,
        client: PROTOCOL_VERSION + 1,
    };
    assert_eq!(
        server_events(&mut server),
        vec![
            SessionEvent::Joined(PeerId(3)),
            SessionEvent::Refused {
                peer: PeerId(1),
                refusal: schema.clone()
            },
            SessionEvent::Refused {
                peer: PeerId(2),
                refusal: protocol.clone()
            },
        ]
    );
    assert_eq!(
        client_events(&mut clients[0]),
        vec![SessionEvent::Refused {
            peer: PeerId::SERVER,
            refusal: schema.clone()
        }]
    );
    assert_eq!(
        *clients[0].state(),
        ClientState::Ended(LeaveReason::Refused(schema))
    );
    assert_eq!(
        client_events(&mut clients[1]),
        vec![SessionEvent::Refused {
            peer: PeerId::SERVER,
            refusal: protocol
        }]
    );
    assert_eq!(server.clients(), vec![PeerId(3)]);

    // The connections end without further events.
    steps(&mut server, &mut clients, 30);
    assert_eq!(
        clients[0].transport().state(),
        ConnectionState::Disconnected
    );
    assert_eq!(
        clients[1].transport().state(),
        ConnectionState::Disconnected
    );
    assert!(server_events(&mut server).is_empty());
    assert!(client_events(&mut clients[0]).is_empty());
    assert!(client_events(&mut clients[1]).is_empty());
    assert_eq!(server.transport().peers(), vec![PeerId(3)]);
}

/// A server standing on one terrain takes only clients standing on the same one: another
/// hash, and no terrain at all, are both refused with the two hashes to compare.
#[test]
fn another_terrain_is_refused() {
    let hub = LoopbackHub::new();
    let mut island = NetServer::new(hub.server().unwrap(), NetConfig::default(), SCHEMA)
        .with_terrain_hash(TERRAIN);
    assert_eq!(island.terrain_hash(), TERRAIN);
    let mut clients = vec![
        NetClient::new(hub.client(), SCHEMA).with_terrain_hash(TERRAIN + 1),
        NetClient::new(hub.client(), SCHEMA),
        NetClient::new(hub.client(), SCHEMA).with_terrain_hash(TERRAIN),
    ];
    assert_eq!(clients[1].terrain_hash(), 0, "no terrain by default");
    steps(&mut island, &mut clients, 3);

    let edited = Refusal::Terrain {
        server: TERRAIN,
        client: TERRAIN + 1,
    };
    let none = Refusal::Terrain {
        server: TERRAIN,
        client: 0,
    };
    assert_eq!(
        server_events(&mut island),
        vec![
            SessionEvent::Joined(PeerId(3)),
            SessionEvent::Refused {
                peer: PeerId(1),
                refusal: edited.clone()
            },
            SessionEvent::Refused {
                peer: PeerId(2),
                refusal: none.clone()
            },
        ]
    );
    assert_eq!(
        *clients[0].state(),
        ClientState::Ended(LeaveReason::Refused(edited))
    );
    assert_eq!(
        *clients[1].state(),
        ClientState::Ended(LeaveReason::Refused(none))
    );
    assert!(clients[2].is_joined());
    assert_eq!(island.clients(), vec![PeerId(3)]);

    // Everything else equal, a terrainless server still takes a terrainless client.
    let hub = LoopbackHub::new();
    let mut plain = server(&hub, NetConfig::default());
    let mut clients = vec![NetClient::new(hub.client(), SCHEMA)];
    steps(&mut plain, &mut clients, 3);
    assert!(clients[0].is_joined());
}

#[test]
fn a_full_server_refuses_the_next_client() {
    let hub = LoopbackHub::new();
    let mut server = server(
        &hub,
        NetConfig {
            max_clients: 1,
            ..NetConfig::default()
        },
    );
    let mut clients = vec![NetClient::new(hub.client(), SCHEMA)];
    steps(&mut server, &mut clients, 3);
    assert_eq!(server.clients(), vec![PeerId(1)]);
    clients.push(NetClient::new(hub.client(), SCHEMA));
    steps(&mut server, &mut clients, 3);
    assert_eq!(
        client_events(&mut clients[1]),
        vec![SessionEvent::Refused {
            peer: PeerId::SERVER,
            refusal: Refusal::Full { max_clients: 1 }
        }]
    );
    assert_eq!(server.clients(), vec![PeerId(1)]);

    // Room again once the first leaves.
    clients[0].disconnect();
    steps(&mut server, &mut clients, 2);
    clients.push(NetClient::new(hub.client(), SCHEMA));
    steps(&mut server, &mut clients, 3);
    assert!(clients[2].is_joined());
    assert_eq!(server.clients(), vec![PeerId(3)]);
}

/// Steps the server and a raw transport that is not a session client.
fn step_raw(server: &mut NetServer, raw: &mut LoopbackClient) {
    server.flush();
    raw.flush();
    server.update(TICK);
    raw.update(TICK);
}

#[test]
fn a_silent_or_babbling_client_is_dropped() {
    let hub = LoopbackHub::new();
    let mut server = server(&hub, NetConfig::default());

    let mut silent = hub.client();
    let timeout_steps = (HANDSHAKE_TIMEOUT.as_millis() / TICK.as_millis()) as usize;
    for _ in 0..timeout_steps + 2 {
        step_raw(&mut server, &mut silent);
    }
    assert_eq!(
        server_events(&mut server),
        vec![SessionEvent::Refused {
            peer: PeerId(1),
            refusal: Refusal::NoHello
        }]
    );
    step_raw(&mut server, &mut silent);
    assert_eq!(silent.state(), ConnectionState::Disconnected);
    assert!(server.clients().is_empty());

    let mut babbler = hub.client();
    step_raw(&mut server, &mut babbler);
    step_raw(&mut server, &mut babbler);
    assert!(babbler.is_connected(PeerId::SERVER));
    babbler
        .send(PeerId::SERVER, Channel::ReliableOrdered, b"hi there")
        .unwrap();
    step_raw(&mut server, &mut babbler);
    step_raw(&mut server, &mut babbler);
    assert_eq!(
        server_events(&mut server),
        vec![SessionEvent::Refused {
            peer: PeerId(2),
            refusal: Refusal::BadHello
        }]
    );
    for _ in 0..30 {
        step_raw(&mut server, &mut babbler);
    }
    assert_eq!(babbler.state(), ConnectionState::Disconnected);
    assert!(server.transport().peers().is_empty());
}

#[test]
fn joined_clients_keep_the_channels() {
    let hub = LoopbackHub::new();
    let mut server = server(&hub, NetConfig::default());
    let mut clients = vec![NetClient::new(hub.client(), SCHEMA)];
    steps(&mut server, &mut clients, 3);
    assert!(clients[0].is_joined());
    server_events(&mut server);
    client_events(&mut clients[0]);

    server
        .transport_mut()
        .send(PeerId(1), Channel::ReliableOrdered, b"spawn")
        .unwrap();
    clients[0]
        .transport_mut()
        .send(PeerId::SERVER, Channel::UnreliableSequenced, b"input")
        .unwrap();
    step(&mut server, &mut clients);
    assert_eq!(
        clients[0]
            .transport_mut()
            .receive(PeerId::SERVER, Channel::ReliableOrdered),
        Some(b"spawn".to_vec())
    );
    assert_eq!(
        server
            .transport_mut()
            .receive(PeerId(1), Channel::UnreliableSequenced),
        Some(b"input".to_vec())
    );
    assert!(server_events(&mut server).is_empty());
    assert!(client_events(&mut clients[0]).is_empty());
}

#[test]
fn a_vanished_server_ends_the_attempt() {
    let hub = LoopbackHub::new();
    let server = server(&hub, NetConfig::default());
    let mut clients = [NetClient::new(hub.client(), SCHEMA)];
    drop(server);
    clients[0].update(TICK);
    assert_eq!(
        client_events(&mut clients[0]),
        vec![SessionEvent::Left {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Remote
        }]
    );
    assert!(matches!(
        clients[0].state(),
        ClientState::Ended(LeaveReason::Disconnected(_))
    ));
}

#[test]
fn a_flood_of_connections_is_turned_away() {
    let hub = LoopbackHub::new();
    let mut server = server(&hub, NetConfig::default());
    server.set_handshake_limit(10.0, 4.0);

    // Ten connections in one frame: four get a handshake, six are dropped unanswered.
    let mut raw: Vec<LoopbackClient> = (0..10).map(|_| hub.client()).collect();
    let step_all = |server: &mut NetServer, raw: &mut [LoopbackClient]| {
        server.flush();
        for client in raw.iter_mut() {
            client.flush();
        }
        server.update(TICK);
        for client in raw.iter_mut() {
            client.update(TICK);
        }
    };
    for _ in 0..3 {
        step_all(&mut server, &mut raw);
    }
    let busy = server_events(&mut server)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                SessionEvent::Refused {
                    refusal: Refusal::Busy,
                    ..
                }
            )
        })
        .count();
    assert_eq!(busy, 6);
    let connected = raw
        .iter()
        .filter(|c| c.state() == ConnectionState::Connected)
        .count();
    assert_eq!(connected, 4, "the rest were dropped");

    // The allowance comes back with time: a real client joins later.
    for _ in 0..60 {
        step_all(&mut server, &mut raw);
    }
    let _ = server_events(&mut server);
    let mut client = NetClient::new(hub.client(), SCHEMA);
    steps(&mut server, std::slice::from_mut(&mut client), 10);
    assert!(client.is_joined(), "{:?}", client.state());
}

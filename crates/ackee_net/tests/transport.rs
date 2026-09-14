//! The loopback transport: connecting, every channel, simulated conditions, disconnects and
//! measurements. Everything here runs on simulated time.

use std::collections::BTreeSet;
use std::time::Duration;

use ackee_net::{
    Channel, ConnectionState, DisconnectReason, LoopbackClient, LoopbackHub, LoopbackServer,
    MAX_MESSAGE_BYTES, NetworkConditions, PeerId, SendError, Transport, TransportEvent,
};

const TICK: Duration = Duration::from_millis(16);

/// The end of one frame and the start of the next for every end: everyone flushes what the
/// frame sent, then everyone updates and receives it.
fn step(server: &mut LoopbackServer, clients: &mut [LoopbackClient]) {
    server.flush();
    for client in clients.iter_mut() {
        client.flush();
    }
    server.update(TICK);
    for client in clients.iter_mut() {
        client.update(TICK);
    }
}

fn events<T: Transport>(transport: &mut T) -> Vec<TransportEvent> {
    std::iter::from_fn(|| transport.poll_event()).collect()
}

fn messages<T: Transport>(transport: &mut T, peer: PeerId, channel: Channel) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| transport.receive(peer, channel)).collect()
}

fn numbers<T: Transport>(transport: &mut T, peer: PeerId, channel: Channel) -> Vec<u32> {
    messages(transport, peer, channel)
        .iter()
        .map(|m| u32::from_le_bytes(m[..4].try_into().unwrap()))
        .collect()
}

/// A server and `count` connected clients, with their connection events consumed.
fn connect(hub: &LoopbackHub, count: usize) -> (LoopbackServer, Vec<LoopbackClient>) {
    let mut server = hub.server().expect("no server yet");
    let mut clients: Vec<LoopbackClient> = (0..count).map(|_| hub.client()).collect();
    // The server accepts on its first update; the clients see that on their next one.
    step(&mut server, &mut clients);
    step(&mut server, &mut clients);
    let mut connected: Vec<TransportEvent> = events(&mut server);
    connected.sort_by_key(|e| match e {
        TransportEvent::Connected(peer) => peer.0,
        TransportEvent::Disconnected { .. } => u64::MAX,
    });
    let expected: Vec<TransportEvent> = clients
        .iter()
        .map(|client| TransportEvent::Connected(client.id()))
        .collect();
    assert_eq!(connected, expected);
    for client in &mut clients {
        assert_eq!(
            events(client),
            vec![TransportEvent::Connected(PeerId::SERVER)]
        );
        assert_eq!(client.state(), ConnectionState::Connected);
        assert_eq!(client.peers(), vec![PeerId::SERVER]);
    }
    let ids: Vec<PeerId> = clients.iter().map(|client| client.id()).collect();
    assert_eq!(server.peers(), ids);
    (server, clients)
}

#[test]
fn clients_connect_and_get_ids_from_one() {
    let hub = LoopbackHub::new();
    let (server, clients) = connect(&hub, 2);
    assert_eq!(clients[0].id(), PeerId(1));
    assert_eq!(clients[1].id(), PeerId(2));
    assert_eq!(server.state(), ConnectionState::Connected);
    assert!(server.is_connected(PeerId(1)));
    assert!(!server.is_connected(PeerId(3)));
    assert!(hub.server().is_none(), "one server at a time");
}

#[test]
fn every_channel_carries_messages_both_ways() {
    let hub = LoopbackHub::new();
    let (mut server, mut clients) = connect(&hub, 2);
    for channel in Channel::ALL {
        for client in &mut clients {
            let to_server = format!("{channel:?} from {}", client.id());
            client
                .send(PeerId::SERVER, channel, to_server.as_bytes())
                .unwrap();
            let to_client = format!("{channel:?} to {}", client.id());
            server
                .send(client.id(), channel, to_client.as_bytes())
                .unwrap();
        }
    }
    step(&mut server, &mut clients);
    for channel in Channel::ALL {
        for client in &mut clients {
            let got = messages(&mut server, client.id(), channel);
            assert_eq!(
                got,
                vec![format!("{channel:?} from {}", client.id()).into_bytes()]
            );
            let got = messages(client, PeerId::SERVER, channel);
            assert_eq!(
                got,
                vec![format!("{channel:?} to {}", client.id()).into_bytes()]
            );
        }
    }
    // Nothing more, and nothing for a peer that does not exist.
    assert!(messages(&mut server, PeerId(1), Channel::Unreliable).is_empty());
    assert!(messages(&mut server, PeerId(9), Channel::Unreliable).is_empty());
    assert!(messages(&mut clients[0], PeerId(1), Channel::Unreliable).is_empty());
}

#[test]
fn a_flushed_message_is_readable_on_the_next_update() {
    let hub = LoopbackHub::new();
    let (mut server, mut clients) = connect(&hub, 1);
    server
        .send(PeerId(1), Channel::ReliableOrdered, b"now")
        .unwrap();
    assert!(
        clients[0]
            .receive(PeerId::SERVER, Channel::ReliableOrdered)
            .is_none()
    );
    server.flush();
    clients[0].update(TICK);
    assert_eq!(
        clients[0].receive(PeerId::SERVER, Channel::ReliableOrdered),
        Some(b"now".to_vec())
    );
}

#[test]
fn the_sequenced_channel_only_moves_forward() {
    let reordering = NetworkConditions {
        reorder: 0.5,
        ..NetworkConditions::PERFECT
    };
    let hub = LoopbackHub::with_seed(3);
    hub.set_default_conditions(reordering);
    let (mut server, mut clients) = connect(&hub, 1);
    // One packet a step, so a held-back packet is overtaken by the next one on its channel.
    let mut run = |channel: Channel| {
        let mut got = Vec::new();
        for n in 0..300u32 {
            server.send(PeerId(1), channel, &n.to_le_bytes()).unwrap();
            step(&mut server, &mut clients);
            got.extend(numbers(&mut clients[0], PeerId::SERVER, channel));
        }
        for _ in 0..20 {
            step(&mut server, &mut clients);
            got.extend(numbers(&mut clients[0], PeerId::SERVER, channel));
        }
        got
    };
    let sequenced = run(Channel::UnreliableSequenced);
    let plain = run(Channel::Unreliable);
    assert!(
        sequenced.windows(2).all(|w| w[0] < w[1]),
        "sequenced messages only get newer: {sequenced:?}"
    );
    assert!(sequenced.len() < 300, "overtaken messages were dropped");
    assert!(
        sequenced.len() > 150,
        "most still arrived: {}",
        sequenced.len()
    );
    assert_eq!(plain.len(), 300, "the plain channel keeps them all");
    assert!(
        plain.windows(2).any(|w| w[0] > w[1]),
        "and delivers them out of order"
    );
}

/// The roadmap's conditions, plus duplicates and reordering.
fn bad_conditions() -> NetworkConditions {
    NetworkConditions {
        latency: Duration::from_millis(150),
        jitter: Duration::from_millis(20),
        loss: 0.05,
        duplicate: 0.05,
        reorder: 0.05,
    }
}

#[test]
fn reliable_channels_survive_bad_conditions() {
    let hub = LoopbackHub::with_seed(7);
    hub.set_default_conditions(NetworkConditions {
        loss: 0.3,
        ..bad_conditions()
    });
    let (mut server, mut clients) = connect(&hub, 1);
    const COUNT: u32 = 500;
    let mut ordered_down = Vec::new();
    let mut unordered_down = Vec::new();
    let mut ordered_up = Vec::new();
    let mut sent = 0u32;
    let mut steps = 0;
    while ordered_down.len() < COUNT as usize
        || unordered_down.len() < COUNT as usize
        || ordered_up.len() < COUNT as usize
    {
        for _ in 0..5 {
            if sent < COUNT {
                let bytes = sent.to_le_bytes();
                server
                    .send(PeerId(1), Channel::ReliableOrdered, &bytes)
                    .unwrap();
                server
                    .send(PeerId(1), Channel::ReliableUnordered, &bytes)
                    .unwrap();
                clients[0]
                    .send(PeerId::SERVER, Channel::ReliableOrdered, &bytes)
                    .unwrap();
                sent += 1;
            }
        }
        step(&mut server, &mut clients);
        ordered_down.extend(numbers(
            &mut clients[0],
            PeerId::SERVER,
            Channel::ReliableOrdered,
        ));
        unordered_down.extend(numbers(
            &mut clients[0],
            PeerId::SERVER,
            Channel::ReliableUnordered,
        ));
        ordered_up.extend(numbers(&mut server, PeerId(1), Channel::ReliableOrdered));
        steps += 1;
        assert!(steps < 5000, "still waiting after {steps} steps");
    }
    let expected: Vec<u32> = (0..COUNT).collect();
    assert_eq!(ordered_down, expected);
    assert_eq!(ordered_up, expected);
    let unordered: BTreeSet<u32> = unordered_down.iter().copied().collect();
    assert_eq!(unordered_down.len(), COUNT as usize, "no duplicates");
    assert_eq!(unordered, expected.into_iter().collect());
    assert!(clients[0].stats(PeerId::SERVER).unwrap().packet_loss > 0.1);
}

#[test]
fn large_messages_are_sliced_and_put_back_together() {
    let hub = LoopbackHub::with_seed(9);
    hub.set_default_conditions(NetworkConditions {
        loss: 0.2,
        ..NetworkConditions::PERFECT
    });
    let (mut server, mut clients) = connect(&hub, 1);
    let big: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    server
        .send(PeerId(1), Channel::ReliableOrdered, &big)
        .unwrap();
    let mut got = None;
    for _ in 0..500 {
        step(&mut server, &mut clients);
        if let Some(message) = clients[0].receive(PeerId::SERVER, Channel::ReliableOrdered) {
            got = Some(message);
            break;
        }
    }
    assert_eq!(got.as_deref(), Some(big.as_slice()));

    let too_big = vec![0u8; MAX_MESSAGE_BYTES + 1];
    assert_eq!(
        server.send(PeerId(1), Channel::ReliableOrdered, &too_big),
        Err(SendError::TooLarge {
            len: MAX_MESSAGE_BYTES + 1,
            max: MAX_MESSAGE_BYTES
        })
    );
    let just_fits = vec![1u8; MAX_MESSAGE_BYTES];
    assert_eq!(
        server.send(PeerId(1), Channel::ReliableUnordered, &just_fits),
        Ok(())
    );
}

#[test]
fn latency_delays_delivery_by_the_configured_time() {
    let hub = LoopbackHub::new();
    hub.set_default_conditions(NetworkConditions {
        latency: Duration::from_millis(100),
        ..NetworkConditions::PERFECT
    });
    let (mut server, mut clients) = connect(&hub, 1);
    server
        .send(PeerId(1), Channel::Unreliable, b"late")
        .unwrap();
    let mut steps = 0;
    loop {
        step(&mut server, &mut clients);
        steps += 1;
        if clients[0]
            .receive(PeerId::SERVER, Channel::Unreliable)
            .is_some()
        {
            break;
        }
        assert!(steps < 20, "never arrived");
    }
    // 100 ms is between 6 and 7 ticks of 16 ms.
    assert_eq!(steps, 7, "arrived after {steps} steps");
}

#[test]
fn conditions_change_live() {
    let hub = LoopbackHub::new();
    let (mut server, mut clients) = connect(&hub, 1);
    assert_eq!(hub.conditions(PeerId(1)), Some(NetworkConditions::PERFECT));
    let blocked = NetworkConditions {
        loss: 1.0,
        ..NetworkConditions::PERFECT
    };
    clients[0].set_conditions(blocked);
    assert_eq!(hub.conditions(PeerId(1)), Some(blocked));
    server
        .send(PeerId(1), Channel::Unreliable, b"lost")
        .unwrap();
    for _ in 0..5 {
        step(&mut server, &mut clients);
    }
    assert!(messages(&mut clients[0], PeerId::SERVER, Channel::Unreliable).is_empty());
    assert!(hub.set_conditions(PeerId(1), NetworkConditions::PERFECT));
    assert!(!hub.set_conditions(PeerId(5), NetworkConditions::PERFECT));
    server
        .send(PeerId(1), Channel::Unreliable, b"found")
        .unwrap();
    step(&mut server, &mut clients);
    assert_eq!(
        messages(&mut clients[0], PeerId::SERVER, Channel::Unreliable),
        vec![b"found".to_vec()]
    );
}

#[test]
fn the_same_seed_gives_the_same_run() {
    let run = |seed: u64| {
        let hub = LoopbackHub::with_seed(seed);
        hub.set_default_conditions(bad_conditions());
        let (mut server, mut clients) = connect(&hub, 2);
        let mut trace = Vec::new();
        for n in 0..200u32 {
            for client in &mut clients {
                server
                    .send(client.id(), Channel::Unreliable, &n.to_le_bytes())
                    .unwrap();
                client
                    .send(
                        PeerId::SERVER,
                        Channel::UnreliableSequenced,
                        &n.to_le_bytes(),
                    )
                    .unwrap();
            }
            step(&mut server, &mut clients);
            for client in &mut clients {
                trace.push(numbers(client, PeerId::SERVER, Channel::Unreliable));
                trace.push(numbers(
                    &mut server,
                    client.id(),
                    Channel::UnreliableSequenced,
                ));
            }
        }
        trace
    };
    assert_eq!(run(42), run(42));
    assert_ne!(run(42), run(43));
}

#[test]
fn a_client_disconnect_reaches_the_server() {
    let hub = LoopbackHub::new();
    let (mut server, mut clients) = connect(&hub, 2);
    clients[0].disconnect(PeerId::SERVER);
    assert_eq!(clients[0].state(), ConnectionState::Disconnected);
    assert_eq!(
        events(&mut clients[0]),
        vec![TransportEvent::Disconnected {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Local
        }]
    );
    assert_eq!(
        clients[0].send(PeerId::SERVER, Channel::Unreliable, b"x"),
        Err(SendError::NotConnected(PeerId::SERVER))
    );
    step(&mut server, &mut clients);
    assert_eq!(
        events(&mut server),
        vec![TransportEvent::Disconnected {
            peer: PeerId(1),
            reason: DisconnectReason::Remote
        }]
    );
    assert_eq!(server.peers(), vec![PeerId(2)]);
    assert_eq!(
        server.send(PeerId(1), Channel::Unreliable, b"x"),
        Err(SendError::NotConnected(PeerId(1)))
    );
    assert!(server.stats(PeerId(1)).is_none());
    // The other client is unaffected.
    server
        .send(PeerId(2), Channel::ReliableOrdered, b"still here")
        .unwrap();
    step(&mut server, &mut clients);
    assert_eq!(
        messages(&mut clients[1], PeerId::SERVER, Channel::ReliableOrdered),
        vec![b"still here".to_vec()]
    );
}

#[test]
fn a_server_disconnect_reaches_the_client() {
    let hub = LoopbackHub::new();
    let (mut server, mut clients) = connect(&hub, 1);
    server.disconnect(PeerId(1));
    assert!(!server.is_connected(PeerId(1)));
    step(&mut server, &mut clients);
    assert_eq!(
        events(&mut server),
        vec![TransportEvent::Disconnected {
            peer: PeerId(1),
            reason: DisconnectReason::Local
        }]
    );
    step(&mut server, &mut clients);
    assert_eq!(clients[0].state(), ConnectionState::Disconnected);
    assert_eq!(
        events(&mut clients[0]),
        vec![TransportEvent::Disconnected {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Remote
        }]
    );
    assert!(clients[0].peers().is_empty());
}

#[test]
fn dropping_the_server_disconnects_clients_and_frees_the_slot() {
    let hub = LoopbackHub::new();
    let (server, mut clients) = connect(&hub, 1);
    drop(server);
    clients[0].update(TICK);
    assert_eq!(
        events(&mut clients[0]),
        vec![TransportEvent::Disconnected {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Remote
        }]
    );
    let mut next = hub.server().expect("the slot is free again");
    next.update(TICK);
    assert!(next.peers().is_empty(), "old clients do not carry over");
    assert!(events(&mut next).is_empty());
}

#[test]
fn a_client_dropped_before_the_server_saw_it_never_connects() {
    let hub = LoopbackHub::new();
    let mut server = hub.server().unwrap();
    let client = hub.client();
    assert_eq!(client.state(), ConnectionState::Connecting);
    drop(client);
    server.update(TICK);
    assert!(events(&mut server).is_empty());
    assert!(server.peers().is_empty());
}

#[test]
fn a_client_waits_for_a_server() {
    let hub = LoopbackHub::new();
    let mut client = hub.client();
    assert_eq!(
        client.send(PeerId::SERVER, Channel::Unreliable, b"x"),
        Err(SendError::NotConnected(PeerId::SERVER))
    );
    client.update(TICK);
    client.flush();
    assert_eq!(client.state(), ConnectionState::Connecting);
    assert!(events(&mut client).is_empty());
    let mut server = hub.server().unwrap();
    server.update(TICK);
    client.update(TICK);
    assert_eq!(
        events(&mut server),
        vec![TransportEvent::Connected(PeerId(1))]
    );
    assert_eq!(
        events(&mut client),
        vec![TransportEvent::Connected(PeerId::SERVER)]
    );
}

#[test]
fn stats_measure_the_round_trip() {
    let hub = LoopbackHub::new();
    hub.set_default_conditions(NetworkConditions {
        latency: Duration::from_millis(50),
        ..NetworkConditions::PERFECT
    });
    let (mut server, mut clients) = connect(&hub, 1);
    for _ in 0..200 {
        server
            .send(PeerId(1), Channel::Unreliable, b"ping")
            .unwrap();
        clients[0]
            .send(PeerId::SERVER, Channel::Unreliable, b"pong")
            .unwrap();
        step(&mut server, &mut clients);
        messages(&mut clients[0], PeerId::SERVER, Channel::Unreliable);
        messages(&mut server, PeerId(1), Channel::Unreliable);
    }
    for stats in [
        server.stats(PeerId(1)).unwrap(),
        clients[0].stats(PeerId::SERVER).unwrap(),
    ] {
        let rtt = stats.rtt.as_millis();
        assert!((100..=150).contains(&rtt), "rtt {rtt} ms");
        assert!(stats.packet_loss < 0.01);
        assert!(stats.bytes_sent_per_sec > 0.0);
        assert!(stats.bytes_received_per_sec > 0.0);
    }
    assert!(server.stats(PeerId(2)).is_none());
}

#[test]
fn transports_work_behind_a_box() {
    let hub = LoopbackHub::new();
    let (server, mut clients) = connect(&hub, 1);
    let mut server: Box<dyn Transport> = Box::new(server);
    server
        .send(PeerId(1), Channel::ReliableOrdered, b"boxed")
        .unwrap();
    server.flush();
    clients[0].update(TICK);
    assert_eq!(
        clients[0].receive(PeerId::SERVER, Channel::ReliableOrdered),
        Some(b"boxed".to_vec())
    );
}

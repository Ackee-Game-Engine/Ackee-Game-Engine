//! The UDP transport over real sockets on this machine: tokens, insecure servers, the
//! channels, disconnects and the conditioned socket. Netcode's clocks are simulated (ticks
//! of 16 ms per loop turn), the packets go through the OS.

#![cfg(feature = "udp")]

use std::net::SocketAddr;
use std::thread;
use std::time::Duration;

use ackee_net::transport::udp::{
    PrivateKey, TokenParams, UdpClient, UdpServer, UdpServerConfig, connect_token,
    token_from_bytes, token_to_bytes, unix_now,
};
use ackee_net::{
    Channel, ConnectionState, DisconnectReason, NetworkConditions, PeerId, Transport,
    TransportEvent,
};

const TICK: Duration = Duration::from_millis(16);
const PROTOCOL: u64 = 0xACC5_0001;

fn local() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

/// One loop turn: everyone updates, everyone flushes, and the OS gets a moment to move the
/// packets.
fn step(server: &mut UdpServer, clients: &mut [UdpClient]) {
    server.update(TICK);
    for client in clients.iter_mut() {
        client.update(TICK);
    }
    server.flush();
    for client in clients.iter_mut() {
        client.flush();
    }
    thread::sleep(Duration::from_millis(1));
}

fn events<T: Transport>(transport: &mut T) -> Vec<TransportEvent> {
    std::iter::from_fn(|| transport.poll_event()).collect()
}

/// Steps until `done` holds, or fails after `limit` steps.
fn run_until(
    server: &mut UdpServer,
    clients: &mut [UdpClient],
    limit: usize,
    mut done: impl FnMut(&mut UdpServer, &mut [UdpClient]) -> bool,
) {
    for _ in 0..limit {
        step(server, clients);
        if done(server, clients) {
            return;
        }
    }
    panic!("not done after {limit} steps");
}

fn connect_all(server: &mut UdpServer, clients: &mut [UdpClient]) {
    let count = clients.len();
    run_until(server, clients, 1000, |server, clients| {
        server.peers().len() == count
            && clients
                .iter()
                .all(|c| c.state() == ConnectionState::Connected)
    });
}

#[test]
fn secure_clients_connect_with_tokens_and_exchange_messages() {
    let key = PrivateKey::generate();
    let now = unix_now();
    let mut server = UdpServer::bind(UdpServerConfig {
        key: Some(key.clone()),
        now,
        ..UdpServerConfig::new(local(), PROTOCOL)
    })
    .unwrap();
    assert!(server.is_secure());
    let addr = server.public_addr().unwrap();
    assert_ne!(addr.port(), 0);

    // One token from the server, one from a "matchmaker" holding the key, both as bytes.
    let token_a = token_to_bytes(&server.connect_token(11, now).unwrap());
    let mut params = TokenParams::new(PROTOCOL, 12, addr);
    params.user_data = Some([7; ackee_net::transport::udp::USER_DATA_BYTES]);
    let token_b = token_to_bytes(&connect_token(&key, &params, now).unwrap());

    let mut clients = [
        UdpClient::connect(token_from_bytes(&token_a).unwrap(), now).unwrap(),
        UdpClient::connect(token_from_bytes(&token_b).unwrap(), now).unwrap(),
    ];
    assert_eq!(clients[0].client_id(), 11);
    assert_eq!(clients[0].state(), ConnectionState::Connecting);
    connect_all(&mut server, &mut clients);

    let mut connected = events(&mut server);
    connected.sort_by_key(|e| format!("{e:?}"));
    assert_eq!(
        connected,
        vec![
            TransportEvent::Connected(PeerId(11)),
            TransportEvent::Connected(PeerId(12))
        ]
    );
    for client in &mut clients {
        assert_eq!(
            events(client),
            vec![TransportEvent::Connected(PeerId::SERVER)]
        );
    }
    assert_eq!(server.peers(), vec![PeerId(11), PeerId(12)]);
    assert_eq!(server.user_data(PeerId(12)).map(|d| d[0]), Some(7));
    assert!(
        server.user_data(PeerId(11)).is_some(),
        "random bytes when none were given"
    );
    assert!(server.user_data(PeerId(13)).is_none());
    assert_eq!(
        server.client_addr(PeerId(11)).map(|a| a.ip()),
        Some("127.0.0.1".parse().unwrap())
    );

    for channel in Channel::ALL {
        server
            .send(PeerId(11), channel, format!("to 11 {channel:?}").as_bytes())
            .unwrap();
        server
            .send(PeerId(12), channel, format!("to 12 {channel:?}").as_bytes())
            .unwrap();
        clients[0]
            .send(
                PeerId::SERVER,
                channel,
                format!("from 11 {channel:?}").as_bytes(),
            )
            .unwrap();
        clients[1]
            .send(
                PeerId::SERVER,
                channel,
                format!("from 12 {channel:?}").as_bytes(),
            )
            .unwrap();
    }
    let big: Vec<u8> = (0..30_000u32).map(|i| (i % 253) as u8).collect();
    server
        .send(PeerId(11), Channel::ReliableOrdered, &big)
        .unwrap();

    let mut got = Vec::new();
    run_until(&mut server, &mut clients, 1000, |server, clients| {
        for channel in Channel::ALL {
            for id in [11u64, 12] {
                if let Some(m) = server.receive(PeerId(id), channel) {
                    got.push(String::from_utf8(m).unwrap());
                }
            }
            for client in clients.iter_mut() {
                if let Some(m) = client.receive(PeerId::SERVER, channel) {
                    if m.len() == big.len() {
                        assert_eq!(m, big);
                        got.push("big".into());
                    } else {
                        got.push(String::from_utf8(m).unwrap());
                    }
                }
            }
        }
        got.len() == 17
    });
    got.sort();
    let mut expected: Vec<String> = Channel::ALL
        .iter()
        .flat_map(|c| {
            [
                format!("to 11 {c:?}"),
                format!("to 12 {c:?}"),
                format!("from 11 {c:?}"),
                format!("from 12 {c:?}"),
            ]
        })
        .collect();
    expected.push("big".into());
    expected.sort();
    assert_eq!(got, expected);

    let stats = server.stats(PeerId(11)).unwrap();
    assert!(
        stats.rtt < Duration::from_millis(100),
        "rtt {:?}",
        stats.rtt
    );

    // A client leaves; the server hears about it right away.
    clients[0].disconnect(PeerId::SERVER);
    assert_eq!(clients[0].state(), ConnectionState::Disconnected);
    assert_eq!(
        events(&mut clients[0]),
        vec![TransportEvent::Disconnected {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Local
        }]
    );
    run_until(&mut server, &mut clients, 200, |server, _| {
        server.peers() == vec![PeerId(12)]
    });
    assert_eq!(
        events(&mut server),
        vec![TransportEvent::Disconnected {
            peer: PeerId(11),
            reason: DisconnectReason::Remote
        }]
    );

    // The server kicks the other one.
    server.disconnect(PeerId(12));
    run_until(&mut server, &mut clients, 200, |_, clients| {
        clients[1].state() == ConnectionState::Disconnected
    });
    assert_eq!(
        events(&mut clients[1]),
        vec![TransportEvent::Disconnected {
            peer: PeerId::SERVER,
            reason: DisconnectReason::Remote
        }]
    );
    assert_eq!(
        events(&mut server),
        vec![TransportEvent::Disconnected {
            peer: PeerId(12),
            reason: DisconnectReason::Local
        }]
    );
    assert!(server.peers().is_empty());
}

#[test]
fn an_insecure_server_takes_clients_with_the_protocol_id() {
    let now = unix_now();
    let mut server = UdpServer::bind(UdpServerConfig {
        now,
        ..UdpServerConfig::new(local(), PROTOCOL)
    })
    .unwrap();
    assert!(!server.is_secure());
    assert!(
        server.connect_token(1, now).is_err(),
        "no tokens without a key"
    );
    let addr = server.public_addr().unwrap();
    let mut clients = [UdpClient::connect_insecure(addr, PROTOCOL, 5, now).unwrap()];
    connect_all(&mut server, &mut clients);
    assert_eq!(server.peers(), vec![PeerId(5)]);
    clients[0]
        .send(PeerId::SERVER, Channel::ReliableOrdered, b"hi")
        .unwrap();
    let mut got = None;
    run_until(&mut server, &mut clients, 200, |server, _| {
        got = server.receive(PeerId(5), Channel::ReliableOrdered);
        got.is_some()
    });
    assert_eq!(got, Some(b"hi".to_vec()));
}

#[test]
fn another_protocol_id_never_connects() {
    let now = unix_now();
    let mut server = UdpServer::bind(UdpServerConfig {
        now,
        ..UdpServerConfig::new(local(), PROTOCOL)
    })
    .unwrap();
    let addr = server.public_addr().unwrap();
    let mut clients = [UdpClient::connect_insecure(addr, PROTOCOL + 1, 5, now).unwrap()];
    // Netcode gives up after its timeout; the loop moves its clock a quarter second a turn.
    for _ in 0..200 {
        server.update(Duration::from_millis(250));
        clients[0].update(Duration::from_millis(250));
        server.flush();
        clients[0].flush();
        thread::sleep(Duration::from_millis(1));
        if clients[0].state() == ConnectionState::Disconnected {
            break;
        }
    }
    assert_eq!(clients[0].state(), ConnectionState::Disconnected);
    assert_eq!(
        events(&mut clients[0]),
        vec![TransportEvent::Disconnected {
            peer: PeerId::SERVER,
            reason: DisconnectReason::TimedOut
        }]
    );
    assert!(server.peers().is_empty());
    assert!(events(&mut server).is_empty());
}

#[test]
fn a_token_for_another_key_is_denied() {
    let now = unix_now();
    let mut server = UdpServer::bind(UdpServerConfig {
        key: Some(PrivateKey::generate()),
        now,
        ..UdpServerConfig::new(local(), PROTOCOL)
    })
    .unwrap();
    let addr = server.public_addr().unwrap();
    let other_key = PrivateKey::generate();
    let mut params = TokenParams::new(PROTOCOL, 9, addr);
    params.timeout = Duration::from_secs(2);
    let token = connect_token(&other_key, &params, now).unwrap();
    let mut clients = [UdpClient::connect(token, now).unwrap()];
    run_until(&mut server, &mut clients, 1000, |_, clients| {
        clients[0].state() == ConnectionState::Disconnected
    });
    let got = events(&mut clients[0]);
    let [TransportEvent::Disconnected { reason, .. }] = got.as_slice() else {
        panic!("one disconnect event, got {got:?}");
    };
    assert!(
        matches!(
            reason,
            DisconnectReason::TimedOut | DisconnectReason::Denied
        ),
        "{reason:?}"
    );
    assert!(server.peers().is_empty());
}

#[test]
fn conditioned_sockets_keep_reliable_messages_whole_and_in_order() {
    let now = unix_now();
    let conditions = NetworkConditions {
        latency: Duration::from_millis(5),
        jitter: Duration::from_millis(2),
        loss: 0.2,
        duplicate: 0.1,
        reorder: 0.1,
    };
    let mut server = UdpServer::bind(UdpServerConfig {
        conditions,
        seed: 1,
        now,
        ..UdpServerConfig::new(local(), PROTOCOL)
    })
    .unwrap();
    let addr = server.public_addr().unwrap();
    let mut clients =
        [UdpClient::connect_insecure_conditioned(addr, PROTOCOL, 3, now, conditions, 2).unwrap()];
    connect_all(&mut server, &mut clients);

    const COUNT: u32 = 200;
    for n in 0..COUNT {
        server
            .send(PeerId(3), Channel::ReliableOrdered, &n.to_le_bytes())
            .unwrap();
    }
    // One unreliable message a step, so each travels in its own packet.
    let mut sent_up = 0u32;
    let mut down = Vec::new();
    let mut up = 0usize;
    run_until(&mut server, &mut clients, 3000, |server, clients| {
        if sent_up < COUNT {
            clients[0]
                .send(PeerId::SERVER, Channel::Unreliable, &sent_up.to_le_bytes())
                .unwrap();
            sent_up += 1;
        }
        while let Some(m) = clients[0].receive(PeerId::SERVER, Channel::ReliableOrdered) {
            down.push(u32::from_le_bytes(m[..4].try_into().unwrap()));
        }
        while server.receive(PeerId(3), Channel::Unreliable).is_some() {
            up += 1;
        }
        down.len() == COUNT as usize && sent_up == COUNT
    });
    for _ in 0..20 {
        step(&mut server, &mut clients);
        while server.receive(PeerId(3), Channel::Unreliable).is_some() {
            up += 1;
        }
    }
    assert_eq!(down, (0..COUNT).collect::<Vec<_>>());
    assert!(
        up < COUNT as usize,
        "some unreliable messages were lost ({up} of {COUNT})"
    );
    assert!(up > COUNT as usize / 2, "most arrived ({up} of {COUNT})");
}

/// A server that also listens for browser clients still serves native ones, and says where the
/// browser endpoint is. The browser half of this needs a browser: the Playwright job in CI
/// drives it, and what is checked here is that the extra socket changes nothing for UDP.
#[cfg(feature = "web-server")]
#[test]
fn a_server_listening_for_browsers_still_takes_native_clients() {
    use ackee_net::transport::udp::{NATIVE_SOCKET_ID, WEBSOCKET_SOCKET_ID};

    let now = unix_now();
    let mut server = UdpServer::bind(UdpServerConfig {
        now,
        websocket: Some(local()),
        ..UdpServerConfig::new(local(), PROTOCOL)
    })
    .unwrap();

    // Two endpoints: UDP for native clients and a TCP port for browsers, both bound.
    let addr = server.public_addr().unwrap();
    let websocket = server.websocket_addr().expect("a websocket address");
    assert_ne!(addr.port(), 0);
    assert_ne!(websocket.port(), 0);
    assert_ne!(addr, websocket);
    assert_eq!((NATIVE_SOCKET_ID, WEBSOCKET_SOCKET_ID), (0, 1));

    // A native client joins the same session it would have joined without the extra socket.
    let mut clients = [UdpClient::connect_insecure(addr, PROTOCOL, 5, now).unwrap()];
    connect_all(&mut server, &mut clients);
    assert_eq!(server.peers(), vec![PeerId(5)]);
    clients[0]
        .send(
            PeerId::SERVER,
            Channel::ReliableOrdered,
            b"hello from a socket",
        )
        .unwrap();
    let mut got = None;
    run_until(&mut server, &mut clients, 200, |server, _| {
        got = server.receive(PeerId(5), Channel::ReliableOrdered);
        got.is_some()
    });
    assert_eq!(got.as_deref(), Some(&b"hello from a socket"[..]));
}

# Networking

> Phase 9 is in progress. This chapter grows with it; today it covers the transport layer.
> The plan (server-authoritative ticks, snapshot deltas, prediction, interpolation, RPCs,
> lag compensation and a dedicated server) is in
> [the roadmap](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/ROADMAP.md).

Ackee's networking lives in the `ackee_net` crate. Gameplay code will not talk to it
directly: the engine replicates components and calls RPCs on its behalf, in both languages,
through the script API. What follows is for engine work, tests and tools.

## Transports

A *transport* moves messages between a server and its clients. The `Transport` trait is the
one seam; everything above it (replication, input, RPCs) is written against it.

```rust
use std::time::Duration;
use ackee_net::{Channel, LoopbackHub, PeerId, Transport, TransportEvent};

let hub = LoopbackHub::new();
let mut server = hub.server().unwrap();
let mut client = hub.client();

// Every frame: update at the start, flush at the end.
server.update(Duration::from_millis(16));
client.update(Duration::from_millis(16));
assert_eq!(server.poll_event(), Some(TransportEvent::Connected(client.id())));
assert_eq!(client.poll_event(), Some(TransportEvent::Connected(PeerId::SERVER)));

client.send(PeerId::SERVER, Channel::ReliableOrdered, b"hello").unwrap();
client.flush();
server.update(Duration::from_millis(16));
assert_eq!(server.receive(client.id(), Channel::ReliableOrdered), Some(b"hello".to_vec()));
```

A message goes out on one of four channels and comes out whole on the other side, however
many packets it took:

| Channel | Guarantee | For |
|---|---|---|
| `Unreliable` | May be lost, duplicated or reordered | State that is sent again anyway |
| `UnreliableSequenced` | May be lost; anything older than the newest received is dropped | Snapshots, input |
| `ReliableUnordered` | Arrives, in any order | Independent events |
| `ReliableOrdered` | Arrives, in the order sent | Spawns, despawns, RPCs |

Packets stay under 1400 bytes on the wire; bigger messages are sliced and put back together.
A message may have at most 64 KiB, and `send` refuses more. `stats(peer)` reports the
round-trip time, packet loss and bytes per second of a connection.

### Loopback

`LoopbackHub` connects a server and any number of clients inside one process. Tests and
play-in-editor use it: every world gets its own transport, and time is whatever each end
passes to `update`, so a test can step a whole session deterministically.

Each link carries `NetworkConditions`:

```rust
use std::time::Duration;
use ackee_net::{LoopbackHub, NetworkConditions};

let hub = LoopbackHub::with_seed(42);
let client = hub.client_with_conditions(NetworkConditions {
    latency: Duration::from_millis(150), // one way
    jitter: Duration::from_millis(20),   // each packet gets latency ± jitter
    loss: 0.05,                          // share of packets that never arrive
    duplicate: 0.0,                      // share that arrive twice
    reorder: 0.0,                        // share delayed 50 ms so later packets overtake them
});
client.set_conditions(NetworkConditions::PERFECT); // change them live
```

Conditions draw their random choices from the hub's seed, so the same seed, conditions and
traffic give the same delivery on every platform.

### UDP

`transport::udp` (cargo feature `udp`, on by default, off for the web) connects over real
sockets with connect tokens and encryption, in the style of netcode.io:

```rust,ignore
use ackee_net::transport::udp::{PrivateKey, UdpClient, UdpServer, UdpServerConfig, unix_now};

let now = unix_now();
let mut server = UdpServer::bind(UdpServerConfig {
    key: Some(PrivateKey::generate()),
    ..UdpServerConfig::new("0.0.0.0:7777".parse().unwrap(), PROTOCOL_ID)
})?;

// The server (or a matchmaker that shares the key) makes a token for one client id and
// hands it to the client over a secure channel; it is good for 30 seconds.
let token = server.connect_token(client_id, now)?;
let mut client = UdpClient::connect(token, now)?;
```

The token carries the session keys, so every packet after the handshake is encrypted and
authenticated. A server built without a key is *insecure*: any client that knows the
protocol id may connect with `UdpClient::connect_insecure`, which is fine on a LAN or while
developing. Both ends time out after the token's timeout without packets.

Browser transports (WebTransport with a WebSocket fallback) come in Phase 11.

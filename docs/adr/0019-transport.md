# ADR 0019: Network transport

- **Status:** Accepted
- **Date:** 2026-09-14

## Context
Phase 9 replicates a server-authoritative simulation to clients. Everything above the wire
(snapshots, input, prediction, RPCs) needs the same few things from it: messages with a
choice of delivery guarantees, connection events, and measurements. It also needs to run
between several worlds in one process for tests and play-in-editor, with latency and loss
that can be dialed in, and on the internet with encryption and a connection handshake that
resists spoofing. Browsers (Phase 11) cannot open UDP sockets at all.

Writing reliability, ordering, fragmentation and encryption from scratch is a project of its
own. renet2 (a maintained fork of renet) has the channel layer, and its netcode crate has the
netcode.io-style handshake with connect tokens and ChaCha20-Poly1305 encryption, plus
WebTransport and WebSocket sockets behind the same interface for later. It compiles on Rust
1.89 and, without its socket features, on wasm32.

## Decision
- **One trait.** `ackee_net::Transport` is the seam. It is message based: `send(peer,
  channel, bytes)` and `receive(peer, channel)`, with `update(delta)`, `flush()`,
  `poll_event()`, `state()`, `peers()`, `disconnect(peer)` and `stats(peer)`. Time comes from
  the caller, so tests and the editor step it. A server's peers are its clients; a client's
  one peer is `PeerId::SERVER` (id 0, which clients never get). The trait is object safe and
  implemented for `Box<dyn Transport>`.
- **Four channels**, each independent: `Unreliable`, `UnreliableSequenced` (a message older
  than the newest received is dropped: for snapshots and input), `ReliableUnordered` and
  `ReliableOrdered` (for spawns, despawns and RPCs). Reliable channels come from renet2; the
  sequenced one is a 4-byte sequence number over renet2's unreliable channel.
- **renet2 stays inside the crate.** Every implementation shares one private module for the
  channel configuration, sequence numbers, event mapping and stats, so a custom transport
  (the fallback if renet2 stops being maintained) only has to move packets.
- **Packets** are at most 1200 bytes of renet2 payload and 1400 bytes on the wire, under the
  usual path MTU; renet2 slices bigger messages. A message is at most 64 KiB
  (`MAX_MESSAGE_BYTES`); `send` refuses more, so a peer cannot make the other side assemble
  something huge.
- **Loopback** (`LoopbackHub`): any number of clients and one server in a process, connected
  through in-memory packet queues. Each direction of each link runs a `Conditioner` with
  `NetworkConditions { latency, jitter, loss, duplicate, reorder }` on a seeded SplitMix64
  generator, so a run with the same seed and traffic delivers the same packets at the same
  times on every platform. Packets are stamped with the receiver's clock when sent and arrive
  once that clock has moved on by the delay; a reordered packet is delayed by an extra 50 ms
  so later packets overtake it. Connections end only by `disconnect` or by dropping a
  transport: there are no timeouts on the loopback.
- **UDP** (`transport::udp`, feature `udp`, on by default and off for the web): `UdpServer`
  and `UdpClient` over renet2_netcode. A server holds a `PrivateKey`; `connect_token` makes a
  `ConnectToken` for one client id, one server address list, and a limited time, which a
  matchmaker or the server hands to the client over a secure channel. Without a key the server
  is insecure (development and LANs): the protocol id is the only check. `ConditionedSocket`
  wraps a socket with the same conditioner on the wall clock, so real sockets can be tested
  under loss too.
- **Configuration and roles** (`[net]` in `ackee.toml`, `Standalone`, `DedicatedServer`,
  `ListenServer`, `Client`) come with the simulation model in the next milestone, along with
  the protocol version and schema hash checks on connect.

## Consequences
- **Good:** the rest of the engine sees four channels and a handful of methods, and the same
  tests run over the loopback with simulated conditions and over real sockets.
- **Good:** the loopback is deterministic, so a replay under 150 ms latency and 5% loss is
  repeatable, which the reconciliation tests need.
- **Cost:** renet2 and its netcode crate are dependencies of the runtime (and their crypto
  stack: chacha20poly1305). Their APIs are not exposed, so replacing them is contained.
- **Cost:** with a fixed 300 ms resend interval, a lost reliable message costs up to that
  much; the interval will become adaptive if the snapshot tests show it matters.
- **Not yet:** browser sockets (Phase 11, since deferred), and a per-connection bandwidth
  limit (the snapshot milestone sets a per-packet byte budget above the transport instead).

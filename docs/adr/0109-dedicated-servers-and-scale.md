# ADR 0109: Dedicated servers and scale

- **Status:** Accepted (Phase 88)
- **Date:** 2026-10-26
- **Numbering:** 0107 and 0108 belong to phases built beside this one.

## Context

`ackee_server` (Phase 9, secured in 69c) runs a game headless for its clients. Before this
phase it:

- linked everything the player links, the renderer and the audio devices included, though it
  never opens a window, a GPU or a speaker;
- had no Linux package, no health or status endpoint and no way to tell a fleet manager how it
  was, and stopped dead on `SIGTERM`;
- built each client's snapshot one after another, with records that cloned every entity's values
  for every client and looked entities up by a linear search: nothing had been tested above the
  net arena's 16 clients;
- could not record a match, and had no anti-cheat.

## Decision

### 88a: the compile-time split, measured, and done where it is cheap

Measured before cutting: `ackee_engine` names `ackee_render` 355 times in 52 files (246 in
`game.rs`, the scene loader that spawns render components onto entities and the systems that
hand them to the renderer); it reaches the `Renderer` resource 186 times and calls 144 of its
methods; `ackee_script_host` implements the graphics ABI against it (78 references in
`api_graphics.rs`), and `ackee_ragdoll` uses it too. The components a server needs (cameras,
sprites, particles, materials, meshes) are defined in `ackee_render`, several in the same files
as their GPU passes, and `ackee_asset`, `ackee_bake`, `ackee_terragen` and `ackee_gpu_jobs`
depend on wgpu themselves.

A server without the renderer therefore means moving the components and settings out of
`ackee_render` into a crate with no wgpu (as Bevy splits `bevy_render` from its components), and
putting every engine path that reaches the renderer behind a feature. That is a phase of its
own, and is not done here. What is done:

- **Audio devices are a feature.** `ackee_engine`'s `audio-devices` (default) turns on
  `ackee_audio`'s `devices` (kira's cpal backend) and the microphone (cpal). `ackee_server`
  depends on the engine without default features, so built alone (`cargo build -p
  ackee_server`, what `ackee package` ships) it links no audio library and needs no ALSA in a
  container. Sounds and voice were already silent on a server (`audio_output: false`);
  `ackee_engine::AUDIO_DEVICES` says which way a build went. Built with the whole workspace,
  Cargo unifies features and the server has them, harmlessly.
- **At run time the server never touches a GPU**, as before: no window, no `Renderer`
  resource, no device. The renderer's code is linked but unused.

The Bevy review's rejection of a renderer split stays open: it waited for a dedicated server to
be planned, and the plan is now the paragraph above.

### 88b: Linux servers and fleets

- `ackee package --server --target linux` writes the server alone: the Linux `ackee_server` (and
  the module) built for `x86_64-unknown-linux-gnu`, the pack, `server.toml` with a status
  endpoint on the next port, a `Dockerfile` (`debian:bookworm-slim`, a user of its own,
  `STOPSIGNAL SIGTERM`, a `HEALTHCHECK` through `--probe`), a systemd unit and an Agones
  `Fleet`. Windows has no Linux linker, so the server and a Rust or C++ module come built (on
  Linux or in WSL; `--server-exe`, `--server-module`, `ACKEE_SERVER_LINUX`); a graph game
  packages from anywhere. The packager checks each binary is x86-64 ELF and installs
  `libasound2` in the image only when the server links ALSA.
- **The status endpoint** (`--status`, `[server] status`): `/healthz` (alive), `/readyz` (taking
  players; 503 while starting or draining), `/status` (state, players, tick, tick time as mean,
  99th percentile and worst over ten seconds, in ms and fps) and `/metrics` (Prometheus). It is
  plain HTTP/1.1 on `std`'s `TcpListener`, one request a connection with two-second timeouts,
  on its own thread, and read-only: nothing on it changes the server.
- **Fleet hooks** (`--fleet agones`): Agones' SDK sidecar through its REST gateway on the
  loopback (`AGONES_SDK_HTTP_PORT`): `POST /ready` once listening, `POST /health` every two
  seconds, `PUT /metadata/label` with the player count when it changes, `GET /gameserver` to
  learn of allocation, `POST /shutdown` on the way out, all from a thread of their own. Other
  managers use the status endpoint.
- **Stopping**: `SIGTERM`/`SIGINT` (Linux) and Ctrl+C, Ctrl+Break, console close and shutdown
  (Windows) set a flag the loop reads between ticks: it drains (not ready; up to
  `--drain-seconds` for players to leave), then stops as after `--frames`, writing its report
  and recording.

No new crate: HTTP is a few dozen lines each way, and signals are `libc` (already in the tree)
and the `windows` crate's console API.

### 88c: replication at scale

All in `ackee_net::snapshot` and the registry, with the wire's shape changed only where it must
be (protocol 9; 10 since ABI 1.51, whose welcome also says whether the host allows cheats,
[ADR 0125](0125-abi-1-51.md)):

- **Per-field conditions** (`FieldCondition`: skip-owner, owner-only, initial-only, from new
  `FieldFlags` bits or `set_condition`). A condition changes the values a client is *shown*,
  never the message: a field it may not have keeps, for it, the type's zero or the value it
  first got, so it costs one unchanged bit and the receiver knows nothing of conditions. They
  are not in the schema hash.
- **Groups and connection filters**: `NetGroups` (a 64-group mask) on an entity and
  `set_client_groups` per client; a grouped entity goes to clients sharing a group and to its
  owner. A `ConnectionFilter` closure can refuse an entity to a client after that. A spectator
  (`set_spectator`) sees everything.
- **Dormancy**: `Dormant` stops the server reading an entity's values (they are cached at the
  epoch it slept at) and, once a client is known to hold them, its snapshots skip the entity
  without comparing. `Dormant::flush` sends the values as they are and sleeps again. A change
  the budget deferred unsettles the entity, so no client is left with values from before it
  slept.
- **Arrays element by element**: a changed array field starts with a bit, then either the whole
  value or the new length and, per element the client has, a changed bit and the element;
  whichever is shorter.
- **Packet compression**: a spawn or snapshot is sent as `wire::PACKED` (22), an LZ4 block, when
  that saves at least 8 bytes of a message of 96 or more (`net.compression`, on). The compressor
  is `lz4_flex` (in the tree for packs); the decompressor is the module's own, in safe Rust,
  checking every length and offset, because its input is the network's. Clients unwrap packed
  messages in their transport (`compress::Unpacking`), so everything above sees what the server
  built. Every connection a client makes is wrapped, in one place (`netplay::client_connection`):
  the first, and the ones it rejoins its seat or follows a host's successor over. *Fixed
  2026-11-10:* only the first was. A client that rejoined dropped every packed snapshot unread
  and acknowledged none, so the server went on sending it whole ones, packed again; it kept the
  spawns it arrived to and predicted its own character with nothing to correct it.
- **Adaptive budgets** (`net.adaptive_budget`, off): each connection's budget grows by 128 bytes
  after a snapshot that left entities waiting and shrinks by a quarter when more than six
  snapshots are unacknowledged or the transport measures more than 5% loss, between 300 bytes
  and four packets. Off by default so every existing session sends what it did.
- **The per-client pass in parallel**: `Snapshotter::build_all` builds every client's snapshot
  of a tick on the worker pool from `net.parallel_snapshots_from` clients (8). Each client's
  state is its own, so a snapshot is the same bytes whichever thread made it (tested against the
  serial pass at 64 clients). Records now share values through `Arc`s (an unchanged entity's
  shared values are kept from pass to pass, so a client that holds them is seen to by pointer),
  index entities by id, and the pass marks baseline entries by position rather than in hash
  maps.

### 88d: network replays

A server records (`netplay::start_recording`, `ackee_server --record`) what a spectator would be
sent: a recorder that is not a connection, sees every entity and acknowledges each snapshot at
once, with its acknowledgement forgotten every keyframe interval so that snapshot is whole. The
reliable messages every client is sent (spawns, despawns, owners, weather, scenes, ragdoll
commands, breaks, multicast RPCs) are recorded as they go, after a catch-up of what a client
joining then would be told. A window (`--record-window`) keeps a killcam's last seconds by
trimming before a keyframe, keeping the reliable messages it needs.

Playback (`netplay::start_replay`) makes the world a client of a `ReplayTransport`, which
welcomes it and hands over the recording as the playback clock reaches each message: the client
path a live server's messages take applies a recording's, so nothing about replays is written
twice. Seeking forward jumps to the last keyframe before the target with the reliable messages
before it; seeking back resets the client world (`resync_client_world`, as a rejoin does) and
starts from the beginning. The file format (`ACKNREP` 1) is varints and lengths, checked on
reading.

### 88e: EOS and anti-cheat behind a shim

As with Steam (ADR 0082): nothing of Epic's in the repository. `ackee_eos` is a C shim with one
export, `ackee_eos_interface(version)`, returning a table (`include/ackee_eos.h`, mirrored by
`eos::EosApi`) of sign-in, achievements, stats, presence, lobbies, the P2P relay, voice rooms and
Easy Anti-Cheat's client and server halves. `EosServices` is the `PlatformServices` backend over
it; `EosAntiCheatServer` and `EosAntiCheatClient` implement the new `anti_cheat` traits. A shim
is not built here: building one needs the EOS SDK. `eos::fake` is a table in Rust that behaves
as a shim would, for tests.

The engine carries an anti-cheat service's opaque messages over the session as
`wire::ANTI_CHEAT` (23, reliable ordered), registers clients as they join, and disconnects one
the service says to (`netplay::use_anti_cheat_server`, `use_anti_cheat_client`). Without a
service nothing is sent.

## Consequences

- **Good:** a server can be packaged for Linux, containerised, health-checked and run by Agones
  or systemd, and stopped cleanly; matches can be recorded and replayed with seeking; the
  snapshot pass scales across cores; EOS and EAC have a defined seam.
- **Protocol 9:** a session that replicates no arrays, compresses nothing and has no anti-cheat
  sends what 8 did, but 8 and 9 cannot meet. *(2026-11-07: protocol 10. The welcome carries
  `allows_cheats`, one byte after `rejoined_from`, for Phase 85c's module commands; 9 and 10
  cannot meet.)*
- **From gameplay (2026-11-07, ABI 1.51, [ADR 0125](0125-abi-1-51.md)):** the field conditions
  are `ACKEE_FIELD_REP_*` flags in both SDKs and graphs, and groups, dormancy, spectators,
  recordings, replays and the anti-cheat's newest violation are `net_*` calls. A replay started or
  stopped from a script takes effect at the end of the frame (`netplay::ReplayRequest`).
- **Bad:** the server still links the renderer (88a's main work is deferred); the Linux server
  and the container have been written but not built or run on Linux here; no EOS shim exists.

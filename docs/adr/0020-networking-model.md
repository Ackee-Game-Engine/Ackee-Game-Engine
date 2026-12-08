# ADR 0020: Networking model

- **Status:** Accepted
- **Date:** 2026-09-14

## Context
Phase 9 makes Ackee games playable over a network. The choices that shape everything else
are made here: who simulates, how time is counted, how entities are named on the wire, and
what a client is allowed to do. The transport underneath is ADR 0019; the replication schema
is ADR 0021 and RPCs are ADR 0022.

The games Ackee targets (a handful to a few dozen players, fast movement, physics that
matters) rule out lockstep, and the anti-cheat and consistency story rules out peer
authority. That leaves the well-trodden server-authoritative model with client prediction.

## Decision
- **The server is the truth.** It runs the simulation at `tick_rate` (60 Hz by default) in
  the fixed update; gameplay's `on_fixed_tick` and physics step once per tick, on the server
  and on clients alike. Clients send input, predict their own player, and show everything
  else as the server says. Snapshots go out at `snapshot_rate` (30 Hz), at most every tick.
- **Roles.** A process is `Standalone` (no networking, the default), a `DedicatedServer`
  (headless), a `ListenServer` (a server with a local player) or a `Client`. The role is a
  world resource (`NetRole`); the server roles and standalone play have authority.
- **Settings** live in `ackee.toml`'s `[net]` section (`tick_rate`, `snapshot_rate`, `port`,
  `max_clients`), parsed by `ackee_project`, validated (1 ≤ `snapshot_rate` ≤ `tick_rate` ≤
  240, 1 ≤ `max_clients` ≤ 1024), and handed to the engine as `NetConfig`, which the game
  plugin installs as a resource and uses to set the fixed step.
- **Joining.** A connection becomes a client through a handshake on the reliable ordered
  channel: the client's *hello* carries the protocol version, the replication schema hash of
  its build and the hash of the terrain it loaded (Phase 12i; see
  [ADR 0028](0028-terrain.md)); the server answers with a *welcome* (the client's id, the
  current tick, the rates) or a *refusal* (another protocol, another schema, another terrain,
  a full server, or a message that was not a hello), and drops a refused client once the
  refusal has had a quarter second to arrive. A client that says nothing for five seconds is dropped. `NetServer` and
  `NetClient` (`ackee_net::session`) do this over any transport and report `SessionEvent`s;
  after the handshake the channels belong to the layers above.
- **Identity.** Entities are named on the wire by a `NetId(u32)`. Level entities with an
  authored scene id (the editor assigns small sequential ones) derive it directly, so a
  server and its clients agree on them without a spawn message. Everything else (prefab
  children, entities spawned while playing) gets an allocated id from 2³¹ up; at load, ids
  are allocated in scene id order, which is load order, so a client that loaded the same
  scene allocates the same ones, and the server's later allocations are sent in spawn
  messages. A `NetEntityMap` resource finds entities by id; entity references travel as
  ids.
- **`Replicated`.** An entity the server sends to clients carries this component: its
  `owner` (`Server` or `Client(id)`), its `relevancy` (`Always`, `Distance(metres)` from the
  client's player, or `OwnerOnly`), a `priority` weight for the snapshot byte budget,
  whether remote copies `interpolate` between snapshots, and whether the owner `predict`s
  it. Scenes set all but the owner through a `replicated` section; it is also a reflected
  engine component, so gameplay reads and writes it by name in both languages.
- **Snapshots** (added with the snapshot milestone): every `snapshot_rate` tick the server
  sends each client a delta of the entities relevant to it (`Always`, its own `OwnerOnly`,
  and `Distance` ones within reach of its player, found through a 32 m spatial grid with
  8 m of hysteresis) against the last snapshot the client acknowledged. The baseline's
  entities are listed in its order as two bits each (unchanged, changed with per-field
  dirty flags, or gone), then new entities in full; both sides keep a ring of the last 32
  records, and a baseline older than 64 ticks means a full snapshot. A priority
  accumulator fills an 1100-byte budget (each changed entity gains its priority per
  snapshot, the highest go first, sent ones reset); deferred entities are marked unchanged
  so the delta stays consistent. Spawns and despawns of entities that were not in the
  level go on the reliable ordered channel with their tick, prefab, owner and values. On
  clients, the server's dynamic bodies become kinematic so snapshots drive them.
- **Input** (added with the input milestone): a client builds one command per tick from
  the input map's `networked` actions and axes and its view, keeps the last eight and sends
  them all in every packet on the unreliable channel; the server buffers each client's
  commands by tick and, simulating a tick, takes that tick's command or repeats the last
  (held state carries over, presses do not). Axes take 255 steps with an exact zero, a
  command repeating the one before it costs a bit, and a client predicts its own entities
  from its commands at wire precision (protocol 3, with the net arena tests). The script
  input API answers from the owning
  client's command for scripts on that client's entities, through a hook in the script host
  that knows which entity's callback is running. The client's tick counter runs ahead of
  the server's by half the round trip plus a two-tick buffer; the server's input
  acknowledgements report how far the newest command reached, and the client corrects
  small errors by running up to 5% faster or slower and large ones by a jump followed by a
  settle period. Since the net arena tests, the clock steers by the smoothed reports in
  proportion to the error and adds the measured jitter to its buffer, and a faster clock
  runs ticks sooner rather than shorter, so a client simulates exactly the server's step.
- **Prediction** (added with the prediction milestone): a client simulates the entities it
  owns that are marked `predict: Owner` ahead of the server, from its own commands, and
  records their replicated values after every tick. A snapshot's values for a predicted
  entity are compared with the record for its tick, with tolerances that absorb
  quantization. On a mismatch the client writes the server's state for that tick and
  re-simulates the ticks since, replaying the commands it sent, by running `on_fixed_tick`
  for the predicted entities only and a physics step, at most 16 ticks (further behind it
  takes the server's state as it is). The visible jump is hidden by an offset between the
  old and the corrected pose that decays over a tenth of a second, applied to the render
  transform only. Predicted bodies stay dynamic on the client; an opt-in `predict_world`
  keeps a whole physics snapshot per tick and restores it before re-simulating, which is
  exact across machines only with deterministic physics. Ownership travels to clients in
  its own reliable message, on join and on change.
- **Interpolation** (added with the interpolation milestone): every replicated entity a
  client does not predict, marked `interpolate` (the default), is shown at a render tick
  behind the client's estimate of the server's clock, not at the newest snapshot's tick.
  The delay is two snapshot intervals plus twice the smoothed distance of arriving
  snapshots from that estimate, so a jittery link is shown further back rather than made
  to stutter. Each such entity keeps its last 32 poses by tick; between two it blends
  (linear for position and scale, spherical for rotation), past the newest it carries the
  last motion on for at most 250 ms, then holds. Snapshots feed the buffers instead of the
  entity's transform; an entity that becomes predicted loses its buffer. A `Teleported`
  marker on the server sets a flag in the transform's replicated fields for one snapshot:
  clients drop the poses before it and snap, since blending through a teleport would show
  the entity crossing ground it never touched. The server also marks any replicated entity
  that moved more than `teleport_distance` (4 m, 240 m/s at 60 Hz) in one tick, so gameplay
  code in either language teleports by just moving the entity (added with the net arena
  sample). The mark stays until every client has acknowledged a snapshot carrying it, and
  clients also snap a pose too far from the last one to have been reached smoothly.
- **RPCs** (added with the RPC milestone, ADR 0022): functions flagged `server` run on the
  server when their entity's owner calls them, `client` ones on the owning client, and
  `multicast` ones on the server and the clients the entity is relevant to, each reliable or
  not; the server checks ownership and a per-client rate limit before running anything.
- **Lag compensation** (added with the lag compensation milestone): after every tick the
  server records the pose of each replicated entity with a rigid body or a character
  controller over the last 250 ms.
  Clients put the server tick they were showing (their interpolation render tick) in every
  input command and every call they make. While a client's `server` RPC runs, physics ray
  casts see those bodies at the call's tick, blended between recorded ticks and clamped to
  the history; the caller's own body, the simulation and other queries stay in the present.
  Engine code and input-driven shots use `raycast_as_seen_by` with the tick of the command
  being simulated. The message changes raised the protocol version to 2 (since then 3 with
  the input changes above, 4 with the terrain hash, ADR 0028, 8 with far sessions and
  credentials, ADRs 0092 and 0096, 9 with Phase 88's servers at scale, ADR 0109, and 10 with
  the welcome's cheats flag, ADR 0125;
  `PROTOCOL_VERSION` in
  `ackee_net::session`).

## Consequences
- **Good:** one simulation, one truth; cheating is limited to what a client's input can
  express, and every machine runs the same fixed-step gameplay code.
- **Good:** level entities cost no spawn traffic, and the same scene gives the same ids on
  every machine.
- **Cost:** clients see remote entities in the past and their own player only as predicted.
  Prediction and interpolation hide the stutter, not the delay: an interpolated entity is
  shown two snapshot intervals plus the jitter behind where the server has it.
- **Cost:** lag compensation favours the shooter: a target can be hit a moment after it
  reached cover on its own screen. The 250 ms cap bounds that; beyond it (a round trip plus
  the interpolation delay over a quarter second) shots are judged against the oldest pose
  kept, and players on such links have to lead their targets.
- **Cost:** the tick rate is global: a project that wants a faster server simulation pays for
  it on every client too.
- **Security:** a server starts at most 10 handshakes a second (bursts of 32) and drops
  connections beyond that unanswered, so a connection flood cannot hold every slot for the
  handshake timeout. Every message kind has a direction and a size limit; a client that
  sends what a correct client never sends is disconnected (ADR 0022).
- **Not yet verified:** insecure servers (`host_udp`, the dedicated server) accept any
  client that knows the protocol id; connect tokens exist but nothing hands them out yet. *Update
  2026-12-08: servers reachable from a network admit only clients with a connect token since
  Phase 69c ([ADR 0096](0096-staying-connected.md)'s amendment).*

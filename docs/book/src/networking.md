# Networking

> This chapter covers the simulation model,
> the `[net]` settings, replicated entities, snapshots, input, prediction, interpolation,
> RPCs, ragdolls, lag compensation, networking from gameplay code, joining a server, and the
> transport layer, running dedicated and listen servers, networked play in the editor and
> security. The net arena sample ([The samples](samples.md#net-arena)) puts it all together
> in both languages. What is left is in
> [the roadmap](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/ROADMAP.md).

Ackee's networking lives in the `ackee_net` crate. Gameplay code does not talk to it
directly: the engine replicates components and calls RPCs on its behalf, in both languages,
through the script API. The first two sections are what a game sees; the rest is for engine
work, tests and tools.

## The model

The **server is the truth**. It simulates the game at the project's tick rate in the fixed
update, so `on_fixed_tick` and physics step once per tick, on the server and on every client
alike. Clients send their input, predict their own player, and show everything else as the
server says, interpolated between snapshots.

A running game has a **role**, a world resource of type `NetRole`:

| Role | Simulates | Has a local player |
|---|---|---|
| `Standalone` (the default) | Yes: no networking at all | Yes |
| `DedicatedServer` | Yes, for its clients, without a window | No |
| `ListenServer` | Yes, for its clients | Yes |
| `Client` | Only its own predicted entities | Yes |

The settings live in `ackee.toml` (see [project files](reference/project-files.md)):

```toml
[net]
tick_rate = 60      # server simulation ticks per second: the fixed step
snapshot_rate = 30  # snapshots per second sent to each client, at most tick_rate
port = 7777         # the server's UDP port
max_clients = 16
rejoin_grace = 30   # seconds a dropped client's seat is kept for it to rejoin
voice_chat = false  # open players' microphones for voice chat
host_migration = false  # a listen server's clients carry the game on when its host leaves
travel_timeout = 60 # seconds a client may take to load the scene the server moves to
```

The tick rate sets the fixed step for every role, so a project that changes it changes how
often `on_fixed_tick` runs in single-player too.

## Replicated entities

An entity the server sends to clients has a `replicated` section in its scene or prefab:

```ron
(
    name: Some("Crate"),
    rigid_body: Some(()),
    replicated: Some((
        relevancy: Distance,   // Always (the default), Distance or OwnerOnly
        distance: 30.0,        // metres from a client's player, for Distance
        priority: 1.0,         // its share of the snapshot budget; 1 is normal
        interpolate: true,     // remote copies move smoothly between snapshots
        predict: None,         // or Owner: the owning client simulates it ahead
    )),
)
```

The editor's inspector adds and edits it like any other section. Scenes cannot name an
owner: an entity belongs to the server until gameplay hands it to a client. At runtime the
settings are the `Replicated` engine component, readable and writable by name from both
languages (`ctx.field(entity, "Replicated", "priority")`).

Every entity with a scene id also gets a **network id** (`NetId`), the name it goes by on the
wire. Entities with an authored scene id (the editor gives every entity one) derive it, so a
server and its clients agree without a spawn message; prefab children and entities spawned
while playing get ids the server allocates. The children of a prefab the server spawned get
ids of the client's own on a client, far above anything the server allocates, so they never
take the id of something the server sends later. The `NetEntityMap` resource finds entities by
id.

## What is replicated

A gameplay property goes on the wire when it is flagged `replicated`; `notify` names the
function called on clients when a new value arrives (see
[properties](reflection.md)):

```rust
#[property(replicated, quantize(0.0, 100.0, 7), notify = on_health)]
health: f32,
```

```cpp
ACKEE_PROPERTY(float, health, ackee::replicated, ackee::quantize(0, 100, 7),
               ackee::notify("on_health")) = 100;
```

The replicated fields of data components, and replicated resources, go the same way (see
[Data and systems](data-and-systems.md#saves-and-networking)).

The engine adds its own state for entities that have it: the `Transform` (positions to a
millimetre within 4 km of the origin, rotations as smallest-three quaternions), a rigid
body's `Velocity`, a `CharacterController`'s grounded state, an `Animator`'s clip, time,
cross-fade, speed and looping, and a `Ragdoll`'s mode.

All of it is listed in the **replication registry** (`ReplicationRegistry`, a world
resource the game plugin builds at startup): components and fields sorted by name, so every
machine numbers them the same, with a *schema hash* over the names, types and quantization.
The join handshake compares the hash, so a client built with different replicated fields is
refused rather than misreading snapshots. Values are encoded with each field's
quantization, and entity references travel as network ids.

## Snapshots

Every snapshot interval (`snapshot_rate`, 30 Hz by default) the server sends each client
the state of the entities *relevant* to it: everything with `Always` relevancy, the
client's own `OwnerOnly` entities, and `Distance` entities within their distance of the
client's player (an entity that was in reach stays in reach for another 8 m, so nothing
flickers at the edge).

A snapshot is a *delta* against the last snapshot the client acknowledged: an unchanged
entity costs two bits, a changed one only the fields that changed, and an entity that
went away costs the same two bits. Both sides keep the last 32 snapshots to delta against;
a client that has not acknowledged anything gets everything in full. When more changed
than fits in one packet (1100 bytes), a priority accumulator decides: every changed entity
gains its `priority` each snapshot, the highest go first, and the rest wait for the next
packet. Nothing is lost, only delayed.

Entities that were not in the level (spawned from a prefab while playing) are announced
on the reliable channel with their prefab, owner and every replicated value; a client
instantiates the same prefab under the server's id. Despawns travel the same way. Level
entities need none of this: both sides derive their ids from the scene.

On a client, the server's dynamic bodies become kinematic so snapshots move them instead
of the client's own physics (prediction exempts what the client simulates itself). `ackee_engine::netplay` wires all of this into the game schedule:
`start_server` and `start_client` install a session, and the `net receive`, `net tick`
and `net send` systems do the rest every frame. Tests and tools that run several worlds
in one process step them by hand with `App::into_simulation`.

## Input

A client sends the server what its player does, one **command** per tick: the input map's
networked actions (held and pressed bits) and axes (see [input](input.md)), plus the view's
yaw and pitch (the `LocalView` resource, which gameplay or the camera keeps up to date).
Every packet carries the last eight commands, so a lost packet costs nothing unless eight
in a row go missing; a command the same as the one before it (a key held) takes one bit.
Axes travel in 255 steps with zero and full deflection exact, and a client predicts its own
player from the command as the server will read it, so both simulate the same values. The server keeps each client's commands by tick and, when it
simulates a tick, uses that tick's command or repeats the last one it had (held actions
and axes carry over, presses do not).

On the server, a script's `action_down`, `action_pressed` and `axis` calls answer from the
command of the client that owns the entity the script runs on; entities the server owns
read the server's own input (a listen server's local player). On a client, scripts on
entities it does not own see no input at all; its own entities read its input.

To have its commands arrive just before the server needs them, a client runs its tick
counter ahead of the server's by half the round trip plus a two-tick buffer. The server
reports with every frame how far ahead the newest command reached, and the client corrects
its lead by their running average: a little off runs ticks up to 5% faster or slower (each
tick still simulates its full length, so the client computes what the server does); far off
(right after joining, or after a hiccup that lasts) jumps, then waits for the jumped
commands to arrive before trusting the reports again. On a jittery link the client aims to
keep a few more commands buffered.

## Prediction

Waiting for the server before your own character moves would make every game feel
laggy, so a client **predicts** the entities it owns that are marked `predict: Owner`: it
simulates them itself, from its own input, ahead of the server (by the lead its clock
keeps). Their bodies stay dynamic on the client; everything else is driven by snapshots.

Each tick the client records what it predicted. When a snapshot for that tick arrives, the
server's values are compared with the record (with tolerances that absorb quantization).
When they agree, nothing happens. When they do not (the server saw a hit, a collision or
another player the client could not know about), the client takes the server's state for
that tick and re-simulates every tick since with the commands it sent, running only the
predicted entities' `on_fixed_tick` and a physics step, up to 16 ticks. The result is the
server's truth plus the client's newest input.

The jump that would show on screen is hidden: the entity keeps being drawn where it was
and slides to the corrected place over a tenth of a second (through its render transform,
not its simulation transform). The client session's `prediction_stats` count checks,
corrections, re-simulated ticks and snaps.

A predicted rigid body that interacts with other bodies needs the whole physics world at
the tick being restored; `predict_world` on the client session keeps a physics snapshot
per tick and restores it before re-simulating. That is exact across machines only with
deterministic physics (`[physics] deterministic = true`), and costs a snapshot a tick.

## Interpolation

Snapshots arrive thirty times a second, late and unevenly, while the game draws as fast as
the screen allows. Moving a remote entity to each pose as it lands would make it stutter, so
a client keeps each one's recent poses by server tick and draws it at a **render tick** that
trails its estimate of the server's clock. The delay is two snapshot intervals plus twice the
measured jitter, so there is nearly always a newer pose to move towards.

Between two poses the entity blends: linearly for position and scale, the short way round
for rotation. Past the newest pose it carries on with the last motion it had, for at most
250 ms, then holds still until something arrives. This applies to every replicated entity
with `interpolate: true` (the default) that the client does not predict; predicted entities
are the client's own simulation, and `interpolate: false` puts an entity at the snapshot's
pose the moment it lands, which suits anything that must not lag.

A teleport is not something to slide through. When something on the server moves an entity
somewhere it could not have walked, it adds the `Teleported` marker component; the next
snapshot carries the flag in the transform, clients throw away the poses before it and snap
there, and the server clears the mark once the snapshot has gone out.

```rust
// Engine-side Rust, sending a player to the other end of the level.
world.get_mut::<Transform>(player).unwrap().translation = spawn_point;
world.insert(player, Teleported);
```

Gameplay code needs no marker for a real teleport: the server treats any replicated entity
that moves farther than `ServerSession::teleport_distance` (4 m) in one tick as teleported,
so a respawn from gameplay code snaps on every client. The mark goes out in every snapshot
until each client has acknowledged one that carried it, so a lost snapshot does not lose the
snap, and a client also snaps an entity whose next pose is further than that distance per
tick from the last. Add the marker from engine code for
shorter jumps that should not slide.

The client session's `interpolation_stats` count how many frames were interpolated,
extrapolated or held, and how many teleports arrived: interpolated should dominate, and a
lot of holding means snapshots are not keeping up.

## RPCs

Replication says what *is*; an RPC says that something *happened*. Any gameplay function can
be one: flag it `server`, `client` or `multicast`, and optionally `reliable`.

```rust
#[ackee::functions]
impl Player {
    /// The owning client asks; the server decides.
    #[function(server, reliable)]
    fn fire(&mut self, ctx: &mut Context<'_>, direction: Vec3) {
        // Validate: an owner asking to fire is not proof it can.
    }

    /// Only this player's client hears it.
    #[function(client, reliable)]
    fn hit(&mut self, damage: i32) {}

    /// The server and everyone who can see the player.
    #[function(multicast)]
    fn taunt(&mut self) {}
}
```

```cpp
ACKEE_FUNCTIONS(
    ACKEE_RPC(fire, ackee::server, ackee::reliable, ackee::params("direction")),
    ACKEE_RPC(hit, ackee::client, ackee::reliable, ackee::params("damage")),
    ACKEE_RPC(taunt, ackee::multicast))
```

In Rust, `#[function(rpc = server)]` means the same as `#[function(server)]`. `ACKEE_RPC` is
`ACKEE_FUNCTION` that refuses to compile without a kind.

Call a component's own RPC through the wrapper the SDK makes for it:

```rust
// Rust: every RPC gets an `rpc_<name>` method.
self.rpc_fire(ctx, aim);
```

```cpp
// C++: `rpc` finds the function by its member pointer.
rpc(&Player::fire, aim);
```

When the call runs on this machine as well (a listen server firing, or any call in
single-player play), the wrapper runs the function right there. Another component's RPC is
called by name with `ctx.net_call_rpc(entity, "Player", "fire", &[Value::Vec3(aim)])` or
`net_call_rpc(entity, "Player", "fire", aim)`; plain `call_function` routes RPCs the same way.

Where it runs depends on its flag and on who calls it:

| Flag | Called on a client | Called on the server |
|------|--------------------|----------------------|
| `server` | Sent to the server, if this client owns the entity; refused otherwise | Runs there |
| `client` | Refused | Sent to the client that owns the entity (runs on the server for its own entities) |
| `multicast` | Refused | Runs there, and is sent to every client the entity is relevant to |

Without a session (single-player play) every call simply runs where it is made, so the
same code works alone and online. A call that runs on another machine returns no result where it was made; answer with another RPC or
with replicated state. Calling the method directly on the object (`self.fire(...)`) is
always local.

`reliable` calls arrive once and in order, after the spawn of any entity they name; the
others are cheaper and may be lost, which suits things that are soon out of date. Entity
arguments arrive as the receiver's own entities.

The server trusts nothing a client sends. It runs a client's call only if it is a `server`
RPC on an entity that client owns, and only within a rate limit (20 calls a second, bursts
of 40; `ServerSession::rpc_limit` changes it for clients that join afterwards). Everything
else is dropped, counted in the session's `rpc_stats`, and costs the client strike points
(see [Security](#security)). A client likewise runs only
`client` and `multicast` calls. Builds with different RPCs refuse to connect, like builds
with different replicated fields.

Multicasts go to clients that could see the entity in their last snapshot. A client that
walks into range a moment later has missed it, so anything a latecomer must see belongs in
replicated state.

## Networking from gameplay code

Both SDKs can ask what this machine is and who controls what:

| Rust | C++ | Answers |
|---|---|---|
| `ctx.net_mode()` | `net_mode()` | `Standalone`, `DedicatedServer`, `ListenServer` or `Client` |
| `ctx.net_is_server()` | `net_is_server()` | A dedicated or listen server |
| `ctx.net_has_authority(e)` | `net_has_authority(e)` | This machine decides the entity's state (servers and single-player) |
| `ctx.net_is_locally_controlled(e)` | `net_is_locally_controlled(e)` | This machine's player drives it: a client's own entities, or on a listen server and in single-player the ones no client owns |
| `ctx.net_owner(e)` | `net_owner(e)` | `NetOwner::Server`, `NetOwner::Client(id)`, or nothing if not replicated (C++: an id, `ackee::net_server`, or nothing) |
| `ctx.net_local_client()` | `net_local_client()` | This client's id once it has joined |

The server hands entities to players and spawns networked ones:

```rust
fn on_client_connected(&mut self, ctx: &mut Context<'_>, client: u32) {
    // A pawn for the new player, owned by it: it predicts the pawn and its input drives it.
    ctx.net_spawn("prefabs/pawn.ron", Vec3::new(0.0, 1.0, 0.0), NetOwner::Client(client));
}

fn on_client_disconnected(&mut self, ctx: &mut Context<'_>, client: u32) {
    // Give its entities back to the server, or despawn them.
}
```

`net_set_owner(entity, owner)` hands over an existing replicated entity. Both calls are the
server's to make: on a client they fail. The spawned prefab must have a `replicated` section;
it is instantiated at the end of the frame, and clients get it like any other spawn.

A property marked `notify` names a function a client runs when the server changes the value,
and then the component's `on_rep_notify` callback runs with the property's name. Neither
runs on the server, and neither runs again until the value changes again. On the client that
predicts the entity, they run when the server's value differs from what the client predicted
(a respawn the client could not foresee), not for changes the prediction already made.

```rust
#[property(replicated, notify = on_health)]
health: i32,
```

```cpp
ACKEE_PROPERTY(std::int32_t, health, ackee::replicated, ackee::notify("on_health")) = 100;
```

## Changing scenes

When a server changes its scene, its clients go with it
([ADR 0157](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0157-scene-travel.md)).
Gameplay on the server calls `scene_change("maps/fulda.level.ron")` (or `scene_load`,
`scene_reload`) as it would alone, and each client:

1. is told the scene's path, and loads it as a scene change of its own: the scene it is in runs
   on and draws its loading screen with `scene_change_progress`;
2. stands in the new scene, passes the [terrain check](#the-terrain-check) for it and tells the
   server;
3. is sent what a client that has just joined is sent, and `on_client_connected` is called on the
   *new* scene's scripts with the same client id it had before.

So the code that gives a joining player a pawn gives every player one in the next map:

```rust
fn on_client_connected(&mut self, ctx: &mut Context<'_>, client: u32) {
    ctx.net_spawn("prefabs/tank.ron", self.next_spawn(), NetOwner::Client(client));
}
```

The server doesn't wait for anyone: it runs on in the new scene, and clients arrive as their disks
let them. One that isn't there within `[net] travel_timeout` seconds (60) is disconnected. What the
old scene held is gone everywhere: no entity, owner or id of it is met again in the new one. A
scene changed to itself is a round that starts over, reloaded on every machine.

A client that joins goes to the scene the server is in, whichever one it was started in
(`--connect`, `join_udp`). It loads only a scene its own assets or pack have, by a plain path down
from the asset directory. If it can't (no such scene, one that doesn't load, other terrain), the
session ends and `net_refusal` says why. While a client is in a game, its own `scene_load`,
`scene_reload` and `scene_change` are refused: the server decides.

## Joining and hosting from a menu

A game joins a server, hosts and leaves without starting again (scripting API 1.57,
[ADR 0158](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0158-joining-from-gameplay.md)).
Each is done at the end of the frame; graphs have the same calls under **Networking**.

| Rust | C++ | |
|---|---|---|
| `ctx.net_connect(address, token)` | `net_connect(address, token)` | Joins `host`, `host:port` or `[ipv6]:port` (`[net] port` where none is named), with a connect token or `None`. False for what is no address or token |
| `ctx.net_disconnect()` | `net_disconnect()` | Leaves the server, or stops hosting |
| `ctx.net_listen(port, open)` | `net_listen(port, open)` | Hosts the scene this machine is in (port 0: the project's) and plays in it |
| `ctx.net_issue_token(subject, seconds)` | `net_issue_token(subject, seconds)` | On a host: a connect token to send one player, good for one connection |
| `ctx.net_state()` | `net_state()` | `Offline`, `Connecting`, `Travelling`, `Joined`, `Reconnecting` or `Hosting` |
| `ctx.net_refusal()` | `net_refusal()` | Why the last connection did not start, or ended |

```rust
fn on_update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
    if self.join_pressed && !ctx.net_connect(&self.address, None) {
        self.message.set("That is not an address");
    }
    match ctx.net_state() {
        NetState::Connecting => self.message.set("Connecting..."),
        // The menu runs on while the server's scene loads.
        NetState::Travelling => self.bar = ctx.scene_change_progress().unwrap_or(1.0),
        NetState::Offline => self.message.set(&ctx.net_refusal().unwrap_or_default()),
        _ => {}
    }
}
```

Whatever scene a client is in, it is taken to the server's ([Changing scenes](#changing-scenes)).
When the session is over, whoever ended it, the machine is on its own again (`Standalone`) in the
world as it is, and the game loads its menu. To leave and load it in one go:
`ctx.net_disconnect(); ctx.scene_change("menu.level.ron");`. A player whose line drops is
`Reconnecting` first, for the rejoin grace.

`net_listen` takes [connect tokens](#who-may-join) as `--listen` does. Pass `open: true` to let in
anyone who can reach the port, which is `--insecure` said in code: for friends on one network, and
the log warns. The choice is for that server alone.

## Weather

[Weather and time of day](weather.md) is the chapter on the state itself; this is what happens to
it over a link.

The server owns the weather. A `WEATHER` message on the reliable ordered channel carries the
whole state — the clock, the place, the precipitation kind, every field's transition (where it
is, where it started, where it is going and how far through the walk it is), the preset in force
by name, and the bolts scheduled since the last message. It goes out:

- **at every transition**, meaning whenever gameplay asked the weather for something different:
  a target set, a preset applied, the clock moved;
- **once a second** otherwise, as the recovery mechanism for a message that went missing;
- **immediately to a client that has just been welcomed**, so one joining mid-storm is in the
  storm on its first frame rather than a second later.

Between messages a client advances the same simulation the server does. That is why so little
has to be sent: the clock is arithmetic, the transitions are arithmetic and the gust is a hash
of the scene's seed and the tick, so every machine works out the same numbers for itself. What
cannot be worked out is what gameplay *decided*, and that is all the message is.

The whole state rather than a delta, because the weather is not acknowledged per client: with
no baseline to diff against, a delta that went missing would leave a client wrong until the next
decision, which could be minutes. Every message is a complete correction instead.

**Lightning.** A bolt is the one part of the simulation that is drawn rather than derived, so a
client draws none of its own: the server's bolts travel in the message with the seed their shape,
branches and flash are grown from, and every machine builds the same bolt without any geometry
going over the wire. A bolt carries the tick it was scheduled on, and on a lossy link a message
routinely arrives after the client has simulated that tick. It is **fired late rather than
dropped** — a flash a sixth of a second after the server's is a flash both players saw, and the
alternative is a bolt on one machine and none on the other. The tick travelling with it keeps
the thunder's delay and the report honest about when it was decided.

**From gameplay.** `weather_set`, `weather_set_preset` and `time_of_day_set` (ABI 1.15, both
SDKs, and the matching `native.*` graph nodes) work on the server and in a standalone game. On a
client they answer `false` and warn: a client that set its own weather would be corrected by the
next message a second later, which looks like a bug rather than like a rule. A client that wants
the weather changed asks the server with an [RPC](#rpcs). Reading — `weather_get`,
`time_of_day_get`, `sun_direction`, the weather events — is the same on every machine.

**Not part of the handshake.** The join handshake refuses a client whose terrain hash differs,
because the two would be walking on different ground. Weather is deliberately in no hash: a
client that loaded the scene an hour after the server did has an hour-old weather, and the right
answer is to send it the current one, not to refuse it. Convergence, not agreement up front.

## Felled trees

The [painted trees](terrain.md#felling-trees) a server fells fall on every client, over the
reliable ordered channel (`TREES`, two or three bytes a tree), and a client that joins is sent all
that are down. They are not part of the terrain check: the tiles never change.

## Ragdolls

Ragdolls on replicated entities replicate their mode and are either cosmetic (clients repeat
the server's hits and mode changes and pull their root bone toward the server's) or
replicated (clients show the server's pose, ten times a second). See
[Ragdolls](ragdolls.md#networking).

## Lag compensation

A player aims at what their screen shows, and their screen shows other entities a little in
the past. By the time a shot reaches the server, the target has moved on. Judged against
the present, a shot that looked perfect would miss.

So the server keeps where every replicated entity with a rigid body or a character controller
was over the last quarter second, and every command and call a client sends says which moment it was
looking at. While a client's `server` RPC runs, ray casts see those bodies where they were
at that moment. Hitscan needs nothing special:

```rust
#[function(server, reliable)]
fn fire(&mut self, ctx: &mut Context<'_>, direction: Vec3) {
    let me = ctx.entity();
    let Some(eye) = ctx.transform_of(me) else { return };
    // Sees other players where this client saw them; `me` stays where it is.
    if let Some(hit) = ctx.raycast(eye.translation, direction, 200.0, Some(me)) {
        // Still validate: is the weapon ready, is the direction plausible?
    }
}
```

A body's colliders are its hitboxes, so a character with a capsule is hit as a capsule.
Only ray casts are rewound; the simulation, overlaps and shape casts stay in the present,
and so does the calling entity's own body. Shots fired from `on_fixed_tick` on input rather
than through an RPC can be judged the same way from engine code with
`netplay::raycast_as_seen_by`, using the view the client put in its command for that tick.

The quarter second is a cap. The rewind is roughly the round trip plus the interpolation
delay, so on a link where that is longer, shots are judged against the oldest pose kept
and the player has to lead their target a little. The server's `lag_stats` count how many
shots were rewound, how many hit the cap, and how far back the last one went. Ragdoll
bones are not rewound yet.

## Running a networked game

From a project, `ackee run` starts a game in any role:

```bash
ackee run my_game --server                        # a dedicated server, no window
ackee run my_game --listen 0.0.0.0:7777           # host and play
ackee run my_game --connect 192.168.1.20:7777     # join
```

The dedicated server (`ackee_server`) runs the scene headless at the `[net]` tick rate in real
time, prints who joins and leaves, and runs until it is stopped. `ackee package --server` ships
it next to the game, with a `server.toml` that listens on the project's port (see
[Cooking and packaging](packaging.md)); players join with `my_game --connect host:port`.

The handshake admits only builds of the same game (the same replication, input and RPC
schemas), and a server reachable from a network takes only clients with a connect token (see
[Who may join](#who-may-join)).

From engine code the same two calls do it, after the level has loaded:

```rust
use ackee_engine::netplay::{host_udp, join_udp};

let address = host_udp(world, "0.0.0.0:7777".parse()?, NetRole::DedicatedServer)?;
let client_id = join_udp(world, "192.168.1.20:7777".parse()?)?;
```

## Dedicated servers in production

*(Phase 88, [ADR 0109](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0109-dedicated-servers-and-scale.md).)*

```bash
ackee_server --config server.toml --status 0.0.0.0:7778 --fleet agones --drain-seconds 30
ackee package my_game --server --target linux --server-exe linux/ackee_server
```

- **Status**: `--status` (or `[server] status` in `server.toml`) serves `/healthz` (the process
  is alive), `/readyz` (it takes players: 503 while starting and draining), `/status` (state,
  players, tick and the tick's mean, 99th-percentile and worst time over ten seconds, in ms and
  fps, as JSON) and `/metrics` (the same for Prometheus). It only reads; keep it off the public
  internet. `ackee_server --probe 127.0.0.1:7778` asks `/healthz` and exits 0 or 1: a
  container's health check without `curl`.
- **Fleets**: `--fleet agones` tells Agones' sidecar (`AGONES_SDK_HTTP_PORT`) when the server is
  ready, that it is healthy every two seconds, its player count (a `players` label) and its
  shutdown, and learns when it has been allocated (shown as `allocated` in `/status`).
- **Stopping**: `SIGTERM` and `SIGINT` (and Ctrl+C or closing the console on Windows) drain the
  server: it stops being ready, waits up to `--drain-seconds` for its players to leave, and then
  stops as it does after `--frames`, writing its report and recording.
- **Linux**: `ackee package --server --target linux` writes `dist/<name>_server_linux/`: the
  server, the module, the pack, `server.toml` (the status endpoint on the port after the game's),
  a `Dockerfile`, a systemd unit and `agones/fleet.yaml`, with a README. Windows cannot link for
  Linux, so the server (`--server-exe`) and a Rust or C++ module (`--server-module`) are built on
  Linux or in WSL first; a graph game packages from anywhere.
- **No audio devices**: built on its own, `ackee_server` leaves out the engine's
  `audio-devices` feature, so it links no audio library (no ALSA in the image).
  `ackee_engine::AUDIO_DEVICES` says which way a build went. It still links the renderer, and
  never opens a GPU.

### Replication at scale

| What | How | Default |
|---|---|---|
| Who gets a field | `#[property(replicated)]` fields flagged skip-owner, owner-only or initial-only (`FieldFlags::REP_*`, `ReplicationRegistry::set_condition`) | everyone |
| Who gets an entity | `NetGroups` on it and `ServerSession::set_client_groups`; `set_connection_filter`; `set_spectator` | its relevancy |
| Sleeping | `Dormant` on an entity: not read or compared until it wakes or `flush`es | awake |
| Arrays | a changed array goes element by element when that is shorter | always |
| Compression | `net.compression`: spawns and snapshots as LZ4 when that saves bytes | on |
| Budgets | `net.adaptive_budget`: each connection's budget grows while entities wait, shrinks when it falls behind | off (1,100 bytes) |
| Threads | `net.parallel_snapshots_from`: clients from which the snapshot pass uses the worker pool | 8 |

A condition never changes a message's shape: a client that may not have a field keeps the
type's zero (or what it first got), so the client needs to know nothing about it. The session
protocol is 11 (10 added whether the host allows cheats to the welcome, 11 clients that follow
the server's scene).

From gameplay (ABI 1.51) a field takes a condition beside `replicated`:
`#[property(replicated, owner_only)]` (or `skip_owner`, `initial_only`) in Rust,
`ackee::owner_only` (and `ackee::skip_owner`, `ackee::initial_only`) in C++'s field list, and
`flags: [replicated, owner_only]` on a graph variable; one condition a field. On the server,
`ctx.net_set_groups(entity, groups)` and `ctx.net_set_client_groups(client, groups)` (bit masks;
an entity reaches the clients sharing a bit), `ctx.net_set_dormant(entity, true)` and
`ctx.net_flush_dormancy(entity)`, and `ctx.net_set_spectator(client, true)`, with the same names
in C++ and nodes under Networking|Groups, Networking|Dormancy and Networking. They answer false
for an entity that is not replicated or a client that has not joined. A connection filter is
still Rust engine code only.

### Recording and replays

```rust
use ackee_engine::netplay::{self, RecordSettings};

// On the server: the last ten seconds, for a killcam.
netplay::start_recording(world, RecordSettings { window: Some(600), ..Default::default() }, "level.ron")?;
let bytes = netplay::recording(world).unwrap().encode();

// On a client world with the same level loaded:
netplay::start_replay(world, ackee_engine::net::replay::NetRecording::decode(&bytes)?)?;
netplay::replay_seek(world, tick)?;            // back or forward
world.resource_mut::<netplay::NetReplay>().unwrap().speed = 0.5;
```

A recording is what a spectator would be sent: whole snapshots every keyframe interval (two
seconds by default) and deltas between them, with every reliable message the clients got.
Playing it makes the world a client of the recording, so a replay looks exactly as the match
did to a client that saw everything. `ackee_server --record match.acknrep [--record-window 10]`
records from the command line.

Gameplay records and plays them too (ABI 1.51): `ctx.net_record_start(keyframe_ticks,
window_ticks)` on the server (0 for the default keyframes and for keeping everything), `ctx.net_record_save("killcams/last.acknrep")`
under the save directory (a recording with a window saves a copy and goes on recording; one
without stops), and on a client world `ctx.net_replay_start(path)`, `net_replay_seek(tick)`,
`net_replay_set_speed(speed)` (0 pauses), `net_replay_stop()` and `net_replay_state()` (the
tick, the first and last, the keyframes and whether it has finished). A replay starts and stops
at the end of the frame, so its state answers from the next one; the call checks the file and its
protocol at once. C++ has the same names and graphs have them under Networking|Replays. The
player has no `--net-replay <file>` yet.

### Anti-cheat and EOS

`netplay::use_anti_cheat_server` and `use_anti_cheat_client` give a session an anti-cheat
service (`ackee_platform_services::anti_cheat`); the engine carries its messages over the
session and disconnects the client the service says to. Easy Anti-Cheat comes through the EOS
shim (`ackee_eos`, built against Epic's SDK by whoever ships with it, to the table in
`crates/ackee_platform_services/include/ackee_eos.h`), which also gives `EosServices`: sign-in,
achievements, stats, presence, lobbies, the P2P relay and voice rooms, as a `PlatformServices`
backend. No shim is built in this repository; `eos::fake` stands in for one in tests.
Gameplay reads the newest violation the service reported with `ctx.net_anti_cheat_violation()`
(C++ the same, the node **Anti Cheat Violation** under Networking; ABI 1.51). A game cannot yet
choose EOS in `game.toml` as it chooses Steam.

## Playing in the editor

The editor plays networked scenes without starting anything else: in the **Network** panel,
choose a listen or dedicated server with up to four clients and the network conditions, and
press Play. The server and every client run in the editor's process, each client in its own
view with its own keyboard focus and stats. See
[The editor](editor.md#playing-a-networked-game).

## Testing a networked game

Tests run a server and clients in one process over the loopback transport, with network
conditions on each link. To give a client the same input on every run, replay a recording by
tick: `world.insert_resource(TickInputReplay::new(recording))` on the client world, where each
event's `frame` names the command tick it goes into. Over a clean link and a bad one, the
server then simulates the same commands in the same ticks, and the runs can be compared.
`ClientSession::replicated_values(id)` is what a client holds from the newest snapshot. The
engine's `net_loopback.rs`, `net_arena_parity.rs` and `net_bandwidth.rs` tests do this with
the net arena sample's bots.

## Joining a server

`ackee_net::session` turns a transport connection into a client of the game. A `NetClient`
sends a hello as soon as its transport connects, naming the protocol version, the
replication schema hash of its build and the hash of the terrain it loaded (or saying that it
follows the server's scene, whose terrain is checked [once it has loaded
it](#changing-scenes)). The `NetServer`
answers with a welcome (the client's id, the current tick, the rates) or a refusal: another
protocol, another schema, another terrain, a full server, or a first message that was not a
hello. A client that says nothing for five seconds is dropped. Both sides report
`SessionEvent`s: `Joined`, `Left` and `Refused`. Gameplay on a refused client reads why with
`ctx.net_refusal()` (`Option<String>`, the refusal as text, until the next connection starts;
C++ `net_refusal`, the node **Net Refusal** under Networking; ABI 1.51).

```rust
use std::time::Duration;
use ackee_net::{LoopbackHub, NetClient, NetConfig, NetServer, PeerId, SessionEvent};

let hub = LoopbackHub::new();
let schema_hash = 0x1234; // from the replication registry (`ReplicationRegistry::schema_hash`)
let mut server = NetServer::new(hub.server().unwrap(), NetConfig::default(), schema_hash);
let mut client = NetClient::new(hub.client(), schema_hash);
for _ in 0..3 {
    // Every frame: update at the start, flush at the end.
    server.update(Duration::from_millis(16));
    client.update(Duration::from_millis(16));
    server.flush();
    client.flush();
}
assert_eq!(server.poll_event(), Some(SessionEvent::Joined(client.client_id().unwrap())));
assert_eq!(client.poll_event(), Some(SessionEvent::Joined(PeerId::SERVER)));
```

The server counts simulation ticks (`advance_tick`, once per fixed step); a welcome tells
the client where the clock stands.

### The terrain check

Ground the two machines disagree about would drop players through it or hold them above it,
and no snapshot corrects that: the terrain is not replicated, each machine walks on the tiles
it loaded. So the hello carries a terrain hash as well, and a mismatch is
`Refusal::Terrain { server, client }` ("terrain 186d537eebd5e956 (the server has
ad6ff18ca13074ee)" in the log).

`start_server` and `start_client` fill it in with `terrain_streaming::terrain_hash(world)`:
every `Terrain` entity's manifest hash — the tile grid, the layers and every tile's heights,
splat maps, holes, density and trees — together with the `world_size`, `height_scale`, `layer`
and `friction` its level gives it, folded in sorted order. So an edited tile, a stale download,
a terrain moved or scaled in the scene, and a missing terrain are all refused, while the same
terrain installed in another directory is not: the path is not part of the hash. Neither are
`load_radius` and `tile_budget`, which only decide how much each machine keeps in memory. A
level without terrain hashes to 0, which is what `NetServer::new` and `NetClient::new` start
with; `with_terrain_hash` sets it by hand.

```rust
use ackee_net::{NetClient, NetConfig, NetServer};
# let hub = ackee_net::LoopbackHub::new();
# let schema_hash = 0x1234;
let terrain_hash = 0xad6f_f18c_a130_74ee; // ackee_engine::terrain_streaming::terrain_hash
let server = NetServer::new(hub.server().unwrap(), NetConfig::default(), schema_hash)
    .with_terrain_hash(terrain_hash);
let client = NetClient::new(hub.client(), schema_hash).with_terrain_hash(terrain_hash);
assert_eq!(server.terrain_hash(), client.terrain_hash());
```

A server starts at most ten handshakes a second, in bursts of up to 32
(`NetServer::set_handshake_limit` changes that). Connections beyond it are dropped straight
away and reported as `Refused` with `Refusal::Busy`.

### Who may join

A server others can reach from a network admits only clients whose hello carries a **connect
token** (Phase 69c, `ackee_net::auth`): a short statement signed with HMAC-SHA-256 -- this
player (`subject`) may join this server (`audience`) until this time -- with a nonce, so each
token admits one connection. Tokens come from one of two places:

- **A backend** -- a matchmaker or a game's own service -- holding a key the server shares.
  `ackee token new-key backend.key` makes one; the backend signs a token per player (or
  `ackee token issue --key backend.key --subject 42 --audience <server's>` does, for testing);
  the server takes them with `--token-key backend.key`; the player joins with `--token <token>`.
- **The host, for a store's auth ticket.** A client without a token sends its Steam session
  ticket in its hello instead. The host has Steam check it, and only once Steam vouches for it
  signs a token with its own key and sends it back; the client says hello again with it.

A client with nothing is refused (`Refusal::Unauthenticated`), as is a token that is forged,
altered, for another server, expired or already used (`Refusal::Token(why)`), and a ticket the
store turns down (`Refusal::Ticket`). A client taking its own seat back (rejoining, or after a
host migration) is admitted by its rejoin token, which only an admitted client was given.

| Where | Who may join |
|---|---|
| `ackee_server`, the player's `--listen` (`host_udp`) | tokens; `--insecure` lets anyone in |
| A lobby's host over the store's relay | tokens, for tickets Steam checks; a store that checks none (the stand-in in tests) is open, since its relay reaches only the lobby |
| A host migration's successor | as the host it succeeds |
| `start_server` over the loopback, play in the editor | anyone: nothing outside the process reaches it |

`--insecure` is for development on a LAN, and the log says so every time such a server starts (as it does for
one gameplay [hosts open](#joining-and-hosting-from-a-menu)):

```text
WARN ackee_engine::netplay::security: insecure: anyone who can reach this server may join (--insecure is for development on a LAN; ...) server="UDP 0.0.0.0:7777"
```

```sh
ackee token new-key backend.key
ackee_server --module game.dll --scene level.ron --listen 0.0.0.0:7777 --token-key backend.key --audience ac0069
ackee token issue --key backend.key --subject 42 --audience ac0069      # prints ackt1_...
ackee_player --module game.dll --scene level.ron --connect server:7777 --token ackt1_...
```

In code, `NetServer::with_admission(Admission::Tokens(gate))` and
`NetClient::with_credential(credential)`; in the engine, the `NetSecurity` and `NetCredential`
world resources, and `netplay::issue_token` for a host that hands a player a token over another
channel. The tokens decide who joins and nothing after: the net arena plays the same, value for
value, with and without them (`connect_tokens_change_nothing_the_match_does`).

The UDP traffic itself is not encrypted on this path: renet2's netcode transport runs in its
insecure mode, and its own encrypted connect tokens would need a backend to issue netcode tokens
as well, which is a later step.

## Staying connected

### Rejoining

A client whose connection drops gets its place back. The server keeps a client's *seat* when
its link times out: its entities, what it owns, its score. It holds the seat for
`[net] rejoin_grace` seconds (30 by default) and counts it against `max_clients`, so a stranger
cannot take it. The welcome gave the client a rejoin ticket: its id and a token the server
made from a key drawn from the operating system's random source, so no token says anything
about another. A client started with `start_client_rejoining` connects again every second with
that ticket until
it is back in or the grace has passed. Back in, it has a new id. The server hands everything
the old id owned to the new one (`SessionEvent::Rejoined { old, new }`) and sends the world
again as it does for a new client. The client drops what it held and rebuilds from that, and
its predicted input resumes.

```rust,ignore
let again = hub.clone();
start_client_rejoining(
    world,
    hub.client(),
    Box::new(move || Ok(Box::new(again.client()) as Box<dyn Transport>)),
)?;
```

A client that left on purpose, or that the server dropped for misbehaving, loses its seat.
Only a link that went quiet keeps one. The ticket's token is never stored on the server, only
its hash (SHA-256), and a ticket with another client's id or a wrong token is a new client.
The voice mutes a player made, and others made of them, stay with them under the new id.

### Host migration

A listen server's host can leave without ending the game. The host tells its clients who is
playing: each client's id, the hash of its token and where the host's transport reaches it
(its relay id over a relay). Each client already holds the host's last acknowledged full
state: the newest snapshot it applied and acknowledged. When the host leaves, the client with
the lowest id (a rule every client knows) becomes the host from that state, putting every
replicated entity back to it first (what it predicted ahead, or showed behind, is let go):

- The old host's entities are handed to a stand-in client, `netplay::OLD_HOST`. Gameplay hears
  that client leave through `on_client_disconnected`, as it would any player, and whatever
  gameplay leaves behind is the new host's.
- What the new host played as a client is now the server's, so its character goes on taking
  its local input.
- Every other client's seat is kept for it, matched by the token hash.

The other clients reconnect to the new host with the tickets the old host gave them and take
their characters back. `JoinSuccessor` is given the new host's id and its address from the
plan (`Successor`), so a client can find it without asking the lobby; this example asks the
lobby instead.

```rust,ignore
let migration = HostMigration::new(
    // Become the host: open a relay server and tell the lobby.
    Box::new(move || {
        let server = RelayServer::new(relay.endpoint());
        lobby.set_host(server.relay_id());
        Ok(Box::new(server) as Box<dyn Transport>)
    }),
    // Join whoever took over, by the lobby's word.
    Box::new(move |_successor| {
        let host = lobby.host().ok_or("no host yet")?;
        Ok(Box::new(RelayClient::new(relay.endpoint(), host)) as Box<dyn Transport>)
    }),
);
start_client_migrating(world, transport, rejoin_same_host, migration)?;
```

A client migrates only when the host's transport says the host left (`DisconnectReason::Remote`):
the host quit, or the relay saw it go. A host that only went quiet is rejoined as above. A
client cannot tell a crashed host from its own cut line, and two clients both deciding to host
would split the game. What only the old host knew is lost: values that are not replicated
start again from what the new host's machine had. A client the old host dropped also sees the
host go; if it has the lowest id it hosts a game nobody joins.

#### Over the store's relay

A game that joins a lobby's host with `net_join_relay` (`platform_services::join_over_relay`)
needs none of the above: the project's settings choose. With `[net] rejoin_grace = 0` the
client does not reconnect; otherwise it reconnects to the same host; and with
`host_migration = true` it migrates as well. The successor serves on its own relay id, which
the old host's plan gave everyone, and writes it into the lobby where the store lets it (Steam
lets only the lobby's owner, whom Steam picks), so players who join later find it. Migration is
off unless a game asks, because its gameplay must cope with a new host.

Gameplay hears a migration: the new host gets `BecameHost`, the others `HostLeft { successor }`
and then `Rejoined` from the id they had under the old host. Voice mutes follow the players:
a mute of the old host's successor is a mute of the new host, and the others' mutes are kept
under their new ids.

#### Switching it from gameplay

`net_set_host_migration(on)` (ABI 1.49) switches `[net] host_migration` at run time: for the
relay sessions joined from then on, and for a running relay client session that can come back
(joined with a rejoin grace). It answers whether a running session took it; the setting is kept
either way, and `net_host_migration()` reads it.

### Voice chat

Players talk in networked play. Each machine's microphone is encoded with Opus at 48 kHz
mono, 20 ms a packet, and sent to the server on the unreliable channel. The server forwards
each packet to the players who should hear it: never back to the speaker, not to a player who
muted them, and with a range set (`VoiceChat::range`, or `voice_set_range` from gameplay) only
to players within it. Each listener decodes through a jitter buffer that hides a lost packet
with Opus's forward error correction or concealment, and plays the voice on the `voice` bus.
With a range set, the voice comes from where the speaker's character stands, through the same
mix positional sounds use. A listen server's own player speaks and hears as client 0.

The microphone opens only when the project asks (`[net] voice_chat = true`); others' voices
are played either way. `ACKEE_NO_MICROPHONE` keeps it closed regardless. A game can feed its
own samples instead (`VoiceChat::feed`). Voices are not part of the simulation, so they are off
in standalone play and while a replay plays, and nothing of them is in a report.

| | Rust | C++ |
|---|---|---|
| When the microphone sends | `voice_set_mode(TalkMode::PushToTalk)` | `voice_set_mode(ackee::TalkMode::PushToTalk)` |
| Push-to-talk held | `voice_set_push_to_talk(true)` | `voice_set_push_to_talk(true)` |
| Mute this machine | `voice_set_muted(true)` | `voice_set_muted(true)` |
| Mute another player here | `voice_mute_player(client, true)` | `voice_mute_player(client, true)` |
| A player's volume, 0 to 2 | `voice_set_volume(client, 1.5)` | `voice_set_volume(client, 1.5f)` |
| Proximity voice | `voice_set_range(Some(20.0))` | `voice_set_range(20.0f)` |
| Who is talking | `voice_talking(client)` | `voice_talking(client)` |
| Is this machine sending | `voice_sending()` | `voice_sending()` |

Muting a player tells the server, so their voice stops being sent, not only played.

### What happened to the connections

`connection_events()` lists what happened this frame:

- On a server: `Away(client)` when a client drops and its seat is kept, and
  `Rejoined { old, new }` when it comes back.
- On a client: `Lost` when the server is lost, `Rejoined` when it is back,
  `HostLeft { successor }` when a listen server's host leaves, and `BecameHost` when this
  machine took over.

`net_reconnecting()` says whether a client is on its way back. Graphs read
`net_reconnecting` each frame. The engine side is the `ConnectionEvents` resource.

## Security

A server treats everything a client sends as hostile. Every message kind has a direction
and a size limit (`ackee_net::wire::max_from_client` and `max_from_server`): clients send
hellos, acknowledgements, input, RPCs, voice, voice mutes and an anti-cheat service's messages,
and nothing else, and none of them bigger than a correct client would. When a client sends something a correct client never sends, the
server gives it strike points:

| Offense | Points |
|---------|--------|
| A message over its kind's size limit | 20 |
| A kind or channel clients do not use, or a message that does not decode | 10 |
| An RPC it may not call (not a `server` RPC, or not its entity) | 1 |
| An RPC over the rate limit | 0.25 |

Points drain at ten a second. A client with more than `ServerSession::strike_limit` (50) is
disconnected, and `SessionStats::kicked` counts it. A correct client never gets near: an
occasional refused call happens when an entity despawns just as a player uses it, and a
burst of calls over the rate limit costs little, but a sustained flood ends the connection.
Engine code can add its own offenses to the same count with `ServerSession::strike`.
A client drops messages from the server that break the limits too.

Every decoder those bytes reach (handshake, connect tokens, snapshots, acknowledgements, input,
spawns, despawns, ownership, RPCs) is fuzzed. `crates/ackee_net/tests/fuzz.rs` runs a mutation
fuzzer on all of them with every test run, the nightly build fuzzes each for ten minutes on
nights when `main` has moved, and `scripts/fuzz.sh` does so by hand:

```sh
scripts/fuzz.sh            # ten minutes per target (the decoders, then the graph loader and compiler)
scripts/fuzz.sh 60 rpc     # one minute, the RPC decoder only
```

With `cargo-fuzz` and a nightly toolchain installed it runs the libFuzzer targets in
`crates/ackee_net/fuzz`, seeded with valid messages; otherwise it runs the built-in fuzzer
for the same time.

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
authenticated. A server built without a key is *insecure* at this layer: any client that knows
the protocol id may connect with `UdpClient::connect_insecure`. The engine's servers use that
mode and check who may join at the handshake instead, with connect tokens (see
[Who may join](#who-may-join)). Both ends time out after the token's timeout without packets.

Browser transports (WebTransport with a WebSocket fallback) are planned for the deferred Web phase.

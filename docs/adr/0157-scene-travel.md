# ADR 0157: A server's clients go where it goes

- **Status:** Accepted
- **Date:** 2026-12-16
- **Builds on:** [ADR 0020](0020-networking-model.md) (the server decides; level entities are
  not sent), [ADR 0096](0096-staying-connected.md) (seats), Phase 43 (scene changes with a loading
  screen, added scenes), [ADR 0028](0028-terrain.md) (the terrain check)

## Context

`scene_change` and `scene_load` on a server replaced the server's world and nobody else's. Its
clients stayed in the old level, and what the two then called entity 5 was not the same thing.
Only added scenes travelled. A server could not rotate its maps, and a client had to be started
in the level the server happened to be in.

## Decision

### The server tells, the client loads and says when it is there

When a scene takes the place of the server's (by `scene_change`, `scene_load`, `scene_reload` or a
loaded save), the engine begins the session's level again and sends each client `wire::TRAVEL`: a
count of the server's scenes, its tick, the scene's path in the assets and the hash of its terrain.
The client makes it an ordinary scene change of its own, so the scene before it goes on drawing a
loading screen with `scene_change_progress`, and once it stands in the new one answers
`wire::READY` with the count and the hash of the terrain it loaded. The server then sends it what
any joining client is sent, and calls `on_client_connected` on the new scene's scripts, with the id
the client has had all along. A scene's gameplay hears of each client once.

Between the two the client is *held*: `NetServer::clients` leaves it out, so every layer that sends
to "the clients" (snapshots, RPCs, weather, scenes, breaks, trees, voices) sends it nothing, and
what it still sends of the old scene is dropped without a strike. The layers did not have to learn
about travel, which is why holding is in the session and not in each of them.

### Joining is the same road

A client may say in its hello that it *follows*: it has not loaded the server's level and its
terrain is to be checked when it has. It is told the scene first thing. `join_udp` follows, so a
client started in one map joins a server that has moved on to another; if it is in the same scene
already it stays and is ready at once. A client that does not follow (in-process sessions, tests)
is checked in the handshake, as before, until the server first moves; from then on every hello is
taken as one that follows, because nobody can have loaded the right level by chance.

### Nothing of the old scene in the new one

Net ids of authored entities are derived from their scene, so the same number names different
entities in two scenes, and allocated ids begin again with each so that a server and its clients
number a scene alike. So:

- the server forgets every id, owner, pose, acknowledgement and dormant value with the scene, and
  a client every record, prediction and interpolation buffer;
- `TRAVEL` carries the tick it happened in, and a client refuses snapshots up to it, which the
  network may still deliver;
- the reliable channel is ordered, so no spawn or RPC of the old scene follows a `TRAVEL`.

### Not waiting for anyone

The server never waits. Each client has `[net] travel_timeout` (60 seconds) to be ready before it
is disconnected. One whose connection times out while it loads keeps its seat and comes back to
it, as any client does.

### A path from the network is not to be trusted

A client loads a scene a server names only if the path is plain: `.ron`, at most 255 bytes, names
between forward slashes, no `..`, drive, backslash or control character, and a file its own assets
or pack have. Anything else ends the session, with the reason in `net_refusal`: no such scene, one
that does not load, or terrain that differs (in the words of the handshake's refusal).

## Consequences

- The session protocol is 11: a flag in the hello, and two message kinds.
- A recording is of one level, and ends when the server leaves it.
- A client's own `scene_load` and `scene_reload` are refused while it is in a session, as its
  `scene_change` was.
- A level from outside the asset directory has no name to send. A client started in the same level
  stays in it; any other is turned away.
- Two scenes in a row that are the same file are two scenes: a round that starts over reloads on
  every machine.

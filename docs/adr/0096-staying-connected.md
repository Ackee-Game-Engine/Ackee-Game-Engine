# ADR 0096: Seats that outlive connections; a host chosen by rule; voices outside the simulation

- **Status:** Accepted (Phase 61)
- **Date:** 2026-10-09

## Context

A connection that dropped was a player who left: their character was despawned and their score
lost, even after a two-second cut. A listen server's host who quit ended everyone's game. And
players could not talk. Phase 61 asked for reconnecting, host migration, and voice chat with
Opus.

## Decision

### A seat is the session's, a connection is the transport's

The server keeps a *seat* for each joined client: the peer id that holds it, and whether it is
away. A link that timed out leaves its seat away for the rejoin grace, with its entities and
their owner untouched. A client that left, or that the server dropped, loses its seat. The
welcome gives the client a ticket (its id and a token). A hello that names a kept seat's id with
a token that matches takes the seat under the new connection's id. The session reports
`Rejoined { old, new }`, and the engine hands what `Client(old)` owned to `Client(new)` and sends
the world again as it does for a new client.

A token is HMAC-SHA-256 of a count under a 32-byte key the server draws once from the operating
system's random source, cut to 64 bits. One token says nothing about the next, so a client that
knows its own token and every client's id (a listen server's plan names them) cannot work out
another player's. (As first built the tokens came from a xorshift whose output was its own
state, which gave exactly that away; fixed 2026-10-10.) The web build has no random source
without a JavaScript backend and keys from the standard library's hasher seed until Phase 11
gives it one. Tokens are outside the simulation: nothing a game does or reports depends on one.

Seats are keyed by a hash of the token, never the token itself: SHA-256, one-way, since a
listen server sends every client every other client's hash. A client keeps its ticket after
the connection ends and reconnects with it every second until it is back in or the grace runs
out. Away seats count against `max_clients`.

A loopback link now behaves as a real cut does. A side that times out stops hearing the other
and does not tell it, so each side notices by its own clock.

### The successor is the lowest id, from the last acknowledged full state

A listen server sends its clients each client's id, token hash and address on the host's
transport (the relay id over a relay) whenever they change. When the host's transport says the
host left, every client knows who succeeds without asking anyone: the lowest id. The successor
puts every replicated entity back to the last acknowledged full state (the values of the newest
snapshot it applied and acknowledged), letting go of what it predicted ahead or showed
interpolated behind, and starts a server over a transport the game provides (a relay server,
typically) from there. (As first built it promoted from the world it was showing; corrected
2026-10-10.)

- The old host's entities go to a stand-in client, `OLD_HOST`. Gameplay hears that client
  disconnect, so it does with the old host's character whatever it does for a player who
  leaves. What remains returns to the server.
- The successor's own entities become the server's.
- The other clients' seats are adopted from the hashes, held by stand-in peers until they
  claim them.

The others reconnect to the successor with the tickets the old host gave them. They are told
its id and its address from the plan, so over a relay they need no lobby to find it; a lobby
is told where the new host is where the store lets the new host write it.

### Wired in by the project's settings

Games reach the relay through the platform services (`join_over_relay`, which Steam's lobbies
use). It follows `[net]`: no reconnecting with `rejoin_grace = 0`, reconnecting to the same host
otherwise, and migrating as well with `host_migration = true`, which is off unless a game asks
because its gameplay must cope with a new host. Every connection a machine makes over the
store's relay shares one handle on it, as Steam's relay is the process's, so a reconnecting
client keeps the relay id the server knows it by and a successor serves on the id the others
were given.

### Mutes follow the players

A player who comes back has a new id. The server renames the voice mutes it holds for the old
id, both the player's own and others' of them, and remembers the rename so a mute that still
names the old id lands. A client tells the server its whole mute set again whenever it is back
in a seat, since a new host knows none of it. In a migration each machine forgets the old
host's player, gives the successor's player the host's id, and holds the others under their
stand-ins' ids until the new host renames them as they rejoin; clients follow those renames in
the new host's plan by token hash.

Migration happens only on a host that said it left. A timeout looks the same as a cut on the
client's side. Electing a successor on a timeout would let a client with a bad line split the
game into two hosts. A timed-out host is rejoined as in 61a instead.

### Voices are outside the simulation

Voice is Opus at 48 kHz mono in 20 ms frames, with in-band FEC, sent on the unreliable channel.
It is not in snapshots, replays, the fixed step or reports, and it does not run in standalone
play or a replay.

- The server routes each packet: not back to the speaker, not to a listener who muted them, and
  within the server's range when proximity voice is on. A mute therefore stops the sending.
- Listeners decode through a jitter buffer of two frames, which conceals a lost packet with FEC
  from the next one or with packet loss concealment, and drops what arrives too late.
- Decoded voice goes to a PCM stream sound on the `voice` bus. Its gain and pan are set each
  frame from the speaker's character through the positional sounds' mix.
- The microphone is cpal's default input on a thread of its own, opened only when the project
  sets `[net] voice_chat`.

## Consequences

- ABI 1.42 adds ten calls: eight voice controls, the frame's connection events and whether a
  client is reconnecting.
- Session protocol version 5: the hello carries a rejoin ticket and the welcome a token.
  Version 6 (2026-10-10): tokens and their hashes as above, and the plan carries addresses.
- `getrandom` and `hmac-sha256` join `ackee_net`'s dependencies; both were already in the build
  through renet2's netcode.
- Gameplay cannot switch migration on yet; a game sets `[net] host_migration`. A later ABI step
  adds the call, which reaches `platform_services::set_host_migration` (already there: it
  switches the setting, and a running reconnecting client over the relay with it).
- Values that are not replicated do not survive a migration. A kicked client with the lowest id
  wrongly hosts an empty game.
- Platform voice (Steam's) is not wired. The engine's own voice runs everywhere instead.
- `opus` (via `opusic-sys`, BSD-3-Clause libopus built with cmake) joins the build.

## Addendum: host migration from gameplay (ABI 1.49, 2026-10-11)

`net_set_host_migration(on)` reaches `platform_services::set_host_migration` through the
connection bridge: the setting is kept in `NetConfig` for the relay sessions joined from then
on, and a running relay client session that can come back (joined with a rejoin grace) switches
too; the call answers whether a running session took it. `net_host_migration()` reads the
setting.

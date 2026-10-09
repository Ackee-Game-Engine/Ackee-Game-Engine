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
welcome gives the client a ticket (its id and a token from an unguessable stream). A hello that
names a kept seat's id with a token that matches takes the seat under the new connection's id.
The session reports `Rejoined { old, new }`, and the engine hands what `Client(old)` owned to
`Client(new)` and sends the world again as it does for a new client.

Seats are keyed by a hash of the token, never the token itself. A client keeps its ticket after
the connection ends and reconnects with it every second until it is back in or the grace runs
out. Away seats count against `max_clients`.

A loopback link now behaves as a real cut does. A side that times out stops hearing the other
and does not tell it, so each side notices by its own clock.

### The successor is the lowest id, from the world it already holds

A listen server sends its clients each client's id and token hash whenever they change. When
the host's transport says the host left, every client knows who succeeds without asking anyone:
the lowest id. The successor starts a server over a transport the game provides (a relay
server, typically) from its own world, which is the host's last snapshot.

- The old host's entities go to a stand-in client, `OLD_HOST`. Gameplay hears that client
  disconnect, so it does with the old host's character whatever it does for a player who
  leaves. What remains returns to the server.
- The successor's own entities become the server's.
- The other clients' seats are adopted from the hashes, held by stand-in peers until they
  claim them.

The others reconnect to the successor, found through the game's lobby, with the tickets the
old host gave them.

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
- Values that are not replicated do not survive a migration. A kicked client with the lowest id
  wrongly hosts an empty game.
- Platform voice (Steam's) is not wired. The engine's own voice runs everywhere instead.
- `opus` (via `opusic-sys`, BSD-3-Clause libopus built with cmake) joins the build.

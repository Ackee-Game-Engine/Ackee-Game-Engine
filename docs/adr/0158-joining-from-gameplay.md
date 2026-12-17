# ADR 0158: Joining, hosting and leaving from gameplay

- **Status:** Accepted
- **Date:** 2026-12-16
- **Builds on:** [ADR 0157](0157-scene-travel.md) (clients go to the server's scene),
  [ADR 0096](0096-staying-connected.md) (connect tokens and who may join)

## Context

A UDP session could only be started from the command line (`--connect`, `--listen`) or from engine
code; gameplay could join a Steam lobby's host and nothing else. A game with a server browser had
to start itself again to join one. Since a client now goes to the server's scene, a menu is as good
a place to join from as any.

## Decision

### Five calls (ABI 1.57)

`net_connect(address, token)`, `net_disconnect()`, `net_listen(port, open)`, `net_state()` and
`net_token_issue(subject, seconds)`, in Rust, C++ and graphs. `net_refusal`, `net_reconnecting`,
`connection_events` and `scene_change_progress` say the rest, as they did.

- **Asked for now, done at the end of the frame.** A session starts and ends with no script running
  and before a scene asked for in the same frame is loaded, so `net_disconnect` and
  `scene_change("menu...")` go together. The request is a resource in `ackee_net` (`NetRequest`);
  the last of a frame is the one made.
- **A bad address or token is refused at once**, by the call's answer. What can only be found out by
  trying (a name nobody knows, a server that does not answer, a refusal) comes as
  `NetState::Offline` with the reason in `net_refusal`.
- **Names are looked up on a thread**, the game running on.
- **The machine is its own again when the game is over.** A session started from the command line
  stays where it ended, for the game to see; one gameplay started ends in `NetRole::Standalone`
  whoever ended it, in the world as it is, so the game may load its menu and join another server. A
  connection that had been in the game first tries to get back to its seat, as ever; one that never
  was in does not.

### Who may join does not change

A server gameplay starts takes connect tokens, like one `--listen` starts: from a backend whose key
it was given, or its own, which `net_token_issue` writes for a player (one token, one connection).
`open` is `--insecure` in code: the game says it in so many words for that one server, there is no
default, and the log warns as it does on the command line.

## Consequences

- A game that hosts among friends has to hand them a token or decide to be open. That is the point.
- There is no list of servers and no hole punching: a browser is a game's own backend (ABI 1.56's
  HTTPS calls reach one), and players behind routers use a store's relay or a dedicated server.

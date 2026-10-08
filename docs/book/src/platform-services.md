# Platform services

A game sold on a store gets services from it: achievements, stats, leaderboards, what the
player's friends see them doing, saves in the cloud, an overlay, and lobbies to play together.
Ackee puts them behind one set of calls, the same in Rust, C++ and graphs, whichever store the
game was started from -- or none.

## Backends

| Backend | When | What it does |
|---|---|---|
| null | no store, a headless run, or Steam unavailable | nothing reaches a store; the run's record is kept |
| recording | tests | keeps everything in memory and writes down every call |
| Steam | `[platform] steam_app_id`, `ackee_steam` and Steam present | Steamworks |

```toml
# ackee.toml
[platform]
steam_app_id = 480
```

**Steam** goes through `ackee_steam`, a small C shim loaded at run time, as DLSS goes through
`ackee_ngx` ([ADR 0082](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0082-platform-services.md)).
Nothing of Valve's is in the engine or its repository: the shim is built where `STEAMWORKS_SDK`
names the Steamworks SDK (`cargo build -p ackee_steam`), and Valve's `steam_api64.dll`
(`libsteam_api.so`) goes beside the game from the SDK, under Valve's terms. A game without the
shim, without Valve's library, or started while Steam is not running runs on the null backend,
and the log says which of those it was.

## The run's record

What gameplay unlocks, the stats it sets and the scores it submits are recorded by the engine
whatever the store said, and written into the game report:

```json
  "achievements": ["breach", "first_kill"],
  "stats": { "kills": 7 },
  "leaderboards": { "score": 4210 }
```

So a replay checks them on any machine, on the null backend as against Steam: the report says
what the run did, not what the store had from earlier sessions. Achievements and stats changed
in a frame are sent to the store once, at the start of the next.

## Calls

| Rust | C++ | ABI 1.30 |
|---|---|---|
| `ctx.unlock_achievement("first_kill")` | `unlock_achievement("first_kill")` | `achievement_unlock` |
| `ctx.achievement_unlocked("first_kill")` | `achievement_unlocked("first_kill")` | `achievement_unlocked` |
| `ctx.set_stat("kills", 7.0)` / `ctx.stat("kills")` | `set_stat("kills", 7.0)` / `stat("kills")` | `stat_set` / `stat_get` |
| `ctx.submit_score("score", 4210)` | `submit_score("score", 4210)` | `leaderboard_submit` |
| `ctx.set_presence("status", "Cargo Bay")` | `set_presence("status", "Cargo Bay")` | `presence_set` |
| `ctx.overlay_active()` | `overlay_active()` | `overlay_active` |

Pause the game while the overlay is up: the store draws over it and takes the input.

## Cloud saves

A save slot that is written is also written to the player's cloud storage, as
`saves/<slot file>`. When the game starts, each cloud save the save directory does not have is
fetched into it, so a game saved on another machine is there to load.

## Lobbies and the relay

| Rust | C++ |
|---|---|
| `ctx.create_lobby(4, true)` / `ctx.join_lobby(id)` / `ctx.leave_lobby()` | `create_lobby(4, true)` / `join_lobby(id)` / `leave_lobby()` |
| `ctx.invite_to_lobby()` / `ctx.take_lobby_invite()` | `invite_to_lobby()` / `take_lobby_invite()` |
| `ctx.host_over_relay()` / `ctx.join_over_relay()` | `host_over_relay()` / `join_over_relay()` |

A player behind a home router cannot host by address, but every player can reach the store's
relay (Steam Datagram Relay). The lobby's owner calls `host_over_relay`: a listen server starts
at the end of the frame, reached by the owner's relay id, which goes into the lobby's data. The
others call `join_over_relay` and connect to it. Underneath, the session is the one
[Networking](networking.md) describes -- the same channels, snapshots and RPCs -- over
`ackee_net`'s relay transport instead of UDP, and the net arena's tests run over both.

An invite accepted in the store's overlay while the game runs arrives through
`take_lobby_invite`: join that lobby, then `join_over_relay`.

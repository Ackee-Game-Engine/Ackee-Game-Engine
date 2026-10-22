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
names the Steamworks SDK (1.65 or later; `cargo build --release -p ackee_steam`), and Valve's
`steam_api64.dll` (`libsteam_api.so`) goes beside the game from the SDK, under Valve's terms. A
game without the shim, without Valve's library, or started while Steam is not running runs on
the null backend, and the log says which of those it was:

```text
INFO ackee_engine::platform_services: no platform services services=NullServices { reason: Some("Steam did not start: Steam is not running (Steamworks: ...)") }
```

### Shipping on Steam

`ackee package` puts the shim and Valve's library beside the game when `ackee.toml` has a
`steam_app_id`, and never otherwise; it says so:

```text
  with Steam (ackee_steam.dll, steam_api64.dll)
```

The shim comes from beside `ackee` (or `ACKEE_STEAM_DIR`), Valve's library from beside the shim
or from `$STEAMWORKS_SDK/redistributable_bin`. When either is missing the game is packaged
without them, and `ackee package` says why. Valve's library is the only file of the SDK a game
carries; Valve's terms let it ship with your game, and as we read them ask for no notice
beside it.

No `steam_appid.txt` is written: Valve asks that it not ship, and the shim tells Steamworks the
app id itself, so a packaged game started from its folder on a developer's machine finds Steam
too. Steam must be running and signed in. Valve's public test app, Spacewar (`480`), works for
trying a game before it has an app id of its own.

The shim needs the Visual C++ runtime (`msvcp140.dll`, `vcruntime140_1.dll`) from the same
redistributable the player itself needs; list it among the game's Steam redistributables.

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

Deleting a save deletes its cloud copy too: `delete_save(slot)` (ABI 1.49) removes the slot, its
backup and its copy in the store's cloud storage at once. A slot deleted only on disk would be
fetched back from the cloud at the next start.

When the store is off -- no Steam app id, Steam not running -- `platform_services_reason()`
(ABI 1.49) says why, for a menu to show; it answers nothing while a store is there.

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

With `[net] rejoin_grace` (on by default) a client that loses the host reconnects to it over the
relay and takes its seat back; with `[net] host_migration = true` as well, when the host quits,
the client with the lowest id takes over on its own relay id and the others follow it
([Networking](networking.md) describes both). Steam picks the lobby's new owner itself, and
need not pick the new host: a client Steam made the owner points the lobby at the new host and
hands it the lobby, so players who join later find the game.

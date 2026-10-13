# Platform services

A game sold on a store gets services from it: achievements, stats, leaderboards, what the
player's friends see them doing, saves in the cloud, an overlay, the DLC the player bought, and
lobbies to play together.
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
and the log says which of those it was. The shim and the engine speak an interface number (2
since DLC, [ADR 0098](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0098-dlc.md)):
a shim built from an older engine is refused, with the reason, rather than called for what it
lacks, so rebuild `ackee_steam` with the engine. It is built against Steamworks SDK 1.65; it
asks for the Deck the way the SDK in hand does, so earlier SDKs are meant to build too.

**Packaging for Steam.** Build the shim beside the tools you package with, then package; for a
game with a `steam_app_id`, `ackee package` puts `ackee_steam.dll` and Valve's `steam_api64.dll`
(`libackee_steam.so` and `libsteam_api.so` on Linux, where the shim finds Valve's library beside
itself through an rpath of `$ORIGIN`) beside the executable:

```sh
export STEAMWORKS_SDK=/path/to/steamworks/sdk     # the folder with public/steam/steam_api.h
cargo build --release -p ackee_cli -p ackee_player -p ackee_steam
target/release/ackee package my_game              # "with Steam (ackee_steam.dll, steam_api64.dll)"
```

The shim is taken from `ACKEE_STEAM_DIR` or beside `ackee`, Valve's library from the SDK's
`redistributable_bin`. Without `STEAMWORKS_SDK`, or with only the stub shim, the package has
neither and `ackee package` says so: the game runs, without Steam.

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

## DLC

| Rust | C++ | ABI 1.44 |
|---|---|---|
| `ctx.dlc_owned(app_id)` | `dlc_owned(app_id)` | `dlc_owned` |
| `ctx.open_store(app_id, add_to_cart)` | `open_store(app_id, add_to_cart)` | `store_open` |
| `ctx.take_dlc_installed()` | `take_dlc_installed()` | `dlc_take_installed` |
| `ctx.has_dlc()` | `has_dlc()` | (the host is 1.44 or newer) |

A DLC is named by its own app id, as the store knows it. `dlc_owned` is whether the player owns
it and has it installed (Steam's `BIsDlcInstalled`); without a store -- `ackee run`, a headless
run, a test -- it is false. `open_store` opens the store's overlay on the DLC's page
(`ActivateGameOverlayToStore`), with it put in the cart and the cart shown when `add_to_cart`;
it is false when there is no store or the overlay is off, so the game can say "open the Steam
store" instead. A DLC bought while the game runs arrives through `take_dlc_installed` once it
has installed (Steam's `DlcInstalled_t`), one at a time: unlock it then, without a restart.

```rust
const ALMANAC_SPRING: u32 = 2460010;

if ctx.dlc_owned(ALMANAC_SPRING) {
    // show the spring track
} else if ui_buy_pressed && !ctx.open_store(ALMANAC_SPRING, true) {
    // "Open the Steam store to buy the Spring Almanac"
}
while let Some(app_id) = ctx.take_dlc_installed() {
    // unlock app_id's content now
}
```

**Content.** A DLC that is more than a flag ships its files as a pack: every `*.ackpak` in the
game's `dlc/` directory is mounted over the game's own when it starts (see
[Packaging](packaging.md#layers-chunks-patches-dlc-and-mods)). Put the pack in the DLC's own
Steam depot as `dlc/<name>.ackpak` and Steam installs it there for the players who own it; the
game checks `dlc_owned` for what to offer and finds the files mounted. A pack installed while
the game runs is mounted on the next start.

**Without a store.** `ACKEE_FAKE_DLC=<id>,<id>,...` makes `dlc_owned` true for those app ids on
any backend -- the null one of `ackee run`, a headless run and `ackee test` included -- and
`open_store` succeed without reaching a store, so tests and screenshots show what a player who
bought the DLC sees. `ACKEE_FAKE_DLC=` (empty) owns nothing but still opens the fake store. The
log says when the fake is on.

```sh
ACKEE_FAKE_DLC=2460010 ackee test game/antwork_rust
ACKEE_FAKE_DLC=2460010,2460011 ackee run game/antwork_rust --frames 300 --screenshot shop.png --report shop.json
```

**In the report.** Each DLC gameplay asked about, with the last answer, and each store page it
opened are in the game report beside the achievements, only when there are any:

```json
  "dlc": {
    "2460010": true,
    "2460011": false
  },
  "store": ["2460011 cart"]
```

`dlc_owned` depends on the player's account, so a replay compares it only where the answer is
the same: run replays under `ACKEE_FAKE_DLC` (or on the null backend), as tests are.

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

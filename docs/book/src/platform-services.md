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

**In-app purchases** are calls of their own, with the App Store behind them on iOS: see
[Phones and tablets](mobile.md#purchases). An Epic Online Services backend is in the engine but a
game cannot choose it yet ([Networking](networking.md#anti-cheat-and-eos)).

**Steam** goes through `ackee_steam`, a small C shim loaded at run time, as DLSS goes through
`ackee_ngx` ([ADR 0082](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0082-platform-services.md)).
Nothing of Valve's is in the engine or its repository: the shim is built where `STEAMWORKS_SDK`
names the Steamworks SDK (1.65 or later; `cargo build --release -p ackee_steam`), and Valve's
`steam_api64.dll` (`libsteam_api.so`) goes beside the game from the SDK, under Valve's terms. A
game without the shim, without Valve's library, or started while Steam is not running runs on
the null backend, and the log says which of those it was:

```text
INFO ackee_engine::platform_services: no platform services services=NullServices { reason: Some("Steam did not start: Steam is not running (Steamworks: ...)") }
```

The shim and the engine speak an interface number (3 since DLC,
[ADR 0103](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0103-dlc.md);
4 since Phase 69's restart, leaderboard downloads, lobby search and auth tickets):
a shim built from an older engine is refused, with the reason, rather than called for what it
lacks, so rebuild `ackee_steam` with the engine.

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

## DLC

| Rust | C++ | ABI 1.50 |
|---|---|---|
| `ctx.dlc_owned(app_id)` | `dlc_owned(app_id)` | `dlc_owned` |
| `ctx.open_store(app_id, add_to_cart)` | `open_store(app_id, add_to_cart)` | `store_open` |
| `ctx.take_dlc_installed()` | `take_dlc_installed()` | `dlc_take_installed` |
| `ctx.has_dlc()` | `has_dlc()` | (the host is 1.50 or newer) |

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

## Leaderboards, lobby search and who a player is (Phase 69b)

The engine's calls are in `ackee_engine::platform_services`; gameplay has them in both SDKs and
graphs since ABI 1.51 (*From gameplay*, below).

**Leaderboard rows** come down by range and arrive a moment later, as Steam sends them:

```rust,ignore
use ackee_engine::platform_services::{self, ScoreRange};
platform_services::request_scores(world, "Feet Traveled", ScoreRange::Top { first: 1, last: 10 });
// ...a few frames later:
if let Some(rows) = platform_services::scores(world, "Feet Traveled") {
    for row in rows {
        println!("{}. {} {}", row.rank, row.user, row.score);
    }
}
```

`ScoreRange::AroundPlayer { before, after }` gives the player's row with the rows round it (none
for a player not on the board), and `ScoreRange::Friends` the player and their friends. A
download never makes a board, as submitting a score does. Rows are not in the run's record:
what a store's board holds differs between players and days.

**Lobby search** finds lobbies by their data, as a server browser does, and waits for the
store's answer as creating a lobby does:

```rust,ignore
use ackee_engine::platform_services::{self, LobbyComparison, LobbyQuery};
let query = LobbyQuery { open_slots: Some(1), max_results: Some(20), ..LobbyQuery::default() }
    .text("mode", LobbyComparison::Equal, "coop")
    .number("level", LobbyComparison::LessOrEqual, 5);
for lobby in platform_services::search_lobbies(world, &query).unwrap_or_default() {
    println!("{} ({}/{}) {:?}", lobby.id, lobby.members, lobby.max_members, lobby.data);
}
```

**Auth tickets.** `PlatformServices::auth_ticket` is Steam's session ticket for the player, and
`ticket_checker` Steam's check of other players' tickets (`BeginAuthSession`). The engine uses
them for connect tokens ([Networking](networking.md#who-may-join)): a host whose store checks
tickets takes only players the store vouches for.

**DLC ownership** is `dlc_owned` (Phase 44f, ABI 1.50), above.

**From gameplay (ABI 1.51).** The same in a module, checked by `has_online_extras()`:

```rust,ignore
use ackee::{LobbyComparison, LobbyQuery, LogLevel, ScoreRange};
ctx.request_scores("Feet Traveled", ScoreRange::Top { first: 1, last: 10 });
// ...a few frames later:
if let Some(rows) = ctx.scores("Feet Traveled") {
    for row in rows {
        ctx.log(LogLevel::Info, format!("{}. {} {}", row.rank, row.name, row.score));
    }
}
let query = LobbyQuery { open_slots: 1, max_results: 20, ..LobbyQuery::default() }
    .text("mode", LobbyComparison::Equal, "coop")
    .number("level", LobbyComparison::LessOrEqual, 5);
for lobby in ctx.search_lobbies(&query, &["name"]).unwrap_or_default() {
    let name = lobby.get("name").unwrap_or("?");
}
```

C++ has `request_scores(board, ackee::ScoreRange::top(1, 10))`, `scores(board)` (a
`std::optional<std::vector<LeaderboardEntry>>`) and `search_lobbies(query, keys)`. A search
takes at most eight filters (`ACKEE_LOBBY_FILTERS_MAX`) and reads back the data keys it is given.
Graphs have **Request Scores**, **Score Count**, **Score At**, **Search Lobbies** (one filter)
and **Lobby Result** under Game|Platform. Steam's search waits for its answer, so a search holds
the frame it is made in, as the engine's own does.

## A game's own web server (ABI 1.56)

A game that keeps what its players own on a server of its own signs in to it with Steam, talks to
it over HTTPS, and lets a co-op host tie each client to its Steam account
([ADR 0155](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0155-a-games-own-web-server.md)).
Nothing waits: each request is asked for once and polled each frame.

```rust,ignore
use ackee::{HttpPoll, WebTicket};
// Steam's ticket for the Web API, checked by the server under the same identity with
// ISteamUserAuth/AuthenticateUserTicket.
self.ticket = ctx.steam_web_ticket_request("my-game-server");
// ...each frame:
if let WebTicket::Ready(hex) = ctx.steam_web_ticket_poll(self.ticket) {
    let body = format!(r#"{{"ticket":"{hex}"}}"#);
    self.login = ctx.http_request(
        "POST",
        "https://api.example.com/v1/login",
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    );
}
// ...and later:
if let HttpPoll::Done(response) = ctx.http_poll(self.login) {
    // response.status, response.header("content-type"), response.body
}
```

- **The ticket** comes in Steam's `GetTicketForWebApiResponse_t` callback, which the engine runs
  once a frame, as lowercase hex. It needs the game's own Steam app id (`[platform]
  steam_app_id`) and the Steam client running: without them the game is on the null backend
  and the request fails at once with `steam unavailable: <why>`, never waiting. HTTPS needs
  no Steam at all. The recording
  backend gives `recording web ticket <identity> <player id>` when its `tickets` are on.
- **Requests** go on threads of their own, through rustls (no OpenSSL). `https://` goes
  anywhere; `http://` only to `localhost`, `127.0.0.1` and `[::1]`, for a server on your own
  machine. Redirects are not followed (a 3xx is an answer), each body may be at most 1 MiB, and
  the whole answer must come within 15 seconds; at most 16 are in flight. A request that may not
  be sent fails with the reason. A 401 is an answer, not a failure.
- **A poll** that answers ready, done or failed hands the request back, so its id is unknown
  after that; `web_release` drops one still pending.
- **`net_client_steam_id(client)`** is, on a host over Steam's relay, the Steam id Steam
  authenticated the client's connection as: compare what a client claims (a pass the server
  signed for its Steam id) against it. `None` on a client, for a client not joined, and over
  the loopback, UDP or a stand-in store.

C++ has the same: `steam_web_ticket_request`, `steam_web_ticket_poll` (an `ackee::WebTicket`
with a `state` and its `text`), `http_request(method, url, headers, body)`, `http_poll` (an
`ackee::HttpPoll`), `web_release` and `net_client_steam_id` (a `std::optional<std::uint64_t>`),
checked by `has_web()`. Graphs have none of these.

## Restarting through Steam

A release build of a game with a `steam_app_id`, started with a window and not by Steam,
calls `SteamAPI_RestartAppIfNecessary` before Steam starts: Steam launches the game again
through itself (with its overlay, its ownership check and its launch options) and this copy
quits. A debug build, a headless run, a test, or a game with a `steam_appid.txt` beside it
carries on, which is why `ackee package` writes no `steam_appid.txt`.

## Proving it on Steam (Phase 69a)

Steam's surface is only proven by two signed-in accounts on two machines on different networks,
with the game's own app id (or Spacewar, `480`, before it has one). The run is this checklist;
tick each line on both machines:

1. **Start-up.** The game logs `platform services backend="steam"` with the player's name on
   each machine. Started from its folder (not from Steam) in a release build, it restarts
   through Steam.
2. **Lobby.** Machine A creates a public lobby; B finds it with a lobby search on its data and
   joins it; A invites B's account through the overlay and B accepts it (`take_lobby_invite`).
3. **Co-op over Steam Datagram Relay.** A calls `host_over_relay`, B `join_over_relay`; B's log
   shows its ticket checked and a connect token issued (`connect tokens required ... tickets=true`
   on A), both players move and shoot, and a player whose ticket fails is refused.
4. **Achievements and stats.** An achievement unlocked on B shows in B's Steam profile; a stat
   set and stored reads back after a restart.
5. **Cloud saves.** A save made on A is there on A's second machine (or after deleting it
   locally), fetched at start.
6. **The overlay.** Shift+Tab opens it over the game, which pauses for it (`overlay_active`);
   the achievements page and a DLC store page open from the game.
7. **Steam Input.** With a controller on each machine, the game's action sets switch (menu and
   play), and the prompts show the controller's own glyphs.
8. **Rejoining.** B's network is cut for ten seconds; B comes back to its seat with its score.
9. **Host migration** (`[net] host_migration = true`). A quits mid-round; B takes over, the
   lobby points at B, and a third player who joins later reaches B.

Each machine's session can be captured: wrap the backend in
`ackee_platform_services::capture::CapturingServices`, and the transcript (JSON Lines: every
call, its arguments and Steam's answer, the relay's datagrams and the ticket checks) replays in
CI without Steam through `ReplayServices`, which answers the same calls and says where a run asked
something else. `crates/ackee_platform_services/tests/data/spacewar_session.jsonl` is one machine's
session against Spacewar (2026-10-26), with the player's name, Steam id and ticket replaced;
`the_captured_spacewar_session_replays_byte_for_byte` replays it on every run.


# ADR 0082: Platform services behind a trait, Steam behind a shim, tests in modules

- **Status:** Accepted (Phase 44)
- **Date:** 2026-10-08

## Context

Fogbound is going to Steam. The engine had no layer for a store's services, no way to ship a
patch or DLC without a whole new package, and no way for a game to test itself. Phase 44 asked
for layered packs (44a), platform services with Steam behind a shim and a recording backend
(44b), lobbies and a relay transport (44c), `ackee test` (44d), and an ABI with both SDKs
(44e), with no proprietary SDK in the tree and replays that still check what a run did.

## Decision

### Packs layer through the existing mounts

`ackee_vfs` already searched mounts most recent first. A game's packs, its DLC and the player's
mods are all mounted at one root in that order; a patch is a pack of only what changed, and a
file the new version dropped is a *removed* entry (pack format 2, written only by packs that
have one, so others are byte-identical to before) that hides the file in the mounts before it
and on the disk beneath them. Mounts stay process-wide: the asset cache is shared by every world
of a process, so a pack mounted for one world only would leak into the others
([ADR 0006](0006-content-packs.md)).

### One trait, three backends, and a record that is the run's

`ackee_platform_services::PlatformServices` covers achievements, stats, leaderboards, presence,
cloud saves, the overlay and lobbies. The **null** backend answers "not there"; the
**recording** backend keeps everything in memory and writes down every call; **Steam** goes
through the shim. Beside the backend the engine keeps `Services`, the run's own record of what
gameplay unlocked, set and submitted, whatever the store said. The game report is written from
the record, so a replay on the null backend reports what a run against Steam did, and two
machines report the same; what the store had from earlier sessions is not in it.

Considered: reporting the store's state. It differs between players and between sessions, so
replays could not compare it.

### Steam behind a shim, as NGX is

`ackee_steam` is a C ABI (`ackee_steam.h`, interface 1) built only where `STEAMWORKS_SDK` names
Valve's SDK, and as a stub that says so everywhere else. The engine loads it at run time and
falls back to the null backend with the reason when it, Valve's library or a running Steam is
missing. Nothing of Valve's is in the repository or linked into the engine, so the notices
step (30d) has nothing of theirs to list. The shim waits for the two answers gameplay asks as
questions (creating and joining a lobby, at most ten seconds, from a menu); everything else is
fire-and-forget or polled.

### The relay is a transport

`ackee_net::RelayServer` and `RelayClient` put the renet2 channels the loopback and UDP
transports use over a `Relay`'s datagrams: Steam Datagram Relay through the shim, or
`LoopbackRelayHub` in memory. A client says hello to the host's relay id, which the lobby
carries, until it is welcomed. The session above it does not know, which is why the net
arena's tests run over both unchanged.

### Tests are components the module lists

A test is a component plus a row in the module's tests table (ABI 1.30,
`AckeeModuleExt::tests`): a scene, an optional recording and a number of frames. `ackee test`
builds the module once and runs each test in a process of its own with a save directory of its
own, so tests side by side never share slots or engine state. A test reports with `test_fail`
and `test_pass`; running out of frames without failing is a pass.

Considered: test functions that drive the simulation themselves (`step(10)` from module code).
The engine would have to step a world from inside a callback into the module, re-entrantly,
and every language would need its own runner; a component is something every language already
has.

## Consequences

- Leaderboard entries are not downloaded through the shim yet (interface 1 submits only); the
  trait has `scores` for when they are.
- Consoles need their vendors' agreements; Epic Online Services can follow as a second backend.
  (Its engine side came in Phase 88, [ADR 0109](0109-dedicated-servers-and-scale.md); a shim built
  against Epic's SDK has not.)
- Graph modules declare no tests: `test_fail` and `test_pass` have no node.

## Amendment (2026-10-10, the audit of Phases 36-67)

- **A child's result line is JSON made by `serde_json`.** It was written with Rust's `{:?}`,
  which escapes control characters as `\u{1b}`, a form JSON cannot read, so a failing test whose
  message held one came back as "reported nothing". The line is now `serde_json`'s, and the
  round trip is tested with a message of quotes, back slashes, escape codes and Unicode.
- **The runner is tested end to end.** `ackee test` on a project with two tests that save into a
  slot of the same name and a failing one runs them in processes of their own, two at a time;
  each saver finds its own marker in a save directory of its own, the failure's message comes
  back whole, `--filter` runs only what it names, and MCP's `test.game` gives the same answers
  with a filter each way.
- **Breachline ships as a base pack and a patch pack**, tested: the sample packaged with its
  sounds in a chunk of their own, a patch written over an older release whose level differs,
  holding the level alone, and the old packs with the patch showing exactly the new release.
  Where the player is built, the patched release runs, and a mod named in the player's
  `<data directory>/<game>/mods/load_order.txt` is mounted over it.

## Amendment (2026-10-10, Steam against the real SDK)

The shim had been written where Valve's SDK was not, and its C++ half had never been compiled.
With Steamworks SDK 1.65 installed on Windows it was built, loaded and run against a signed-in
Steam client for the first time.

- **What did not compile.** An `extern "C"` block was left open around the Steam Input
  helpers' anonymous namespace; `ackee_steam_impl_input_capabilities` was called before it was
  declared; and SDK 1.65 removed `ISteamUtils::IsSteamRunningOnSteamDeck`, so "on a Deck" is
  now `IsRunningOnSteamHardware() == k_ESteamHardwareTypeSteamDeck`. The shim is C++20 and
  builds clean at `/W4`, with the SDK's headers included as external headers, warnings off.
- **Interface 2.** `ackee_steam_cloud_delete` and `ackee_steam_lobby_set_owner` are new, and the
  engine takes only a shim that speaks 2. `steam_api64.dll` is delay-loaded, so the shim loads
  without it; init loads it from beside the shim (then by the usual search) after naming the
  app in `SteamAppId`, and says when it is missing. Init's reasons are the shim's own --
  "Steam is not running", "the Steam client is older than the Steamworks SDK ackee_steam was
  built with", "Steam would not start app N" -- with Steamworks' message after them. Every
  entry point is resolved before Steam is started.
- **Stats before they arrive.** Steam has a player's stats ready when it starts the game, but a
  game started outside it hears them a moment after init: the first live run asked for
  Spacewar's `ACH_WIN_ONE_GAME` straight after init and got nothing. Unlocks and stat changes
  made before then are kept by the shim and applied, and stored, when `UserStatsReceived_t`
  arrives; a kept unlock reads as unlocked meanwhile.
- **Where the shim is looked for.** Only in the directory the game names (the player names its
  own); the search beside the executable and in `target/<profile>` is for callers that name
  none. A test can no longer pick up another build's shim and start Steam by accident.
- **Packaging.** `ackee package` puts the shim and Valve's library beside the player for a game
  with `[platform] steam_app_id`, and never for one without: the shim from `ACKEE_STEAM_DIR` or
  beside `ackee`, Valve's library beside the shim or from `$STEAMWORKS_SDK/redistributable_bin`.
  A game with an app id whose files are missing is packaged without them, with a note saying
  why. No `steam_appid.txt` is written, as Valve asks; the shim names the app itself.
- **Valve's terms and the notices.** Valve's library is the one file of the SDK a game carries,
  from `redistributable_bin`, which the Steamworks SDK Access Agreement lets a developer ship
  with their game; as we read it, it asks for no notice beside it, so none is written
  (to be confirmed with the licence review of Phase 89). `THIRD-PARTY-NOTICES.txt` is unchanged:
  the shim is no Rust dependency of the player and has none of its own. No Valve file is in the
  repository, and `.gitignore` keeps `steam_api64.dll`, `libsteam_api.so` and
  `steam_appid.txt` out. The shim needs the Visual C++ runtime's `msvcp140.dll` and
  `vcruntime140_1.dll`, from the same redistributable the player's own `vcruntime140.dll` comes
  from.
- **The relay and host migration (Phase 61).** A host accepts relay sessions from lobby members
  and from players it has talked to before in the run: a client that loses Steam drops out of
  the lobby, and must still reach its host to take its seat back, which its rejoin token
  guards. When a host leaves, Steam picks the lobby's new owner itself and need not pick the
  successor; a client that finds itself the owner while another player hosts names the host in
  the lobby's data and hands it the lobby (`PlatformServices::hand_lobby_to`), so the host owns
  its lobby again and players who join later find it.
- **Live.** Against a signed-in Steam client with Spacewar (480): Spacewar's achievement and
  stat answered and a made-up one did not, a stat was stored, a file went to Steam Cloud and
  came back and was deleted; a packaged graph game logged the Steam backend and the player's
  name, uploaded its save slot and fetched it back once deleted locally, and had an achievement
  Spacewar lacks refused -- which gameplay's own calls now log, as the engine's did.
- **Not done.** `SteamAPI_RestartAppIfNecessary` (a release build started outside Steam carries
  on without it rather than restarting through Steam); downloading leaderboard entries; Steam
  Input against a real controller (compiled, not run); the Linux build of the shim.

## Addendum: the store's reason and deleting a save (ABI 1.49, 2026-10-11)

`PlatformServices::unavailable_reason` gives the reason a backend stands in for a store that is
off (the null backend's: no app id, Steam not running, no services installed), and ABI 1.49's
`platform_services_reason` gives it to a game's menu. `save_delete(slot)` deletes a slot, its
backup and any temporary file a crashed write left, and the slot's copy in the store's cloud
storage (`cloud_delete`) at once: deleting only the local file would have the next start fetch
it back from the cloud. The slot's file is named as a save names it (`save_slot::slot_path`), in
the directory the engine gives the world (`SaveDir`).

## Amendment (2026-10-26, Phase 69: proven and secure)

- **Shim interface 4.** `ackee_steam_restart_app_if_necessary` (before init: Valve's library is
  loaded from beside the shim first, as for init), leaderboard downloads by range
  (`leaderboard_request`, `_count`, `_entry`; `FindLeaderboard`, so a download never makes a
  board, where submitting a score finds or creates it), lobby search (text and number filters,
  free places, distance, a result count; `lobby_search` waits for `LobbyMatchList_t` as creating
  a lobby waits, and each result's data is read by index), and auth tickets
  (`auth_ticket` waits for `GetAuthSessionTicketResponse_t`; `auth_begin`, `auth_poll` and
  `auth_end` wrap `BeginAuthSession`, `ValidateAuthTicketResponse_t` and `EndAuthSession`;
  tickets are cancelled and checks ended at shutdown). The engine takes only a shim that
  speaks 4. Built against SDK 1.65 at `/W4` with no warnings.
- **The trait** gains `request_scores` (with `scores` reading what arrived), `search_lobbies`,
  `auth_ticket` and `ticket_checker` (`AuthTickets`, kept in this crate as `DatagramRelay` is,
  so it need not know the network layer). The recording backend implements them, its tickets
  off unless a test turns them on, so the sessions the existing tests make ask for none.
  Downloads and searches are not in the run's record: what a store holds differs between
  players and days.
- **Restarting through Steam** is a release build's, with a window and an app id
  (`steam::should_check_restart`); the player asks before it loads the services and quits when
  Steam says it is starting the game again.
- **Capture and replay (Phase 69a).** `capture::CapturingServices` wraps any backend and writes
  every call, its arguments and the store's answer -- and the relay's datagrams and the ticket
  checks, through wrappers it hands out -- as JSON Lines; `ReplayServices` answers from such a
  transcript with no store and records where a run asked something else. A replay that asks
  what the captured run asked writes the same transcript, byte for byte. Steam Input is not
  captured. Considered: replaying the store at the shim's C boundary. The trait is where the
  engine and gameplay meet the store, and a transcript of it reads as what the game asked.
- **Live (2026-10-26, one machine, Spacewar 480, signed-in Steam).** A child test process with a
  `steam_appid.txt` in its working directory was not restarted; the session captured
  achievements and stats (`ACH_WIN_ONE_GAME` answered, a made-up one did not, `NumGames` stored
  again), a Steam Cloud round trip, `Feet Traveled`'s top five, the rows around the player
  (none: the player is not on it) and the friends' (none), a public lobby found again by a search
  on its data on the second try and not by a number filter it fails, the player's own 234-byte
  ticket validated by Steam, the overlay off in a test process with no window, and the relay
  id. The transcript, with the player's name, Steam id, ticket and the leaderboard's names
  replaced, is the replay fixture CI runs. The two-machine run (lobby join and invite, co-op
  over the relay, the overlay over a game, Steam Input glyphs, rejoining and migration on
  Steam) needs a second signed-in account on another network, and stays the book's checklist.
- **Not done.** Steam UGC (69e, when a game asks), the Linux build of the shim, Steam's game
  server API (a dedicated server takes backend tokens rather than checking tickets itself).

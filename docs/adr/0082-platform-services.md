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
of a process, so a pack mounted for one world only would leak into the others (ADR 0021).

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

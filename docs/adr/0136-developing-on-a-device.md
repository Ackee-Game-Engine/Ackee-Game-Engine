# ADR 0136: Developing on a device

- **Status:** Accepted
- **Date:** 2026-12-07
- **Phase:** 100A21 to 100A23
- **Builds on:** [ADR 0016](0016-static-module-linking.md) (one binary with the modules linked in),
  [ADR 0106](0106-traces-and-console-variables.md) (traces),
  [ADR 0138](0138-store-readiness.md) (budgets per device)

## Context

On a desktop a saved file shows in the running game at once. On a phone the same edit meant
packaging, an Xcode build, an install and finding one's place again: minutes, for a colour.
Phase 100's items 100A21 to 100A23 ask for three things: edits that show on the device, profiles
taken there, and figures from it.

## Decision

1. **The game listens, and the developer's machine connects.** iOS reaches an app from the Mac
   through the tunnel Xcode's tools keep to a paired device, by cable or over Wi-Fi, so the same
   link works both ways with nothing to set up. The other way round, the phone would need the
   Mac's address and the player's leave to use the local network.
2. **A file sent is a file mounted.** What arrives goes into a directory mounted over the game's
   pack, and the engine's own watchers do the rest, as they do on a desktop. The link knows
   nothing of materials or scenes, so whatever hot-reloads on a desktop hot-reloads on a phone.
   Gameplay graphs are copied where they can be written and watched there. Native modules are
   not sent: iOS runs no code it did not install.
3. **A token for each run.** The link takes files and changes the game, so a game answers only
   who has the 128 random bits `ackee run` made for that run. It listens only when the command
   line says so; on a phone only a developer's tools give an app one, and a packaged desktop
   game refuses.
4. **Everything changed is sent again.** A client keeps the list of files saved since the run
   began, and sends all of it on each new connection. A dropped link, or a game that restarted
   with what it was built with, comes back to the same state with no record kept on the device.
5. **The figure is frames shown, not frame time.** A phone slows its GPU to what the display
   needs, so two builds that both hold 60 report the same pass times whatever they cost. The
   frames shown in a known time compare; a pass's time does only when the display is missed.

## Consequences

- An edit saved on the Mac shows on the iPhone 14 in about half a second (`docs/perf.md`).
- A change to a Rust or C++ module still needs a build.
- The run's token is on `devicectl`'s command line for as long as the run lasts, where another
  account on the same Mac could read it.
- Android's link (100B11) uses the same protocol over `adb reverse`, and may send modules too.

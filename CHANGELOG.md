# Changelog

What changed in each release of Ackee, for people making games with it. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org) as [docs/RELEASING.md](docs/RELEASING.md) sets out.
[docs/ROADMAP.md](docs/ROADMAP.md) is the fuller record of what each phase built and why.

Every pull request a user would notice adds a line under *Unreleased*, in one of: **Added**,
**Changed**, **Fixed**, **Removed**, **Moving up** (what a project must do to move to this
version).

## [Unreleased]

Everything up to the first release: the engine as the roadmap's Phases 0–93 record it.

### Added

- macOS (Phase 100A1): the player and the editor have a Mac application menu (About, Hide,
  Quit, Minimize, full screen), and the editor's menus and hints name shortcuts as a Mac does
  ("Cmd+Shift+S"); preferences still store "Ctrl+", so they move between machines unchanged.
  Show All is Option+H on a Mac, where Cmd+H hides the application.
- macOS 26 is the oldest macOS supported: the engine, the C++ SDK and the games `ackee`
  builds all target it.
- Touch (Phase 100A14): multi-touch with pressure through `ackee_platform`, and the tap,
  double tap, long press, swipe, pinch and rotate gestures read from it.
- On-screen controls (Phase 100A15): virtual sticks (fixed or floating), buttons and swipe
  areas, each keeping its own finger, a stick reading as a gamepad stick does.
- Phone and tablet screens (Phase 100A16): sizes, densities and safe areas of reference
  iPhones, iPads and Android devices in every orientation, and orientation locks.
- Runtime permissions (Phase 100A19): the microphone, camera and notifications asked for
  through one API, never prompting twice, refused before the platform sees a request that
  `[permissions]` in `ackee.toml` gives no reason for.
- Heat and battery (Phase 100A12): a controller that lowers the render scale, then the mobile
  preset, then the frame rate as a device warms, and steps back with hysteresis; battery
  saver and a 30 fps mode.
- In-app purchases (Phase 100A25): one `Purchases` trait, a null store and an in-memory test
  store for a game's purchase flow.
- Render graph attachments (Phase 100A10): a pass declares its loads and stores, and
  `tile_audit` reports a store nobody reads or a load of something never written, the costs
  of a tile-based mobile GPU.
- Nightly and stable release channels, with prebuilt archives for Windows and Linux
  ([docs/RELEASING.md](docs/RELEASING.md)).
- `ackee --version` names the channel, commit and day of a released build.
- `ackee` from a downloaded build finds the engine in the directory above its `bin/`, without
  `ACKEE_ENGINE_ROOT`.
- ABI 1.53: `pad_steam_input(pad)` in both SDKs and as a graph node says whether Steam Input
  reads a pad, from the frame it connects, so a game can pick Steam's button prompts and leave
  that pad's bindings to Steam ([Input](docs/book/src/input.md#steam)).
- `nav_link(entity)` (ABI 1.53): a navigation link's two ends in the world, its kind, and
  whether it is switched on and joined to the navigation.
- `clock()` (ABI 1.53): the date and time, with `Clock` and `DateTime` in both SDKs. A run
  with a fixed step and a replay are given clocks that repeat.
- The `particle_density` graphics setting: a preset draws a share of every emitter's
  particles without changing the simulation; `keep_density` on an emitter keeps it whole.
  `ParticleEmitter`'s `max_particles` and `area` can be set with `set_field`.
- `Highlight`: an outline round an entity and everything under it that can show through
  walls, set by name like `Appearance` (`color`, `width`, `mode`, `fill`).
- `planar_reflection`: an entity whose plane mirrors the scene itself, for lakes, polished
  floors and mirrors (the Full tier).
- A game's window shows its `[package] icon` in the taskbar, the title bar and Alt+Tab while it
  runs, from a package and from `ackee run`, where it showed Windows' generic program icon
  ([Packaging](docs/book/src/packaging.md)).
- `[window.splash]` in `ackee.toml`: a picture, a line of text in the player's language and a
  progress bar on the window while the renderer builds its pipelines, from the moment the GPU is up until the game's first frame, so a
  slow first start no longer shows a blank window
  ([The startup splash](docs/book/src/rendering.md#the-startup-splash)).

### Changed

- The engine is open source under MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`),
  replacing the Ackee Engine License 1.0 and its royalty. The copyright holder is Ackee
  Technologies LLC.
- The repository is `Ackee-Game-Engine/Ackee-Game-Engine` on GitHub. Links to the old
  address redirect.
- Player settings are written crash-safely: to `<file>.tmp`, flushed and renamed over the old
  one, with a `.bak` copy kept from the last start, so a crash or power cut mid-write no longer
  wipes them and an unreadable file gives way to the backup.
- Settings of the machine (`scalability.*`, `ackee.backend` and a game's own `device.*` names)
  are kept in `device_settings.ron` beside `player_settings.ron`, so a cloud that syncs the
  player's settings no longer carries one machine's resolution, upscaler and ray tracing to
  another. Gameplay reads and writes them as before; an older file is split on the first start.
- Spawning a prefab parses its files once and keeps them until they change on the disk or a
  pack is mounted, where every spawn parsed them again; hot reload still sees every edit.

### Fixed

- macOS: Cmd+Q closes the window instead of ending the process, so the editor asks about
  unsaved changes and a game hears it as the close button.
- macOS: hot-reloaded modules are signed again ad hoc after they are copied, so a rebuilt
  library no longer kills the player on Apple silicon at load.
- An entity whose scale mirrors its mesh (a negative determinant, such as `(-1, 1, 1)`) draws
  as the mesh's mirror image rather than inside out: the same faces are culled, lit and
  normal-mapped, in every draw path, in ray-traced hits and in the voxel clipmap, and a
  physics triangle mesh keeps its solid side.

- Physics worlds stepped at once from several threads no longer wait for ever when there
  are as many of them as the engine has workers: steps take turns in the pool. One world
  stepped from one thread, which is every game, is unchanged. 2D physics was never affected.
- GPU-driven culling no longer drops what crosses the top or bottom edge of the frame (its
  frustum planes were not normalized), nor meshlets facing the camera on a stretched model (the
  normal cone is now tested in the mesh's own space); virtual geometry had the same faults.
- The Steamworks shim builds on Linux with g++.

# Changelog

What changed in each release of Ackee, for people making games with it. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org) as [docs/RELEASING.md](docs/RELEASING.md) sets out.
[docs/ROADMAP.md](docs/ROADMAP.md) is the fuller record of what each phase built and why.

Every pull request a user would notice adds a line under *Unreleased*, in one of: **Added**,
**Changed**, **Fixed**, **Removed**, **Moving up** (what a project must do to move to this
version).

## [Unreleased]

Everything up to the first release: the engine as the roadmap's Phases 0–93 and
the Apple half of Phase 100 (100A) record it.

### Added

- Cooking on the GPU is several times faster. Textures are made ready on the CPU's threads while the GPU
  compresses the ones before, a scene's sky-exposure bake no longer decodes every texture of every model,
  packs are hashed and compressed on every core and written once, and cooked images are kept across
  rebuilds of the engine that do not change how they are cooked. A pack is a little larger, by the room
  left for its index, and BC7 textures with no alpha differ in their last bits.

- `volumetric_clouds` takes `fly_through`: the deck is then marched against the scene, so that clouds
  hide what is behind them, are seen from above and close round a camera inside them, and the moon
  lights them at night. Off by default.
- Water seen from far away or high up is calmer than its pixels can show, takes the air's haze, and no
  longer shimmers.

- A foliage layer's `impostor` takes `level`, the level of detail it is baked from: the nearest makes a
  picture with leaves in it where the last, still the default, makes a blob.
- Foliage layers take `leaf`: sun through the leaves, shade inside the crown from the mesh's second
  UV set, plants that differ in colour, and the colour of the ground they stand on. Terrains take
  `ground_map`, a picture over the whole terrain that colours and shades its layers, and
  `far_scale`, which lays the layers larger in the distance, and `specular`, so that a low sun does
  not bleach grass. `sky_atmosphere` takes `brightness`, so that a computed sky can be as bright for
  its sun as a real one, and `volumetric_clouds` takes `billow` for deeper-cut clouds. All are off by
  default
  ([ADR 0163](docs/adr/0163-leaves-ground-maps-and-a-sky-as-bright-as-its-sun.md)).

- The console variable `r.hide` leaves parts of the scene out of a development build's frame (`grass`,
  `trees`, `impostors`, `terrain`, `meshes`, `sky`), to measure what each costs.

- `ackee run --pack` plays the game from its pack, as it ships, cooking first if an asset is
  newer than the pack; its saves stay where a loose run keeps them. `ackee cook --if-changed`
  makes the same check, in well under a second, before it cooks at all.

- `ackee doctor` and the editor's Upscaling card find NVIDIA's DLSS SDK on your computer without
  `DLSS_SDK` being set, and the doctor gives the command that sets it up, with your folders in it.
  Both now say when a file is missing (`nvngx_dlss.dll`, or a shim built without the SDK) where
  they said DLSS was there. Only these tools look; a game never searches a player's computer.
- macOS (Phase 100A1): the player and the editor have a Mac application menu (About, Hide,
  Quit, Minimize, full screen), and the editor's menus and hints name shortcuts as a Mac does
  ("Cmd+Shift+S"); preferences still store "Ctrl+", so they move between machines unchanged.
  Show All is Option+H on a Mac, where Cmd+H hides the application.
- macOS 26 is the oldest macOS supported: the engine, the C++ SDK and the games `ackee`
  builds all target it.
- `ackee package --target macos` (Phase 100A3) makes `<Title>.app`: modules linked in, an
  `Info.plist` from the new `[macos]` section of `ackee.toml` (`bundle_id`, `version`,
  `build`, `category`), an `.icns` from `[package] icon`, signed ad hoc or with
  `--sign <identity> [--entitlements file]` for the hardened runtime.
- `ackee package --target macos --notarize <keychain profile>` (Phase 100A24) has Apple
  notarize a Developer ID build, staples the ticket and checks it with Gatekeeper; a refusal
  fails the package with the issues from Apple's log. You store the credentials once with
  `xcrun notarytool store-credentials`; Ackee only names the profile.
- `ackee package --target macos --mac-app-store` (Phase 100A24) makes a sandboxed `.app` and
  its installer `.pkg` for the Mac App Store, with `--installer-sign <identity>` and
  `--provisioning-profile <file>`. Entitlements of your own must turn the App Sandbox on.
- Heat and battery on macOS and iOS (Phase 100A12): the window reads the thermal state and
  Low Power Mode once a second and lowers the resolution ceiling as the device warms (85%,
  70%, 50%), drops to 30 frames a second when it is critical or in Low Power Mode, and puts
  back what the game set once it cools. `ACKEE_THERMAL_STATE=serious` tries it without the
  heat.
- The mobile presets draw no motion blur and no more than 2.4 million pixels, and Mobile High's
  shadows have plain edges (Phase 100A23). A heavy scene no longer crashes as it starts on an
  iPad: no more than two frames are with the GPU at once.
- The third-person and top-down templates have on-screen controls on a phone or a tablet, and are
  held sideways (Phase 100A27).
- An iPhone holds 60 frames a second where it showed 40 (Phase 100A23): a window's image is taken
  once the frame is with the GPU.
- Volumetric fog costs an M2 about 1 ms a frame where it cost 50 (Phase 100A23), with the same
  picture, and phones and tablets draw it on a smaller grid.
- C++ games run on iPhone and iPad (Phase 100A27), from iOS 16.3, and C++ gameplay gives the
  Rust SDK's numbers to the last bit in debug and release builds on Apple's processors.
  `ackee parity --device` runs both languages there and compares their reports.
- `set_graphics("terrain_detail", 6.0)`: how far out a terrain keeps its finer levels, 3 by
  default as it was, so vehicles kilometres off stand on the ground rather than in it.
- `shore_foam` in a `*.water.ron` file sets how far the foam along a body's edge reaches, 0.6 m
  by default as it was; a narrower line is broken up by noise, for calm rivers.
- Triangles in the UI (ABI 1.58, [ADR 0160](docs/adr/0160-triangles-in-the-ui.md)):
  `ui_triangles` fills triangles from a list of points and a colour at each, blended across
  each triangle, clipped and drawn on world canvases like every other UI draw. In Rust, C++ and
  graphs.
- A thermal sight (ABI 1.57, [ADR 0159](docs/adr/0159-a-thermal-view.md)): `set_thermal_view`
  draws the frame by how warm things are, white or black hot, with a gain, noise and a sensor's
  resolution. An entity's `Heat` glows in it, fog and smoke are seen through, and emitters have
  `heat` and `blocks_thermal`. The Full tier only. In Rust, C++ and graphs.
- A game joins a server from its own menu (ABI 1.57,
  [ADR 0158](docs/adr/0158-joining-from-gameplay.md)): `net_connect(address, token)`,
  `net_disconnect`, `net_listen(port, open)` and `net_issue_token`, with `net_state` and
  `net_refusal` to show how it goes. A machine is its own again when the session is over. In Rust,
  C++ and graphs.
- A server's clients go where it goes ([ADR 0157](docs/adr/0157-scene-travel.md)): `scene_change`,
  `scene_load` and `scene_reload` on a server take every client along, with a loading screen, the
  terrain check and the same client ids, and `on_client_connected` is called in the new scene as
  each arrives. A client that joins goes to the scene the server is in. `[net] travel_timeout`
  says how long one may take. A client's own `scene_load` and `scene_reload` are refused while it
  is in a game.
- Painted trees fall (ABI 1.57, [ADR 0156](docs/adr/0156-trees-that-fall.md)): a foliage layer's
  `fell: Some((momentum: ...))` gives way to a body heavy and fast enough without stopping it;
  `terrain_fell_trees` fells them from gameplay, `terrain_tree_at` tells a tree from the ground
  and `terrain_trees_felled` says which started to fall. They topple, lie where they fell, and are
  the same on every machine of a networked game and in saves. In Rust, C++ and graphs.
- A game's own web server (ABI 1.56, [ADR 0155](docs/adr/0155-a-games-own-web-server.md)):
  `steam_web_ticket_request` and `steam_web_ticket_poll` give Steam's ticket for the Web API
  (`GetAuthTicketForWebApi`) as hex, for a server to check with `AuthenticateUserTicket`;
  `http_request` and `http_poll` send HTTPS off the game's thread (`http://` only to this
  machine, no redirects, 1 MiB each way, 15 seconds); and `net_client_steam_id` gives a host a
  connected client's Steam id as Steam's relay authenticated it. In Rust and C++. The Steam
  shim speaks interface 5: rebuild `ackee_steam` with the Steamworks SDK.
- A scope's lens (ABI 1.55, [ADR 0154](docs/adr/0154-a-scope-view.md)): `set_scope_view`
  shows the scene a second time from the active camera at a narrower field of view, in a circle
  over the frame, for rifle scopes that magnify inside the lens and nowhere else; `None` takes it
  away, and `has_scope_view` says whether the engine has the call. The Full tier only: elsewhere
  the call answers false. In Rust, C++ (`ackee::ScopeView`, `std::nullopt` to take it away) and
  graphs (Set Scope View, Clear Scope View).
- In-app purchases (Phase 100A25): `request_products`, `buy_product`, `restore_purchases`,
  `finish_purchase` and `next_purchase_event` in Rust, C++ and graphs. `[ios] purchases = true`
  puts the App Store behind them; `ACKEE_TEST_STORE` puts a test store there on any platform.
- Live link to a phone or tablet (Phase 100A21): `ackee run --device --live` sends the scenes,
  materials, textures, models and graphs you save to the running game, and the MCP tool
  `game.device` points the live `game.*` tools at it. A Rust or C++ game's graph modules are now
  in its iOS build.
- Plain materials draw about twice as fast on Apple's GPUs (Phase 100A23): they take a smaller
  forward shader with the same picture, which brings an iPhone 14 from 38 to 60 frames a second
  on Mobile Mid. `ACKEE_LEAN_FORWARD=off` turns it off. The sun's shadow and the reflections are
  each looked up once on every GPU.
- Permission prompts on iOS (Phase 100A19), mobile presets applied at start and stepped down by
  heat (Phases 100A9 and 100A12), and a game saved to the slot `background` as it leaves the
  screen (Phase 100A7).
- The phone's and tablet's own motion, haptics, orientation and keyboard on iOS (Phases 100A16
  and 100A17): `sensor` reads Core Motion's accelerometer and gyroscope, `haptic` plays
  UIKit's impacts, notifications and selection tick where the device has haptics (an iPad
  says it has none), `orientation` follows the window's scene and `set_orientation` turns it,
  and `lifecycle` reads the application's state. `samples/handheld_rust` logs all of it once a
  second on a device.
- An input method's composition on iOS (Phase 100A17): the Xcode project `ackee package
  --target ios` writes gets a text view that adopts `UITextInput`, so Japanese, Chinese and
  other input methods hand a game what they are composing (`input_composition`) as well as
  what is committed, and Delete and Return arrive as Backspace and Enter. Package an iOS game
  again to get it; an older project keeps the keyboard's committed text only.
- On-screen controls the player arranges (Phase 100A15): `touch.opacity`, `touch.size` and
  each control's `touch.stick<n>.x`/`.y` or `touch.button<n>.x`/`.y` are player settings an
  options screen sets, kept with the player's settings, and `touch.arrange` lets the player
  drag the controls into place.
- Device counters in traces (Phase 100A22): on macOS and iOS a trace follows the thermal
  state, Low Power Mode, the battery and the game's memory footprint against its budget (half
  of what the system lets it have), shown in `ackee trace info` and the editor's timeline; the
  log says when the footprint passes the budget. Traces are `ACKTRACE` version 2; version 1
  files still read.
- `ackee run --device` hands the game what follows `--`, runs it in its app's Documents,
  and copies files to and from it with `--push` and `--pull` (Phase 100A2); `ACKEE_LOG`,
  `ACKEE_RENDER_TIER`, `ACKEE_GRAPHICS` and the engine's other switches reach the game.
- `ACKEE_GPU_CAPTURE=<file.gputrace>` (with `MTL_CAPTURE_ENABLED=1`) writes a few frames of
  the GPU's work for Xcode's Metal debugger from a run Xcode did not start, on a Mac, the
  Simulator or a device, each render-graph pass a debug group (Phase 100A22).
- `ackee run --device` registers a device the team does not have yet, as Xcode's Run does: the
  device is the build's destination, with the Apple account signed in to Xcode.
- `ackee parity --device` draws each parity sample on an iPhone, an iPad or the Simulator and
  on this Mac, on the same tier, and checks the device's frame within a tolerance (Phase
  100A2).
- A macOS job in CI (Phases 100A4 and 100A6): clippy on a hosted Mac with an iOS check, the
  tests that need no GPU, the C++ SDK with Apple clang and Homebrew LLVM 18, the `.app` smoke
  run, and an iOS build from `ackee run --device` played in the Simulator.
- Frame pacing to the display on macOS and iOS (Phase 100A12): a frame rate limit below the
  display's rate waits for a `CADisplayLink`'s refreshes rather than the clock (macOS 14 and
  later, iOS), and on Metal each frame stays on screen the refreshes the limit gives it, so
  30 fps on a 60 Hz screen is two refreshes a frame instead of pairs of one and three.
  `ACKEE_DISPLAY_LINK=off` leaves the limit to the clock.
- `ackee doctor macos` and `ackee doctor ios [--remote <mac>]` (Phase 100A6) check a Mac, this
  one or one over SSH, for a build: the macOS and Xcode versions, the iOS SDKs, the Rust
  targets, free disk and memory (and how many compile jobs that memory allows).
- `ackee package --target macos|ios --remote <mac>` (Phase 100A6) builds on a Mac over SSH:
  the engine and project are copied up (rsync, or tar where there is none), the build runs
  with as many jobs as the Mac's memory allows, products stay on the Mac for the next build, and
  the `.app` or `.ipa` comes back with the log, the build time and its peak memory.
- iOS saves in the app container (Phase 100A7): a `SaveStore` per platform says where
  settings, saves and caches go. On iOS a mod or DLC pack that carries code (graphs or native
  libraries) is refused with the App Store's rule 2.5.2 as the reason; data packs load.
- GPU debug markers (Phase 100A22): each render graph pass is a debug group, so Xcode's Metal
  capture, RenderDoc and PIX show the frame by pass.
- Store screenshots (Phase 100A26): `ackee edit --screenshot ... --play N --device N --store`
  renders the game alone at the device's own pixels. The device list has the 13-inch iPad Pro,
  so both sizes App Store Connect asks for are there.
- The game runs on iOS (Phase 100A7): the player built as a static library starts, finds its
  pack in the app, keeps its saves and logs in the app's container and draws on the iPhone and
  iPad Simulator (Downlevel tier) and on an iPhone 14 (Full tier, A15), signed with Xcode's
  automatic signing. The generated Xcode project gives the app the UIScene the iOS
  27 SDK requires, and the game's window fills the screen without the status bar.
- On-screen controls declared in the input map (Phase 100A15): `touch_controls` places virtual
  sticks and buttons, standing for a pad's, inside the device's safe area, and the engine draws
  them over the game while the player plays by touch. On iOS the engine now reads the safe area
  (the notch or Dynamic Island, rounded corners and home indicator) from the window each frame,
  for these and for `safe_area()`; the generated Xcode project sets the window's controller
  again once it is on its scene, without which UIKit gave a landscape game the portrait
  insets. The platformer has an on-screen stick and jump button, takes a pad's left stick,
  d-pad and bottom face button, keeps its coin count inside the safe area, and is held
  sideways on iOS (`[ios] orientation = "landscape"`).
- `ackee run --device` and the editor's Play on Device (Phase 100A8): a development build on
  a connected iPhone or iPad or a simulator, packaged, built with Xcode, installed and launched
  from the Mac, with the game's log streaming back into the terminal or the editor's console
  until the game ends or the run is stopped. `ackee devices [--json]` lists what the Mac can
  reach. A device build is signed by Xcode for `--team`, `[ios] team` or `ACKEE_IOS_TEAM`, and
  a game with the placeholder bundle id runs as `dev.ackee.<name>.<team>`.
- The clipboard on iOS and iPadOS is UIKit's pasteboard, so gameplay's copies and pastes reach
  other apps; before, the player logged that it had no system clipboard and kept copies inside
  the game.
- Gamepads through Apple's GameController framework on macOS and iOS (Phase 100A17): DualSense,
  DualShock 4, Xbox, Switch Pro and MFi pads, with rumble and haptic pulses through the pad's own
  haptics, a DualSense's adaptive triggers and every pad's motion sensors. On a Mac, gilrs keeps
  the pads GameController does not read. `cargo run -p ackee_platform --example pads` prints
  what the engine sees of the machine's pads.
- ASTC in the cook (Phase 100A11, ADR 0134): `ackee package --target ios` cooks textures to
  ASTC 4×4, or 8×8 where a texture asked to be small keeps BC1's quality, with a pure-Rust
  encoder; a desktop cook is unchanged. The renderer reads ASTC where the GPU has it and
  decodes it where not.
- `[package] app_icon` (Phase 100A26): one square PNG of 1024 pixels or more, from which the
  macOS `.icns` (16 to 1024 pixels, 1x and 2x) and the iOS and iPadOS icon set are made.
- Mobile presets (Phase 100A9): Mobile Low, Mid and High in `ackee_render::mobile`, and
  `content/devices.ron`, which picks one from the GPU and memory of a phone or tablet.
- Touch (Phase 100A14): multi-touch with pressure through `ackee_platform`, and the tap,
  double tap, long press, swipe, pinch and rotate gestures read from it.
- Touch in the input map (Phase 100A14): `Gesture(...)` bindings, on-screen controls that a
  map's pad bindings read, `InputDevice::Touch`, and touches in input recordings (format 8).
- ABI 1.54 (Phase 100A20, ADR 0135): touch and the phone from gameplay code. The fingers and
  gestures in UI units, the safe area, orientation and its lock, the accelerometer and gyroscope,
  haptics, permissions and whether the app is in front, in both SDKs and as graph nodes under
  Input / Touch and Platform / Mobile. On a desktop they answer as a desktop. The SDKs'
  `InputDevice` has `Touch`.
- The editor's device preview (Phase 100A18): Show → Device plays the Game view inside an
  iPhone, an iPad or an Android phone or tablet, with its notch and safe area drawn, the mouse
  as a finger (Option for two, to pinch and turn) and the device turned within the game's lock.
- The book's "Apple and Android" part, with a chapter on phones and tablets, and the frame-time,
  memory and size budgets for the iPhone 14, the iPad Pro and the MacBook Pro in `docs/perf.md`
  (Phase 100A28, ADR 0138).
- On-screen controls (Phase 100A15): virtual sticks (fixed or floating), buttons and swipe
  areas, each keeping its own finger, a stick reading as a gamepad stick does.
- Phone and tablet screens (Phase 100A16): sizes, densities and safe areas of reference
  iPhones, iPads and Android devices in every orientation, and orientation locks.
- Runtime permissions (Phase 100A19): the microphone, camera and notifications asked for
  through one API, never prompting twice, refused before the platform sees a request that
  `[permissions]` in `ackee.toml` gives no reason for.
- Pipelines warmed before play (Phase 100A13): `ackee_player --record-pipelines` writes the
  pipelines a level built in play to `<scene>.pipelines.ron`, which every run that loads the
  level builds first; `Renderer::pipelines_built_since_load` counts what a frame still built.
- Heat and battery (Phase 100A12): a controller that lowers the render scale, then the mobile
  preset, then the frame rate as a device warms, and steps back with hysteresis; battery
  saver and a 30 fps mode.
- In-app purchases (Phase 100A25): one `Purchases` trait, a null store and an in-memory test
  store for a game's purchase flow.
- Render graph attachments (Phase 100A10): a pass declares its loads and stores, and
  `tile_audit` reports a store nobody reads or a load of something never written, the costs
  of a tile-based mobile GPU.
- `ackee package --target ios [--simulator]` (Phase 100A5) makes an Xcode project for one
  universal iPhone and iPad app around the player built as a static library, with
  `Info.plist` from the new `[ios]` section (`bundle_id`, `version`, `build`,
  `deployment_target`, iOS 16 by default, `orientation`, `team`) and `[permissions]`, a black
  launch screen and the `[package] app_icon` icon set.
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
  particles without changing the simulation; `keep_density` on an emitter, or a
  `KeepDensity` module in an effect, keeps it whole.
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
- Apple MetalFX on the Downlevel tier, by the graphics setting `spatial_upscaler` (2), and FSR 1
  there without TAA before it (1): on an iPhone 14 that TAA cost 8 ms a frame.
  `upscaler_available_metalfx` says whether the device has it; the Simulator does not.

### Changed

- A foliage layer whose leaves let light through casts its shadow from one side of each card, which is the
  same shadow for about half the work.
- Forests and crowded scenes draw faster, with the same picture. Distant trees drawn as impostors are
  dropped where nearer ones hide them before they are lit (on Vulkan before their shader runs at
  all, in the depth pre-pass too, which in a wooded view halves it); the sun's cascades leave out the foliage whose shadows cannot fall into the view, as they
  did meshes; foliage is picked on the worker pool; plants too far away for their meshes are no
  longer handed to the GPU to be culled, which is timed as the pass `foliage cull`; and materials
  that say the same thing, as the parts and levels of detail of one model often do, are drawn as
  one.
- The sun's soft shadows take eight taps rather than twenty-four where their edge is no more than a
  texel and a half wide to a side, and the procedural sky keeps the two tables that depend only on the
  air until it changes.
- A glTF's images kept in files beside it are read as material textures, once a file, and not
  kept in the model (ADR 0161): a game whose models share 4096-pixel sheets -- every part and
  level of detail of a vehicle -- held each sheet decoded once per file naming it, 40 GB in a
  24-vehicle battle, and now holds none. Such an image now takes its texture group and settings
  file when loaded loose, as it did from a pack. Colliders, fracture and soft bodies read a
  model's triangles without its images.
- A loose texture that streams under a texture budget reads itself again for its levels instead
  of keeping them in RAM (ADR 0161).
- The render asset cache lets go of a model nothing has asked for in 3,600 frames, rather than
  keeping every model a scene ever spawned until the scene changes; it is imported again if
  spawned again. `ackee_player --memory-report <file>` writes the memory report without a trace.
- `ackee cook` writes the pack as it goes, a batch of files at a time, and cooks an image file a
  model names once for every model naming it: a 3.4 GB project that needed more than 43 GB to
  cook needs a few. An image file only glTFs name is left out of the pack ("cooked into the
  models that name it"); the models carry it cooked. A pack's data is in cook order, not name
  order.
- The memory report a `--profile` run writes (`trace.memory.json`) has the process's working set
  and commit charge on Windows, what the render asset cache holds and what streamed textures
  keep on the CPU.
- The cook's derived-data cache stores an entry's data over 64 KiB once by its contents: a
  project whose models share their textures kept a copy a model (74 GB of cache for an 8.4 GB
  pack). Caches from before are read as misses.
- The geometry arena grows by half again what it needs rather than to the next power of two,
  and the GPU allocator takes blocks of 32 to 128 MiB rather than 128 to 256: a 24-vehicle
  battle left 0.8 GB of video memory allocated and unused, which Windows also charges to the
  process's commit.
- The surface state of a level with weather costs 7 microseconds a tick in settled dry weather,
  where it cost 6.7 milliseconds, on servers too: ground that has not changed is not read again
  and cells nothing can change are not stepped. The state and its hash are the same bit for bit.
- A game's window builds its renderer's pipelines on a thread of its own, with the startup
  splash showing, so the window keeps answering through a cold start: iOS no longer ends a
  game whose first launch compiles its shaders for longer than it allows, and a desktop no
  longer calls the window hung.
- macOS: a game's saves, settings and caches live under `~/Library/Application Support/<game>`
  and `~/Library/Caches/<game>`, where macOS applications keep them.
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
- Fixed colliders that stay where they are cost next to nothing in a physics step or a character
  move, which both looked at every collider in the level before: with 10,000 of them a step
  went from 0.68 ms to 0.06 and a character's move from 0.33 ms to 0.01. Simulations are the
  same to the bit.

### Fixed

- On Windows a game whose window was covered, or taken for covered, could fall to 64 frames a second:
  its waits went by the coarse 15.6 ms timer. The player asks for a fine one and to keep it.
- A plant over wet ground is only as wet as the rain makes it. Trees on the shore of a water body read
  the shore's wetness up to their crowns, which flashed white and blue as mirrors of the sky.
- A surface whose `specular` is turned down under half no longer mirrors all the light at a grazing angle:
  a matt field or a leaf turned white towards a low sun. Every other material is as it was.
- A `render_scale` set together with the upscaler it is for, as a game putting its saved settings back
  does, is kept; it was lost to the quality mode's own scale.
- The `AgX` tonemapper's picture was encoded twice, which turned its shadows and middle tones pale: middle
  grey came out at 187 of 255 where it is now 128. A scene that uses it comes out darker and with more
  contrast; raise `compensation` by about half a stop and take out any `contrast` that made up for it.
- Foliage whose cards hold a triangle each way round drew half its leaves with their normals turned
  from the light, black in full sun, when the graphics setting `depth_reuse` was on, and baked its
  impostors the same way. It now draws the faces its material asks for in every pass, which is also
  half the triangles.

- A game playing from its pack has its particle effects: effect files (`*.fx.ron`) and effect
  graphs were read from the disk, not the pack.
- A `--gpu` cook no longer hangs: a GPU tool job's CPU half could pick up another task that
  waited for the GPU the job held. `ackee_core::tasks::inline` runs a body's parallel work on
  the calling thread, and GPU tool jobs run inside it.

- A UDP server that stops tells its clients, rather than leaving them to time out.
- A packaged game loads another scene out of its pack: `scene_load` and `scene_change` looked for
  the file on the disk only.
- A game whose `[window]` mode is fullscreen shows on an iPhone or iPad: it ran with the screen
  black, in a window of the desktop's size.
- A Rust game that takes the SDK from git links into an iPhone, iPad or Mac app: the player had a
  second copy of the SDK, and Cargo refused the two.
- A device that starts warm keeps the render scale and frame rate limit the game sets as it loads;
  the heat control put the engine's back over them.
- Touches in a replay press the on-screen controls (Phase 100A14); they were read a step too
  early and pressed nothing.
- A run without a window (`--screenshot`, `--simulate`, `--capture`) on an iPhone or iPad no
  longer ends in Metal's `Failed to allocate IOGPUDeviceShmem`: an offscreen frame waits for
  the GPU to finish the one three before it, and on iOS such a run keeps a plain window up so
  the app is the one in front (Phase 100A2).
- The Rust demo builds again with ABI 1.54's touch input: a player on a touch screen is shown
  the pad's controls, as the C++ demo shows them.
- Metal on Apple silicon (Phase 100A2) draws the frames the other backends draw: meshlets use
  the compute cull rather than wgpu's mesh shaders, which drew models missing on an M2;
  texture streaming's feedback keeps the early depth test; and a level-of-detail crossfade
  decides its dither before the shading, where the M2's compiler sometimes drew the finer level
  whole and the coarser one not at all.
- A GPU with too few sampled textures a shader stage for the Full tier (32), or without cube
  map arrays or comparison samplers, runs the Downlevel tier instead of failing to build the
  forward pass; the iOS Simulator's GPU is one.
- A Downlevel device without indirect draws no longer refuses the forward pass's draw buffer.

- C++ SDK: `ackee/data.hpp` includes `<iterator>`, so modules build with Apple clang's libc++.
- C++ SDK: `ackee::strings::parse_float` builds with libc++ before 20 (Homebrew's LLVM 18),
  which has no floating-point `std::from_chars`, by parsing with `strtof_l` in the C locale.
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

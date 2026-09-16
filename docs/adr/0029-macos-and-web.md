# ADR 0029: macOS and the web

- **Status:** Accepted
- **Date:** 2026-09-16

## Context
Phase 11 takes the engine to two platforms it was written for but never ran on: macOS, where
the toolchain and the application shell differ from Windows and Linux, and the web, where three
of the engine's assumptions simply do not hold.

- **No dynamic loading.** Gameplay modules are libraries the host loads at runtime (ADR 0006).
  A wasm binary cannot load one.
- **No file system.** Content packs are files a game opens, and saves are files it writes. A
  page has neither.
- **No threads, and no UDP.** A single-threaded wasm build has no audio thread, and a browser
  cannot open a socket. GPU handles in that build are `Rc`-based and so neither `Send` nor
  `Sync`, while the world requires both.

macOS is milder: it needs the Mac application shell (a bundle, an icon, the menus the system
owns, signing), and one thing that is not cosmetic at all — a dylib must carry a valid code
signature to be mapped on Apple Silicon, which the hot-reload path walks straight into.

## Decision

### macOS
- **Hot reload signs its copies.** The script host already shadow-copies a module library before
  loading it, so the original can be rebuilt. Every copy is now re-signed ad hoc (`codesign -s -
  -f`) before it is loaded. A failure warns and lets the load report what dyld says.
- **`ackee package --target macos` writes a `.app`.** The player goes in `Contents/MacOS`;
  `game.toml`, the pack, graph modules and the module library go in `Contents/Resources`, so the
  launcher config and the paths it names stay together. A bundled player finds its config
  through `launcher_beside`, which looks next to the executable and then in `../Resources`.
- **The icon is written here, not by `iconutil`.** `.icns` is a container of PNGs for the sizes
  this needs, so the CLI writes it directly and packaging needs no Apple tooling.
- **Signing refuses a loadable module.** `--sign` uses the hardened runtime, which notarization
  requires and which validates libraries: a module signed separately fails to load *after*
  shipping. So packaging refuses that combination and points at `--static`, or at an
  entitlements file granting `com.apple.security.cs.disable-library-validation`.
- **`[macos]` in `ackee.toml`** carries the bundle identifier, version, category, minimum system
  version and icon, all with defaults. `--universal` builds both architectures and joins them
  with `lipo`.
- **Saves and caches follow the platform:** `~/Library/Application Support/<game>/saves` and
  `~/Library/Caches/<game>`.

### The web
- **Modules are linked in.** A web build is `--static` by another name: `ackee package --target
  web` generates a `cdylib` crate that depends on the gameplay module and calls
  `ackee_player::web::start`, builds it for `wasm32-unknown-unknown`, and runs `wasm-bindgen`.
  `ackee_script_host` puts loading and hot reload behind its `dynamic-modules` feature; without
  it, a load attempt fails with a message that says so.
- **Saves go through a store, not a path.** `SaveStore` has `read`, `write`, `remove` and
  `slots`. Native games get `DirectorySaveStore` (the file per slot they always had), tests get
  `MemorySaveStore`, and the browser gets `IndexedDbSaveStore`. Gameplay code is unchanged.
- **IndexedDB is mirrored in memory.** The save API is synchronous and IndexedDB is not, so the
  store reads every slot once at startup, answers reads and writes from memory, and writes back
  on later turns of the event loop. Failed writes are counted, since nothing is waiting to be
  told; a browser that refuses IndexedDB (a private window, blocked site data) falls back to
  saves that last as long as the tab.
- **The pack arrives over HTTP.** `vfs::http` fetches the `.ackpak` with progress and mounts it
  where a local pack would go, so asset paths never change.
- **GPU handles live in the world's non-`Send` storage**, which ADR 0010 added for exactly this.
  `World::insert_platform_resource` and its siblings put a resource in the ordinary map where the
  platform allows it and the non-`Send` map where it does not, and the engine reaches the
  `Renderer` through them. The alternative, wgpu's `fragile-send-sync-non-atomic-wasm`, would
  have marked handles `Send` that are not, and left the claim resting on nothing but the current
  shape of the engine.
- **Audio starts on a gesture.** kira runs on the main thread, and the manager is created inside
  the first pointer, key or touch event's turn of the event loop, because an `AudioContext`
  created earlier is suspended. Sounds before that are recorded and not heard.
- **Tiers are asked for, not read from the environment.** `render::request_tier` and
  `request_backends` replace `ACKEE_RENDER_TIER` where there is no environment; the player reads
  `?tier=`, and `webgl2` selects both the Downlevel tier and wgpu's GL backend, since WebGL2 is
  a different backend rather than a setting.
- **Browser transports are the same netcode connection.** `WebClient` connects over WebTransport
  where the browser has it and WebSocket where it does not (Safari). On the server,
  `UdpServerConfig::websocket` adds a WebSocket listener to the same netcode server, so native
  and browser clients share one session; the sockets are numbered, native 0 and WebSocket 1.

## Consequences
- **A web build is a separate package**, `dist/<name>-web/`, built by cargo, wasm-bindgen and
  (when installed) wasm-opt. The wasm-bindgen CLI must match the crate version the engine builds
  against; the CLI records that version and names it when the tool is missing or mismatched.
- **A page needs a server**, so `ackee serve` exists: one directory, the right media types, and
  a re-package when a source file changes. It is a development tool and not meant to face a
  network.
- **`ackee_net`'s transports are per target.** `udp` is native, `web` is wasm32, `web-server` is
  the native side of the browser transport. A crate that wants a transport now says which.
- **The C ABI's structs are pointer-sized.** `AckeeString` and `AckeeArray` are 16 bytes where
  pointers are 64-bit and 12 on wasm32. Host and module share one binary on the web, so they
  agree either way, but the SDK's layout checks are now written against the pointer size.
- **WebSocket is not a datagram transport.** Everything works over it, but a lost packet holds
  up the ones behind it, so an "unreliable" channel is no longer unreliable. It is the fallback,
  not the default.
- **Code that runs on both platforms must reach the renderer through `platform_resource`**, not
  `resource`. Native-only code (the editor, most tests) can use either, since on native they are
  the same map.
- **Still open:**
  - **C++ gameplay modules for the web.** They need the wasi-sdk toolchain to compile to wasm
    objects and link into the player.
  - **Graph modules on the web.** A graph module is a directory the host enumerates with
    `read_dir`, and a page has no directory to read: the files would have to be listed in
    `game.toml` and loaded through the VFS first.
  - `--target web` refuses both, with the reason.
  - **The WebTransport *server*.** The client is written; the server needs certificate handling
    (self-signed certificates and their hashes for development).
  - **The browser-side test jobs** — Playwright over both tiers, and a browser client playing a
    scripted match against a native server — which need a browser in CI, and entry points in the
    player for `?replay=`, `?frames=` and `?report=`.

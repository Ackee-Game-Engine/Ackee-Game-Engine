# macOS and the web

The same project ships to a Mac as an application bundle and to a browser as a page. Both are
`ackee package` with a `--target`, and neither changes your gameplay code.

## macOS

```bash
target/debug/ackee package my_game --target macos
```

```text
my_game/dist/my_game/
  My Game.app/
    Contents/Info.plist              identifier, version, icon, minimum macOS
    Contents/MacOS/my_game           the player
    Contents/Resources/game.toml     how the player starts the game
    Contents/Resources/my_game.ackpak
    Contents/Resources/AppIcon.icns
```

The bundle is named after the window title, and everything but the executable lives in
`Contents/Resources` — including the gameplay module, so `game.toml` and the paths it names stay
together. Double-click it, or `open "My Game.app"`.

Settings come from `[macos]` in `ackee.toml`, and all of them have defaults:

```toml
[macos]
bundle_id = "com.example.my-game"   # default: com.ackee.<name>
version = "1.0"
category = "public.app-category.games"
minimum_system_version = "11.0"
icon = "assets/icon.png"            # square PNG; default: the Ackee mark
```

Set `bundle_id` before you release: it is how macOS (and Apple's notary service) knows your app,
and the default is a placeholder you don't own.

### Signing and notarization

```bash
target/debug/ackee package my_game --target macos --static --sign "Developer ID Application: You (TEAMID)"
```

Signing turns on the **hardened runtime**, which notarization requires. The hardened runtime
also validates libraries: a process may only load code signed by the same team, so a game that
loads its gameplay module as a library will fail to start on a player's machine. Packaging
refuses that combination rather than letting you find out after shipping. Use `--static`, which
links the module into the player — or, if you must ship a loadable module, pass
`--entitlements` with a file granting `com.apple.security.cs.disable-library-validation`.

Notarization is a separate step, with your own credentials:

```bash
ditto -c -k --keepParent "My Game.app" MyGame.zip
xcrun notarytool submit MyGame.zip --apple-id you@example.com --team-id TEAMID --password <app-password> --wait
xcrun stapler staple "My Game.app"
```

`--universal` builds for Apple Silicon and Intel and joins them with `lipo` (it needs
`--static`, and both targets installed: `rustup target add x86_64-apple-darwin`).

Saves go to `~/Library/Application Support/<name>/saves`, and the engine's pipeline cache to
`~/Library/Caches/<name>`.

### Hot reload on Apple Silicon

Nothing to do: arm64 requires every library to be signed, so the engine re-signs its own copy of
your module ad hoc each time it loads one. `ackee build` in another terminal reloads as usual.

## The web

```bash
target/debug/ackee package my_game --target web
target/debug/ackee serve my_game
```

```text
my_game/dist/my_game-web/
  index.html            a full-window canvas and the script that starts the game
  my_game.js            the wasm-bindgen glue
  my_game_bg.wasm       the engine, your module and the player in one binary
  my_game.ackpak        the cooked assets, streamed by the page
  game.toml
```

`ackee serve` packages the project and serves it at <http://127.0.0.1:8000/>, re-packaging when
a source file changes (`--no-watch` turns that off, `--port` and `--host` move it). A web build
cannot be opened from the file system: modules, `fetch` and WebGPU all need an origin.

You need two things installed once:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <the version ackee prints>
```

The wasm-bindgen CLI must match the version the engine builds against. `ackee` prints the exact
version if the tool is missing or mismatched — a mismatch is the usual cause of a page that
loads and then throws. `wasm-opt` (from binaryen) is used when it is on the `PATH` and skipped
with a note when it is not.

### What differs in a browser

- **Modules are linked in.** A web build is always what `--static` does natively. Rust projects
  package today. C++ modules need the wasi-sdk toolchain, and graph modules are read from a
  directory, which a page doesn't have; `ackee package --target web` refuses both and says why.
- **Saves go to IndexedDB**, one database per game. In a private window, or with site data
  blocked, the game still runs and saves last as long as the tab; the console says so.
- **The pack is downloaded** before the game starts, and the page's loading text shows how far
  along it is.
- **Audio starts at the first click or key press.** Browsers do not let a page make noise before
  the player has interacted with it, so anything played before then is silent.
- **The mouse is captured when the canvas is clicked**, which is the only moment a browser lets
  a page ask. Escape gives it back.
- **The editor does not run in a browser.** Build and edit natively, ship the page.

### Tiers

The web has two rendering tiers, and the page picks one:

| URL | Tier | What it means |
|---|---|---|
| (none) | whatever the browser has | WebGPU means Full, otherwise WebGL2 means Downlevel |
| `?tier=webgpu` | Full | compute shaders, storage buffers, clustered lighting on the GPU |
| `?tier=webgl2` | Downlevel | no compute, CPU-binned lights, baked GI |

`?tier=webgl2` is how you check that your game still looks right on the lower tier without
finding a machine that has only WebGL2.

### Networking from a page

A browser cannot open a UDP socket, so a web build connects over **WebTransport** where the
browser has it and falls back to **WebSocket** where it does not (Safari today). Run the
dedicated server with both endpoints:

```bash
my_game_server --listen 0.0.0.0:7777 --listen-web 0.0.0.0:7778
```

Native and browser players join the same session, with the same tick and the same ids. WebSocket
is a fallback rather than an equal: it is ordered and reliable, so a lost packet holds up the
ones behind it and an "unreliable" channel stops being unreliable.

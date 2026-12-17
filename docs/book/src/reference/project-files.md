# Project files

## `ackee.toml`

Every project has one at its root.

```toml
[project]
name = "blaster_rust"      # letters, digits and _; component types are addressed as name.Type
language = "rust"          # "cpp", "rust", or "graph" (graphs only: no module library)
dlss_project_id = "3b1f9a52-7c4e-4d0b-9e8a-5f2c6d1e0a47"  # this game's id for NVIDIA's
                           # driver when it upscales with DLSS; `ackee new` writes a fresh one.
                           # Optional: without it the game uses the id every such Ackee game
                           # shares. See the upscaling chapter.
title = "Ackee Blaster"    # what the Ackee Launcher lists the project as; any text. Without
                           # it the window's title stands in, and then the name.
description = "Fly, shoot rocks, don't get hit."   # a line or two for the launcher's list
engine = "0.1.0"           # the version of the engine that last saved the project. `ackee
                           # new` writes it; it is a note, and nothing refuses a project by it.

[game]                     # a scene-based game
scene = "../blaster_assets/level.ron"   # relative to this file
input = "../blaster_assets/input.ron"
save_version = 0           # written into every save slot; save_peek(slot, "@version") reads it

[window]
title = "Ackee Blaster (Rust)"          # default: the project name
width = 1280
height = 720
vsync = true
hdr = "off"                # or "auto": present to an HDR surface where the display offers one
close_on_escape = true     # false for a game with a pause menu of its own, which then offers quitting
frame_generation = false   # present a generated frame between every two rendered ones (the
                           # windowed player only); see the upscaling chapter
low_latency = "off"        # or "on" or "boost": NVIDIA Reflex in the windowed player, where
                           # the GPU has it; see the NVIDIA Reflex chapter
dynamic_resolution = false # or true, or { budget_ms = 16.6, min = 0.5, max = 1.0 }: move the
                           # render scale between min and max (0.25 to 2) to hold budget_ms of
                           # GPU time a frame, in the windowed player outside a replay only;
                           # true takes those defaults, and a table turns it on unless it says
                           # enabled = false
pipelined_rendering = true # draw each frame on a render thread while the next is simulated
                           # (the windowed player only); false waits for the draw
backend = "auto"           # or "vulkan" or "dx12" ("d3d12" too): the GPU backend the windowed
                           # player renders with. auto is Vulkan on Windows (ADR 0066) and wgpu's
                           # choice elsewhere; a device that will not come up falls back to the
                           # other, then GL. A player's choice from the game's options (backend by
                           # name) overrides it from the next start; WGPU_BACKEND overrides both.
mode = "windowed"          # or "borderless_window" (no borders, at width x height, centred),
                           # "borderless_fullscreen" (over the monitor at the desktop's display
                           # mode) or "fullscreen" (exclusive: starts at the desktop's display
                           # mode, which the game's options change). The windowed player only;
                           # a game changes it while it runs with set_window_mode (ABI 1.20)
monitor = 0                # the monitor it opens on, from 0; left out, the platform's choice

[window.splash]            # optional: what the window shows while the renderer builds its
                           # pipelines, until the game's first frame (the windowed player only)
image = "../blaster_assets/ui/splash.png"   # relative to this file, inside the scene's
                           # directory so that it is packaged; left out, the background and bar
background = "#000000"     # the window behind everything, #rrggbb in sRGB
track = "#303030"          # the progress bar's empty track
fill = "#e6e6e6"           # the bar's filled part
progress_end = 1.0         # how far along the bar the renderer's build takes it, 0 to 1. A game
                           # that loads on behind a copy of the splash fills the rest; see
                           # "The startup splash" in the rendering chapter
text = "Preparing shaders..."   # the line above the bar: a key in strings/<locale>.ron, in the
                           # language the game was last in; left out, no line
font = "../blaster_assets/fonts/Title.ttf"   # what it is drawn in, found as the image is; the
                           # [ui] fonts stand behind it for the letters it lacks
text_color = "#e6e6e6"

[engine]
threads = 8                # engine worker threads; omitted, available parallelism minus one.
                           # ACKEE_THREADS overrides it; 1 runs the engine single-threaded.

[physics]
deterministic = false      # cross-platform deterministic physics (needs a matching player)

[physics.layers]           # collision layers; see the physics chapter
names = ["player", "enemy", "pickup"]
ignore = [["player", "pickup"], ["enemy", "enemy"]]

[net]                      # networked play; see the networking chapter
tick_rate = 60             # server simulation ticks per second: the fixed step (1 to 240)
snapshot_rate = 30         # snapshots per second sent to each client, at most tick_rate
port = 7777                # the server's UDP port
max_clients = 16           # 1 to 1024
rejoin_grace = 30          # seconds a dropped client's seat is kept; 0 lets it go at once
voice_chat = false         # open players' microphones for voice chat
host_migration = false     # a listen server's clients carry the game on when its host leaves
travel_timeout = 60        # seconds a client may take to load the scene the server moves to

[cook]
compress_textures = true   # BC7/BC5 material textures in packs (ASTC in an iOS one); false keeps
                           # RGBA8 mips
quantize_meshes = true     # snap character meshes onto the cooked format's 16-bit grids
compress_animations = false # drop animation keys nobody can see; off by default, see below
stream_textures = true     # split material textures of stream_min_size and up for streaming
stream_min_size = 256      # texels on the larger side

[tools]                    # where heavy tool work runs; see "GPU tools"
device = "auto"            # "gpu" or "cpu"; --gpu and --cpu on a command override it
verify = false             # run the GPU and the CPU both and fail where they differ (--verify)

[demo]                     # projects without [game]: components for the demo cube
components = ["Rotator"]

[[graphs]]                 # graph modules, loaded after the project's module in this order
name = "vault"             # module name; graph components are addressed as vault.File
dir = "../graph_interop_assets/graphs"  # relative to this file
```

The editor's Project Settings dialog rewrites `[game]`, `[physics.layers]`, `[window]` and
`[graphics]` and keeps everything else, including comments.

Other tables are described where they matter: `[graphics]` in
[`ackee new`](cli.md#ackee-new), `[render]` in [Rendering](../rendering.md), `[audio]` in
[Audio](../audio.md), `[cvars]` in [The console](../console.md), and `[texture_groups]` and
`[cook] small_textures` in [Textures and meshes for small cards](../small-cards.md).

### `[cook]`

`quantize_meshes` only touches **character** meshes — the ones with morph targets or more than
four influences per vertex. It is most of what makes a character small, and every other mesh is
stored bit for bit as it always was, so leaving it on costs nothing a robot or a crate notices.

`compress_animations` is the one that defaults to **false**. It drops the keyframes a clip can
be rebuilt from within half a millimetre and a twentieth of a degree, which is below what a
player sees on a character a metre from the camera — but it is still lossy, and `ackee parity`
compares a packaged run against a loose-file run *byte for byte*. A clip with fewer keys samples
to a slightly different pose, so turning this on for every project would fail that comparison
for every sample that ships. Turn it on when an hour of animation is costing more than the
half-millimetre is worth, and expect `ackee parity` to disagree with the loose files afterwards.

`incremental` (on by default) keeps what each asset cooked to in a derived-data cache under
`target/ackee-cook-cache/ddc` and cooks only what changed; `shared_cache` names a directory shared
with other machines (a network drive), read when the project's own cache misses. See
[the incremental cook](../packaging.md#the-incremental-cook).

The **asset directory** is the scene's directory. Paths in scenes and prefabs, and the paths
gameplay code passes to `spawn_prefab`, `play_sound` or `ui_image`, are relative to it. The
input map must be inside it for the game to be packaged.

### `[assets]`

The asset database's rules (Phase 73e), checked by the cook, `ackee assets validate` and the
editor's Problems panel. Every key is optional; the defaults are shown.

```toml
[assets]
validation_errors = false   # true fails the cook on a broken rule instead of warning
texture_max_size = 8192     # the largest side of any texture, in texels; 0 for no limit
lod_triangles = 100000      # more triangles and no levels of detail is reported; 0 never
require_licence = true      # an asset from outside the project must say its licence

[assets.texture_groups]     # texture limits by folder; the longest folder that holds one decides
"ui" = 2048

[assets.naming]
lowercase = false
no_spaces = false

[assets.naming.patterns]    # file-name patterns by asset type, `*` for anything
texture = "t_*"
```

The types are the content browser's in lower case with underscores: `texture`, `material`,
`model`, `scene`, `prefab`, `sound`, `physics_material`, `animation_graph` and so on. See
[asset checks](../packaging.md#asset-checks).

### `[package]` and `[platform]`

```toml
[package]
icon = "art/game.ico"        # written into the Windows executable by `ackee package`, and
                             # the running window's icon in the taskbar (`ackee run` too)
app_icon = "art/icon.png"    # a square PNG of 1024 pixels or more: the iPhone and iPad app icons,
                             # and the macOS one, ahead of `icon`
[[package.chunk]]            # `ackee package --chunk`: content split into packs of its own
name = "music"
files = ["music/**"]

[platform]
steam_app_id = 480           # Steam, where the shim and Steam are there (480: Valve's test app)

[steam]                      # `ackee package --steam`: SteamPipe's build scripts (Phase 69d)
depot_id = 481               # default: the app id plus one
branch = "beta"              # the beta branch a build is set live on; never "default"
```

With a `steam_app_id`, `ackee package` also carries the Steam shim and Valve's library when
this installation has them. See [Packaging](../packaging.md#shipping-to-steam) and
[Platform services](../platform-services.md#shipping-on-steam).

### `[macos]`, `[ios]` and `[permissions]`

What `ackee package --target macos` and `--target ios` say about the game. Every key is optional.
See [macOS, iPhone and iPad](../macos.md) and [Phones and tablets](../mobile.md).

```toml
[macos]
bundle_id = "com.studio.blaster"   # default com.example.<name>, which no store takes
version = "1.2.0"                  # what players see; default "1.0"
build = "42"                       # default "1"
category = "public.app-category.action-games"   # default public.app-category.games

[ios]
bundle_id = "com.studio.blaster"   # these three as in [macos]
version = "1.2.0"
build = "42"
deployment_target = "16.0"         # the oldest iOS; the default, and the lowest (16.3 in C++)
orientation = "any"                # or "portrait" or "landscape"
team = "ABCDE12345"                # the Apple developer team that signs the app
purchases = false                  # true builds in the App Store's in-app purchases
remote_jobs = 2                    # compile jobs on a `--remote` Mac; default from its memory

[permissions]                      # the reason the player is shown; without one, never asked for
microphone = "Voice chat with your team"
camera = "Scan a friend's code"
notifications = "Tell you when a match is ready"
```

### `[tools]`

`auto` puts a task on the GPU only where its GPU path gives the CPU's bytes, so a default cook
packs the same bytes on every machine, GPU or not. `gpu` also takes the paths that are only
close (block compression, within a stated PSNR), and changes the pack's hashes. See
[GPU tools](../gpu-tools.md).

### `[mcp]`

What an assistant connected through `ackee mcp` may do in this project.

```toml
[mcp]
allow = ["read", "edit", "code", "build", "run"]
```

`read` looks at the project, `edit` changes scenes and assets, `code` reads and writes the
source tree, `build` runs the compiler and the packager, `run` runs the game, `live`
drives an editor you have open, and `network` reaches the internet (searching and downloading
from the free asset libraries). The default is the list above — everything but `live` and
`network` — so a server never takes hold of a window or contacts anything unless the project
says it may. `ackee mcp --allow` (and
`ackee edit --mcp --allow`) replaces it for one run. See
[AI assistants](../assistants.md).

### `[source_control]`

Which source control the editor shows status from and takes locks through (Phase 84b).

```toml
[source_control]
provider = "auto"          # "git", "perforce" or "none"; auto finds .git or a P4CONFIG file
checkout_on_edit = false   # lock (Git LFS) or `p4 edit` a file before the editor writes it
git = "git"                # the programs, when not the ones on the path
p4 = "p4"
```

Checking out on edit is off by default, since a lock reaches the team's server. See
[Pipeline scripting and source control](../pipeline.md).

### `[crash]`

Where the game's crash reports go: a Sentry DSN, from sentry.io, a self-hosted Sentry or
GlitchTip. Reports are sent on the next start, and only if the player agreed; without a DSN
they stay on the player's disk. See [Logs and crash reports](../crash-reports.md).

```toml
[crash]
dsn = "https://<public key>@o123456.ingest.sentry.io/7654321"
symbols_url = "https://sentry.io"   # where `ackee package --upload-symbols` sends PDBs
symbols_org = "my-studio"           # (Phase 69d; the token is SENTRY_AUTH_TOKEN, never a file)
symbols_project = "my-game"
```

### `[telemetry]`

Where the game's opt-in telemetry goes: an HTTPS endpoint of the game's own that takes a POSTed
JSON batch. Sent on the next start, and only if the player agreed. See
[Logs, crash reports and telemetry](../crash-reports.md#telemetry) for every field.

```toml
[telemetry]
endpoint = "https://stats.example.com/ackee"
```

### `[privacy]`

Who asks the player for consent to crash reports and telemetry: `"engine"` (the default), a
first-launch dialog, or `"game"`, the game's own screens through the consent calls. See
[Asking for consent](../crash-reports.md#asking-for-consent).

```toml
[privacy]
prompt = "game"
```

### `[ui]`

The in-game UI's fallback fonts: files relative to the asset directory that text falls back to,
in order, for characters the font it asked for lacks, before Hack. See
[Fonts, wrapping and measuring](../ui.md#fonts-wrapping-and-measuring).

```toml
[ui]
fonts = ["fonts/NotoSansJP-Regular.otf", "fonts/NotoSansSC-Regular.otf"]

[ui.locale_fonts]
ja = ["fonts/NotoSansJP-Regular.otf"]
"zh-Hans" = ["fonts/NotoSansSC-Regular.otf"]
"zh-Hant" = ["fonts/NotoSansTC-Regular.otf"]
ko = ["fonts/NotoSansKR-Regular.otf"]
```

`locale_fonts` (Phase 70b) names fonts by locale or language, tried before `fonts` while the
game runs in that locale, so Han characters are drawn the Japanese, Chinese or Korean way.
`zh-Hant` serves Taiwan, Hong Kong and Macau, `zh-Hans` the other Chinese locales.

### `[debug]`

Gameplay's debug lines (drawn unless `lines = false`) and the key that opens the player's
performance overlay (`F10` unless named, `"none"` for no overlay). See
[Profiling](../profiling.md#the-performance-overlay).

`profile_stream = true` lets a packaged build serve its profiler with `--profile-port`
([Profiling a running game](../profiling.md#profiling-a-running-game)); a run from `ackee run`
always may.

`console_key` opens the drop-down console in a development build (`Backquote` unless named,
`"none"` for none), and `development = true` makes a packaged build a test build, whose console
opens and which takes development console variables; a run from `ackee run` always is one. See
[The console](../console.md).

```toml
[debug]
lines = false
overlay_key = "F10"
profile_stream = false
console_key = "Backquote"
development = false
```

### `[editor]`

Editor extensions the editor loads with the project, never packaged: libraries relative to the
project, without the platform's `lib`/`.so`/`.dll`. See [Editor extensions](../editor-extensions.md).

```toml
[editor]
extensions = ["tools/target/debug/level_tools"]
```

## `game.toml`

Written by `ackee package` next to the player. The player reads it when started without
arguments, or with `--game path/to/game.toml`.

```toml
[game]
name = "blaster_rust"                 # names the save directory
modules = ["blaster_rust.dll"]        # relative to game.toml
linked = ["blaster_rust"]             # with --static instead: modules linked into the player
pack = "blaster_rust.ackpak"          # optional; relative to game.toml
scene = "level.ron"                   # a name in the pack (or a file, without a pack)
input = "input.ron"
dlss_project_id = "3b1f9a52-7c4e-4d0b-9e8a-5f2c6d1e0a47"  # the project's, when it has one
crash_dsn = "https://<key>@o123456.ingest.sentry.io/7654321"  # the project's [crash] dsn
telemetry_endpoint = "https://stats.example.com/ackee"  # the project's [telemetry] endpoint
game_asks_consent = true              # [privacy] prompt = "game"; left out when the engine asks
packs = ["blaster_rust_music.ackpak"] # more packs over `pack`: chunks and patches
build_id = "<name>-<time>"            # what crash reports carry
save_version = 1                      # the project's [game] save_version, when not 0

[window]
title = "Ackee Blaster (Rust)"
width = 1280
height = 720
vsync = true
frame_generation = true               # copied from ackee.toml, only while on
low_latency = "on"                    # copied from ackee.toml, only where it is not off
backend = "dx12"                      # copied from ackee.toml, only where it is not auto
mode = "borderless_fullscreen"        # copied from ackee.toml, only where it is not windowed
monitor = 1                           # copied from ackee.toml, only where it names one

[window.splash]                       # copied from ackee.toml, only where it has one; the
image = "ui/splash.png"               # image is a name inside the pack, as the scene is
background = "#000000"
track = "#303030"
fill = "#e6e6e6"
progress_end = 1.0
text = "Preparing shaders..."
font = "fonts/Title.ttf"              # a name inside the pack, as the image is
text_color = "#e6e6e6"

[physics.layers]                      # copied from ackee.toml, when the project has layers
names = ["ship", "rock"]
ignore = [["rock", "rock"]]

[net]                                 # copied from ackee.toml, when it isn't the defaults
tick_rate = 30
snapshot_rate = 15

[ui]                                  # copied from ackee.toml, when it lists fonts
fonts = ["fonts/NotoSansJP-Regular.otf"]

[debug]                               # copied from ackee.toml, when it isn't the defaults
lines = false
overlay_key = "none"

[[game.graphs]]                       # the project's graph modules, copied beside the pack
name = "vault"
dir = "graphs/vault"                  # relative to game.toml
```

The project's `[platform]`, `[render]`, `[graphics]`, `[cvars]` and `[texture_groups]` are copied
as they are, and `[audio]` as `[game] audio`, each where the project has one.

Command-line options override the file. `ackee run` passes the project's layers and network
settings with `--project path/to/ackee.toml`, and its graph modules with `--graph name=dir`.
A game file needs at least one gameplay module: a library in `modules`, a `linked`
module, or a graph module.

## `server.toml`

Written by `ackee package --server` next to the dedicated server, which reads it when started
without a module or scene, or with `--config path/to/server.toml`. It has the same `[game]`,
`[physics]`, `[net]`, `[debug]` and `[cvars]` sections as `game.toml`, and says where to listen:

```toml
[server]
listen = "0.0.0.0:7777"               # the project's [net] port, on every interface
status = "0.0.0.0:7778"               # optional: where its status endpoint listens
fleet = "agones"                      # optional: the fleet manager it reports to
```

## Asset settings files

Two kinds of file sit beside an asset and say how it is cooked. Both are named after the file
they describe with a suffix added, so `crate.glb` has `crate.glb.model.ron` and `wall.png` has
`wall.png.texture.ron`, and a `.glb` and a `.gltf` of the same name keep their own.

**`<model>.model.ron`** holds a model's virtual geometry flag, its levels of detail and their
screen error ([Rendering](../rendering.md)), and, for a model an import wrote, three more
sections:

| Section | |
|---|---|
| `import` | The source (relative to the model inside the project), a hash of its bytes, the preset, and every import setting. Reimport reads this and nothing else. |
| `colliders` | The colliders the model gets when it is placed: a `ShapeDesc` with a translation and a rotation each. |
| `sockets` | `SOCKET_` nodes of a model without a skeleton to carry them, by name, with where they are. |

Levels of detail an import made are marked `imported: true`; the ones without it were written by
hand, and no import touches them. See [Importing assets](../importing.md).

**`<texture>.texture.ron`** holds a texture's largest size per tier, colour space, compression,
mip filter, whether to flip a DirectX normal map's green channel, and a channel remapping. Every
field is optional, unknown fields are an error, and a texture without one cooks as it always did.
See [Importing assets](../importing.md#textures-and-texture-sets).

**`import_presets/*.importpreset.ron`**, beside `ackee.toml` or in the asset directory, are the
project's own import presets, and replace the engine's of the same name.

## Rust projects

`Cargo.toml` builds a `cdylib` that depends on the `ackee` SDK crate, with `edition = "2024"`
or newer (and `rust-version = "1.97.1"`, the engine's minimum):

```toml
[lib]
crate-type = ["cdylib", "rlib"]   # rlib too, so `ackee package --static` can link the module in

[dependencies]
ackee = { path = "<engine>/sdk/rust/ackee" }
```

## C++ projects

`CMakeLists.txt` finds the SDK and declares the module:

```cmake
cmake_minimum_required(VERSION 3.28)
project(my_game LANGUAGES CXX)

if(NOT CMAKE_CXX_STANDARD)
    set(CMAKE_CXX_STANDARD 20)      # 23 and 26 work too
endif()

find_package(ackee CONFIG REQUIRED PATHS "<engine>/sdk/cpp" NO_DEFAULT_PATH)
ackee_add_module(my_game SOURCES src/player.cpp src/enemy.cpp)
```

The module lands in `build/bin` (debug) or `build-release/bin` (release).

The SDK also provides the C++20 named module `import ackee;` (`sdk/cpp/modules/ackee.cppm`),
built and tested by the SDK's own CMake project with `-DACKEE_USE_MODULES=ON`. Projects created
by `ackee new` use the headers.

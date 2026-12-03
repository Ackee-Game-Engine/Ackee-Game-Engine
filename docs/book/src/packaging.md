# Cooking and packaging

During development, the engine reads your assets straight from the asset directory. To ship,
`ackee package` turns a project into a self-contained game folder.

```bash
target/debug/ackee package samples/blaster_rust
```

```text
samples/blaster_rust/dist/blaster_rust/
  blaster_rust.exe        the player, renamed after the project
  blaster_rust.dll        the gameplay module, built in release mode
  blaster_rust.ackpak     the cooked assets
  game.toml               how the player starts the game
  THIRD-PARTY-NOTICES.txt the engine's own licence, then those of what is not Ackee's own
  dxcompiler.dll          Windows: the shader compiler D3D12 traces rays with
  dxil.dll                Windows: what signs its shaders
  DXC-LICENSE.txt         Windows: the terms those two are redistributed under
  D3D12/D3D12Core.dll     Windows, with the Agility SDK fetched: a newer D3D12 runtime
  D3D12/AGILITY-LICENSE.txt  Windows, with the Agility SDK fetched: the terms it ships under
  ackee_ngx.dll           Windows, with DLSS set up: the DLSS shim
  nvngx_dlss.dll          Windows, with DLSS set up: NVIDIA DLSS (and nvngx_dlssd.dll,
                          nvngx_dlssg.dll when the SDK had them)
  DLSS-LICENSE.txt        Windows, with DLSS set up: the terms NVIDIA's libraries ship under
  ackee_steam.dll         with a [platform] steam_app_id, when this installation has them: the
  steam_api64.dll         Steam shim and Valve's library (libackee_steam.so, libsteam_api.so
                          on Linux); see Platform services
```

A project with graph modules (`[[graphs]]` in `ackee.toml`) also gets a `graphs/<name>/`
folder per module with its `*.graph.ron` files, listed in `game.toml`. Graphs stay loose
files beside the pack; `ackee cook` leaves them out of packs.

On Windows the folder also gets `dxcompiler.dll`, `dxil.dll` and `DXC-LICENSE.txt` when the
Ackee you packaged with has them: the shader compiler D3D12 needs to trace rays, without which
the game's reflections fall back to the screen-space path. `scripts/fetch-dxc.ps1` puts them
beside `ackee_player`, and [Reflections](rendering.md#reflections) explains the rest.

The DirectX 12 **Agility SDK** is optional equipment of the same kind. It is Microsoft's D3D12
runtime, `D3D12Core.dll`, shipped in a `D3D12\` folder beside the game so that the game runs on
that runtime rather than on whatever the player's Windows has; with DXC 1.9 it is what brings
Shader Model 6.9. `scripts/fetch-agility.ps1` takes it out of the `Microsoft.Direct3D.D3D12`
NuGet package at a pinned version into `D3D12\` beside the tools, with the package's licence as
`AGILITY-LICENSE.txt`, and `ackee package` carries both (never the debug layer,
`D3D12SDKLayers.dll`, which is for developers' machines). At start the renderer reads the SDK
version out of the file, hands both to wgpu, and falls back to the system runtime where Windows
will not load it — builds from before August 2023 — or where the system's is newer. A game
without it runs on the system runtime and loses nothing it had. Its licence asks what DXC's
does (an application with functionality of its own, terms that protect Microsoft as much,
Microsoft indemnified, notices kept); the roadmap's "Before a public release" lists them.

If you work on the engine or run your game from a debug build on this runtime, give it its
debug layer too: `scripts/fetch-agility.ps1 -DebugLayer` puts the SDK's `d3d12SDKLayers.dll`
beside `D3D12Core.dll`. A debug build asks D3D12 to check how it is being used, and the Agility
SDK's runtime does that only with the debug layer of its own SDK, whatever Windows' "Graphics
Tools" holds. Without the file the game still runs, D3D12 checks nothing, and the log says so
with the command to run. The file stays on your machine: `ackee package` leaves it behind.

The same goes for NVIDIA DLSS: when the DLSS shim and `nvngx_dlss.dll` are beside the Ackee you
package with, the game gets them, NVIDIA's Ray Reconstruction and Frame Generation libraries if
they are there too, and `DLSS-LICENSE.txt`, and `ackee package` names what it carried. Without
them the game upscales with FSR. A game that carries them needs the Visual C++ Redistributable on
players' machines for DLSS to load, and NVIDIA's licence has conditions of its own; [Setting up
DLSS](upscaling.md#setting-up-dlss) explains both.

Every package carries `THIRD-PARTY-NOTICES.txt`. It starts with the engine's own licence: the
engine is MIT OR Apache-2.0, at your choice, and listed under MIT, whose one condition is that its
copyright and permission notice travel with every copy. There is no royalty and nothing to report.
Then come the licence texts of the fonts, the ported code
(AMD's FidelityFX, the AgX tonemapper's fit) and the Rust crates compiled into the player, the
server and the SDK. Most of those licences are only met when their text travels with the program,
so keep the file in whatever you ship, and add your own game's third-party credits beside it. It
is generated from `Cargo.lock` by `scripts/third_party_notices.py`; the engine's own programs have
theirs in `licenses/engine-notices.txt`, and `THIRD-PARTY-NOTICES.md` at the repository's root
lists everything else, with what shipping the optional NVIDIA and Microsoft libraries asks of you
([When a game ships them](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/THIRD-PARTY-NOTICES.md#when-a-game-ships-them)).

Double-click the executable (or run it from a terminal) and the game starts: with no arguments,
the player reads `game.toml` next to itself. Zip the folder and share it.

**An icon.** Name a Windows icon file in `ackee.toml` and `ackee package` writes it into the
executable, so Explorer, the taskbar and shortcuts show it instead of a blank program:

```toml
[package]
icon = "art/game.ico"   # relative to ackee.toml
```

Every image in the `.ico` goes in (give it 16, 32, 48 and 256 pixel ones), with Windows' own
resource updater, after the player is copied in; the player itself is the same build for every
game. Packaging on Linux leaves the icon out (a Linux desktop takes its icon from a `.desktop`
file), and Steam shows the icons uploaded to Steamworks, not this one.

**The running window has it too.** The taskbar, the title bar and Alt+Tab show the window's own
icon, not the executable's, so the player gives its window the icon written into it, loaded at
the sizes the window's display scale wants. `ackee run`'s player has no icon of its own, so it
is given `[package] icon` instead (its largest PNG image), and the game is told apart in the
taskbar while it is being made too. On X11 the window shows the same; Wayland has no window
icons.

For a networked game, `ackee package --server` adds the dedicated server to the same folder:

```text
  blaster_rust_server.exe the dedicated server, renamed after the project
  server.toml             how the server starts: the same game, and where to listen
```

Run the server on a machine players can reach (it listens on the project's `[net]` port) and
players join it with `blaster_rust --connect host:7777`. The server loads the same module
and pack, so one folder serves both. `--server` can't be combined with `--static`: the server
loads the module as a library.

For Linux hosts and containers, `ackee package --server --target linux` writes the server alone
to `dist/<name>_server_linux/`: the Linux server and module, the pack, a `server.toml` with a
status endpoint, a `Dockerfile`, a systemd unit and an Agones fleet (Phase 88b; see
[Networking](networking.md#dedicated-servers-in-production)). The server (`--server-exe`) and a
Rust or C++ module (`--server-module`) are built for `x86_64-unknown-linux-gnu` on Linux or in
WSL first; a graph game packages from any machine.

For shipping, use release builds of the tools, so the player itself is optimized:

```bash
cargo build --release -p ackee_cli -p ackee_player -p ackee_server
```

```bash
target/release/ackee package my_game
```

C++ modules built with MSVC need the Microsoft Visual C++ Redistributable on players' machines,
as with any MSVC program.

**No console window.** On Windows a release build of the player -- and every `--static` player --
is a windowed program, so the game opens its own window and nothing else. What it logs goes to
its log file (`logs/` beside the save directory). Started by `ackee run`, a script or a test
that hands it a console or a pipe, whatever it prints still arrives there; started from a
terminal by hand, the terminal does not wait for it and shows nothing, so read the log file or
redirect its output (`my_game.exe --report r.json > out.txt`). Debug builds stay console
programs.

## On macOS: an app bundle

On a Mac, `ackee package` wraps the game in `<name>.app` inside the output folder, which is
what Finder opens and the Dock shows:

```text
dist/blaster_rust/blaster_rust.app/Contents/
  Info.plist                          name, bundle id, version, icon, Retina support
  MacOS/blaster_rust                  the player (and blaster_rust_server with --server)
  Frameworks/libblaster_rust.dylib    the gameplay module (none with --static)
  Resources/game.toml                 modules are `../Frameworks/...`, relative to it
  Resources/blaster_rust.ackpak       the content, graphs/, the notices and the chunks
  Resources/blaster_rust.icns         from `[package] icon`
```

The player finds `game.toml` in `Contents/Resources` when it runs from `Contents/MacOS`. The
bundle takes three settings from `ackee.toml`:

```toml
[package]
icon = "art/game.ico"        # its PNG images (16 to 1024 pixels) become the .icns; a .png works too
bundle_id = "com.studio.blaster"   # without one, games.ackee.<name>
version = "1.2.0"            # CFBundleShortVersionString; "1.0.0" without one
```

The bundle is signed when everything is in it. By default the signature is ad hoc, which is
what Apple silicon needs to run the game on the Mac that built it. To give the game to anyone
else, sign it with your Developer ID; `--sign` turns on the hardened runtime and a secure
timestamp, which notarization requires:

```bash
ackee package --sign "Developer ID Application: Studio Name (TEAMID)" [--entitlements game.entitlements]
cd dist/blaster_rust
ditto -c -k --keepParent blaster_rust.app blaster_rust.zip
xcrun notarytool submit blaster_rust.zip --keychain-profile <profile> --wait
xcrun stapler staple blaster_rust.app
```

`notarytool` reads your Apple ID credentials from the keychain profile you made with `xcrun
notarytool store-credentials`; Ackee never sees them. A package made with `--static` links the
module into the player, so the hardened runtime needs no library-validation exception; the
stock player loads `Frameworks/` with the same team's signature, which needs none either.

macOS packages are for Apple silicon only: there is no Intel or universal build. A game with
`[platform] steam_app_id` gets Steam's shim and Valve's `libsteam_api.dylib` (from the
Steamworks SDK's `redistributable_bin/osx`) in `Contents/MacOS`, beside the player, and the
crash reports' symbols are the binaries themselves (see
[Crash reports](crash-reports.md#debug-symbols)).

## Linking the module into the executable

```bash
target/debug/ackee package samples/blaster_cpp --static
```

With `--static` there is no module library: the gameplay code is linked into an executable
built for the game. The web player needs this (browsers can't load libraries), and it's the
simpler choice for signed macOS builds. Hot reload is off for linked modules.

```text
samples/blaster_cpp/dist/blaster_cpp/
  blaster_cpp.exe         the player with the module linked in
  blaster_cpp.ackpak      the cooked assets
  game.toml               lists the module under `linked`
```

The CLI generates a small Cargo package in `<project>/build-static/player/` that depends on the
player and builds it in release mode. The first static package compiles the engine once into
`<engine>/target/ackee-static`, which takes a few minutes; later ones reuse it.

- **Rust modules** need `crate-type = ["cdylib", "rlib"]` under `[lib]` (new projects have it).
  The player enables the SDK's `static-link` feature, which makes `ackee_module_init` a plain
  function instead of an exported symbol.
- **C++ modules** are built with `-DACKEE_STATIC_MODULES=ON` (or `ackee_add_module(... STATIC)`)
  as a static library whose entry point is `ackee_module_init_<name>`. It's linked whole, since
  components register themselves from static initializers. One C++ module per executable: two
  would share the SDK's registration tables.

A statically linked game plays exactly like the same game with a module library. `ackee parity`
checks this for samples marked `static = true`.

## Cooking

`ackee package` cooks the assets first. You can also cook on its own:

```bash
target/debug/ackee cook samples/demo_rust --out demo.ackpak
```

Cooking reads everything in the asset directory (the startup scene's directory) and writes one
**content pack**:

- **glTF models** are imported and stored as *cooked models*, ready to upload: no glTF
  parsing, base64 decoding or PNG decompression when the game loads.
- **Material textures** (the maps materials in the startup scene, the prefabs and glTF files
  use) become *cooked textures* under the same name: the full mip chain, block-compressed as
  BC7 (color, metallic-roughness and occlusion maps) or BC5 (normal maps). Textures that are
  also sprites, that mix normal and other uses, or whose size isn't a multiple of 4 keep their
  mips as uncompressed RGBA8. GPUs without BC support decode them when they load. PNG, JPEG,
  EXR, TIFF, TGA, WebP and DDS are all read; 16-bit and floating-point images keep their
  precision through the mip chain, and an HDR colour map with no transparency cooks to BC6H.
- **Texture settings** (`<texture>.texture.ron`) are checked, packed and applied: the Full
  tier's size limit is applied here, the Downlevel limit when the game loads on a Downlevel GPU,
  and a DirectX normal map is flipped. A settings file whose texture is missing fails the cook.
  See [Importing assets](importing.md#textures-and-texture-sets).
- **Baked light probes** (`.probes`) are checked and packed. A scene whose volume hasn't been
  baked fails to cook; run `ackee bake` first.
- **Masked models** — a glTF material with `alphaMode: MASK`, on a mesh that is neither skinned
  nor morphed — get their **opacity micromaps** baked once, stored next to the model as
  `<model>.omm`: the alpha test the ray-traced reflections and probes run on every leaf, decided
  in advance wherever the texture leaves no doubt (see
  [Leaves and other cut-outs](rendering.md#leaves-and-other-cut-outs)). The bake reads the
  textures as they were just cooked, so it decides from the texels the GPU will sample, and it is
  cached with the cook's other builds. A loose run bakes them when the model loads instead.
- **Convex hull colliders** get their hull computed once, stored next to the model as
  `<model>.hull`. **Physics materials** (`*.physmat.ron`) are parsed, and the files colliders
  name must exist.
- **Terrains** (`*.terrain.ron`) are loaded with all their tiles: a tile that is missing,
  doesn't match the hash its manifest records, or doesn't meet its neighbour along their edge
  fails the cook. Tiles are packed compressed. Layer textures are cooked like material
  textures; one that is missing, or whose size doesn't fit the other layers' textures of its
  kind, fails the cook. So does a foliage file the manifest names that is missing.
- **Foliage layers** (`*.foliage.ron`) are parsed, and the meshes they name must exist.
- **HDR skies** (`.hdr`) become *cooked environments*: the skybox, the sky blurred for each
  roughness and its diffuse light, so the game doesn't filter them when it loads.
- **The startup scene, its prefabs and the input map** are parsed. The models and textures they
  use must exist inside the asset directory, so a broken or missing file fails the cook, not
  the shipped game.
- **Other textures** (sprites, particles, UI images) are checked and stored as they are.
  **Sounds**, fonts and other data files are copied. Text and uncompressed data is compressed
  with LZ4.
- **Characters** take their side-cars with them: `*.shapes.ron`, `*.lods.ron` and `*.cloth.ron`
  are parsed, and a `*.ackhair` groom is copied byte for byte once its magic, version and length
  have been checked against its own header. Every file a `*.character.ron` names must exist.
- **`saves/`**, hidden files, `*.creator.ron` character recipes, the asset database's
  `*.meta.ron` side-cars and `*.redirect.ron` redirects, and unknown file types are left out;
  the cook output lists them with the reason. A RON file's `//@` header (its asset id, tags and
  reference ids) is stripped before it is packed, so it never changes a cooked byte.

Block compression is lossy: packaged frames differ slightly from the loose files. To ship
uncompressed textures, which render exactly like the loose files, set this in `ackee.toml`:

```toml
[cook]
compress_textures = false
quantize_meshes = true      # snap character meshes onto the cooked format's 16-bit grids
compress_animations = false # drop animation keys nobody can see; lossy, so off by default
stream_textures = true      # split large textures so a texture budget can stream them
stream_min_size = 256       # the smallest texture split, on its larger side
```

`stream_textures` writes every material texture at least `stream_min_size` texels on its larger
side as its small levels plus one pack entry per level above them, which a game with a texture
budget reads as its frames need them ([Texture streaming](texture-streaming.md)); without a budget
the game reads every level as the texture loads, and draws what it always drew. The pack stores
identical entries once, however many textures or models name them.

`quantize_meshes` touches only character meshes — those with morph targets or more than four
influences — and is most of what makes a character small. `compress_animations` is lossy in the
same way block compression is, and defaults to **off** because `ackee parity` compares a
packaged run against a loose-file run byte for byte; see
[project files](reference/project-files.md#cook).

Cooking is deterministic: the same assets always produce the same pack.

### The incremental cook

The cook keeps what each asset cooked to in a **derived-data cache** (Phase 73d) and cooks only
what changed. An entry's key is SHA-256 over everything the cook read for that asset: its bytes
(without its `//@` header), the `[cook]` settings, the facts the cook derives from the scene for
it (how its materials use a texture, whether it is virtual geometry or has a convex hull), the
bytes of everything it reaches through references -- hard and soft, its side-cars, a terrain's
tiles -- the cook's own build, and for GPU work the device (`cpu` for `[tools] device = "auto"`
and `"cpu"`, whose GPU paths give the CPU's bytes; the adapter for `"gpu"`). A hit is exactly the
bytes the cook would have written, so a second cook of an unchanged project cooks nothing and
writes a byte-identical pack, and changing one texture cooks that texture and the assets that
reach it -- its materials, the prefabs and scenes that use them -- and nothing else. Errors are
never cached.

```toml
[cook]
incremental = true             # the default
shared_cache = "//build/ddc"   # optional: a directory shared with other machines
```

The cache is `target/ackee-cook-cache/ddc` in the project. A **shared cache** (a network drive,
relative to the project or absolute) is read when the project's own misses and written after a
cook, so a team's machines and its build machine cook each change once. `ackee cook` prints the
hits and misses and the time taken; `--full` cooks everything.

### Asset checks

Before anything is cooked the asset database checks every reference (Phase 73a) and runs the
rules `[assets]` sets (Phase 73e). References that cannot be followed -- a recorded id that is
nowhere, an asset that moved, a path a rename left a redirect at -- fail the cook with the file
and the line. The rules are warnings, or errors with `validation_errors = true`:

```toml
[assets]
validation_errors = false
texture_max_size = 8192     # the largest side of any texture; 0 for no limit
lod_triangles = 100000      # a model with more triangles and no levels of detail is reported
require_licence = true      # an asset that came from outside (a Library download) needs one

[assets.texture_groups]     # limits by folder until Phase 75c's texture groups
"ui" = 2048

[assets.naming]
lowercase = true
no_spaces = true

[assets.naming.patterns]    # by asset type, `*` for anything
texture = "t_*"
material = "*.material.ron"
```

Each finding names the asset and the fix (`ui/Big Icon.png: is 4096x4096, over the ui group's
limit of 2048 -- export it at 2048 or less, or give ui/Big Icon.png.texture.ron max_size: (full:
Some(2048))`). A texture whose `.texture.ron` already limits it is held to the limited size; a
model marked virtual needs no levels of detail. The editor runs the same checks when a file is
saved or changes on disk and lists them in the Problems panel; `ackee assets validate` runs them
from the command line.

## How a packaged game loads

The player mounts the pack at a directory named after it (`blaster_rust/` next to
`blaster_rust.ackpak`; it doesn't need to exist). Every load, whether a scene, prefab, input
map, texture, model or sound, goes through Ackee's virtual file system. It looks in mounted
packs first and falls back to the disk, so gameplay code uses the same relative paths
(`"prefabs/laser.ron"`) in development and in the shipped game.

Save games are written to a per-user directory: `%APPDATA%\<name>\saves` on Windows,
`~/Library/Application Support/<name>/saves` on macOS, and `$XDG_DATA_HOME/<name>/saves`
(usually `~/.local/share/<name>/saves`) on Linux.

You can run any pack directly with the player:

```bash
target/debug/ackee_player --module blaster_rust.dll --pack blaster_rust.ackpak --scene level.ron --input input.ron
```

Command-line options still work on a packaged game, for example
`blaster_rust.exe --replay run.ron --report report.json --simulate`. The engine's tests use
this to check that a packaged game plays and renders exactly like the loose files.

A packaged game loads models already cooked, so the first spawn of a prefab costs what reading
and decoding its files costs, then uploading them -- for a 40 MB boss about 100 ms of decoding and
70 ms of uploading and drawing it the first time (see `docs/perf.md`, *Preloading*). Preloading
the prefab (`preload` in either SDK) takes the decoding off that frame. A loose run imports each
model at load as well (its meshlets, levels of detail and skin sections), so measure first
spawns in a packaged build.

## Layers: chunks, patches, DLC and mods

A game need not be one pack. `game.toml` lists more after the base, and everything is mounted
at one content root, each pack over the ones before it:

```toml
[game]
pack = "breachline_rust.ackpak"
packs = ["breachline_rust_sounds.ackpak", "breachline_rust_patch1.ackpak"]
```

- **Chunks.** `ackee package --chunk` splits the cooked content by rules in `ackee.toml`; a
  file goes to the first chunk with a pattern that matches it (`*` within a directory name,
  `**` across directories) and stays in the base otherwise:

  ```toml
  [[package.chunk]]
  name = "sounds"
  files = ["sounds/**"]
  ```

- **Patches.** `ackee package --patch <old>` packages the game and, in `patch/`, writes a pack
  of only what changed since the package in `<old>`, and a `game.toml` that mounts it over
  `<old>`'s packs. A file the new version no longer has is a *removed* entry in the patch,
  which hides the old one. Shipping `patch/`'s two files with the new executable and module
  over the old install makes it the new version, file for file.
- **DLC.** Every `*.ackpak` in the game's `dlc/` directory is mounted after the game's own,
  in name order, when it is there.
- **Mods.** The player's `<data directory>/<game>/mods/load_order.txt` names mod packs in that
  directory, one a line (`#` starts a comment), mounted last, in that order. A mod overrides
  exactly the files it contains. A load order naming a pack that is not there is a warning,
  not an error; a pack the game itself names that is missing stops it.

Mounts are for the whole process: one world never sees a pack another does not (ADR 0021).
The dedicated server mounts the game's packs and its DLC, never a player's mods.

## The pack format

An `.ackpak` file is a header, an index, and the file contents:

```text
header   "ACKPAK\r\n", u32 version, u32 entry count, u64 index size
index    per entry: name (UTF-8, '/'-separated), data offset, stored size, size,
         flags (bit 0: LZ4, bit 1: removed), FNV-1a hash of the contents
data     file contents
```

Every read checks the hash, so a damaged pack is reported instead of loading garbage. The
format is implemented in the `ackee_vfs` crate.


## Shipping to Steam

`ackee package --steam` writes SteamPipe's build scripts beside the package (Phase 69d), for a
game with `[platform] steam_app_id`:

```toml
[platform]
steam_app_id = 2460010

[steam]
depot_id = 2460011      # default: the app id plus one, Steam's first depot
branch = "beta"         # set live on this beta branch; left out, set it live on the partner site
```

```text
dist/<game>/                    the package: the depot's content
dist/<game>_steampipe/
  app_build_2460010.vdf         the app, the build's description ("<game> <build id>"), the branch
  depot_build_2460011.vdf       every file of the package, without *.pdb or a steam_appid.txt
  output/                       SteamPipe's cache and logs, outside the content
```

Then `steamcmd +login <builder account> +run_app_build <dist>/<game>_steampipe/app_build_<app>.vdf
+quit` uploads it; `ackee` never signs in or uploads to Steam. `--steam-preview` writes a
preview build, which steamcmd checks without uploading. SteamPipe will not set the default
branch live from a script, so `branch = "default"` is refused. With `--upload-symbols` the same
command sends the build's PDBs to the crash service ([Logs, crash reports and
telemetry](crash-reports.md#debug-symbols)), and the build id stamped into `game.toml` ties the
Steam build, its crash reports and its symbols together.

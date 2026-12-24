# Command-line tool

`ackee` builds, runs, edits, bakes, cooks and packages projects. Every command that works on a
project takes an optional project directory (default: the current directory).

## `ackee new`

```text
ackee new <name> [--lang cpp|rust|graph] [--dir <parent-dir>]
                 [--template fps|third_person|top_down|survival]
                 [--graphics performance|balanced|high | name=value,...]
ackee new --templates
```

Creates a project with one `Rotator` component. The default language is C++; `graph` makes a
project with no module library, whose `Rotator` is a graph under `graphs/`. Names may use
letters, digits and `_`.

With `--template` (Phase 91a), the project is one of the four starter games instead — a
first-person shooter, a third-person action game, a top-down arena or a co-op survival game —
in the language asked for, with the starter pack and the template's level in `assets/`.
`--templates` lists them. [Your first game](../first-game/index.md) walks through one.

`--graphics` writes the project's graphics switches, the `[graphics]` table of its
`ackee.toml`: what is drawn in every scene, in the editor and in the game, whatever each
scene's own settings say. It takes a preset (`performance`, `balanced` or `high`), pairs such
as `anti_aliasing=taa,reflections=off`, or a preset and then pairs over it
(`balanced,dynamic_gi=on`). Without it the table is not written and each scene draws as the
template set it up.

```toml
[graphics]
anti_aliasing = "taa"            # off, fxaa, taa, fsr or dlss
ambient_occlusion = true
bloom = true
reflections = true
ray_traced_reflections = false   # needs reflections, and a GPU with ray queries
dynamic_gi = false
motion_blur = false
```

A switch left out of the table is each scene's own. The Ackee Launcher's New Project page
sets them before a project is made, and the editor's **Graphics** menu afterwards. In a
running game they are where the settings start: gameplay that sets one by name
(`set_graphics`) has the last word, as an options menu should.

Either way the new `ackee.toml` says how the Ackee Launcher lists the project (`[project]
title` and `description`) and which engine made it (`engine`), and the project is added to
the launcher's list (see [`ackee projects`](#ackee-projects-and-ackee-engines)).

## `ackee build`

```text
ackee build [project-dir]
```

Builds the gameplay module (Cargo for Rust, CMake for C++) in debug mode and prints its path. A
running game or editor hot-reloads the result. Rust projects must use edition 2024 or newer;
older editions are rejected before anything compiles. A graph project has no module to build:
its graph modules are compiled to report their errors instead.

## `ackee run`

```text
ackee run [project-dir] [--frames N] [--screenshot out.png] [--simulate] [--no-hot-reload] [--mute]
          [--release] [--headless-size WxH] [--frame-times WARMUP]
          [--replay input.ron] [--record input.ron] [--report report.json] [--profile trace.json]
          [--anim-trace run.animtrace] [--record-take take.sequence.ron [--take-targets A,B/C]]
          [--listen addr:port [--token-key FILE] [--audience HEX] [--insecure]
           | --connect host:port [--token TOKEN]]
ackee run [project-dir] --server [--listen addr:port] [--frames N] [--report report.json]
          [--token-key FILE] [--audience HEX] [--insecure]
ackee run [project-dir] --device[=<name or UDID>] [--live] [--team ID] [--frames N]
          [--push file]... [--pull file]... [-- game arguments]
```

Builds, then plays the project's startup scene (or the demo cube, for projects without a
scene).

| Option | |
|---|---|
| `--frames N` | Quit after N frames |
| `--screenshot out.png` | Render headless (no window) and save the last frame |
| `--simulate` | Run without a window or a GPU, which is what an automated run wants |
| `--headless-size WxH` | The size a `--screenshot` run renders at (default 1280x720) |
| `--frame-times WARMUP` | Time every headless frame past the first WARMUP and print mean, median, 99th percentile and worst. Each frame waits for the GPU to finish, so the times cover its work too |
| `--release` | Build the gameplay module in release, like a shipped game, and don't hot reload |
| `--replay` / `--record` | Play back or record keyboard and mouse input ([Input](../input.md)) |
| `--report report.json` | Write globals, entity positions and sounds played when the game exits |
| `--profile trace.json` | Record a Chrome trace ([Profiling](../profiling.md)) |
| `--anim-trace run.animtrace` | Record what the animation debugger reads |
| `--record-take take.sequence.ron` | Record the gameplay into a sequence; `--take-targets` names the entities to record by path (default: every named top-level entity) |
| `--mute` | No audio output |
| `--no-hot-reload` | Don't watch the module and assets |
| `--listen addr:port` | Host the game: a listen server with a local player ([Networking](../networking.md#running-a-networked-game)) |
| `--connect host:port` | Join a server |
| `--token TOKEN` | With `--connect`: the connect token to join with (from the game's backend or the host); without one, Steam's auth ticket where Steam runs ([Networking](../networking.md#who-may-join)) |
| `--token-key FILE` | With `--listen` or `--server`: also take tokens a backend signed with this key (`ackee token new-key`) |
| `--audience HEX` | With `--listen` or `--server`: the server's name in tokens (random otherwise; printed at start) |
| `--insecure` | With `--listen` or `--server`: let anyone who can reach the port join, for development on a LAN; the log says so |
| `--server` | Run the scene in the dedicated server instead of the player: no window, on the project's `[net]` port unless `--listen` says otherwise |

With `--device`, on a Mac, the run is a development build on an iPhone, an iPad or the Simulator
([Running on a device while you work](../macos.md#running-on-a-device-while-you-work)):

| Option | |
|---|---|
| `--device`, `--device=<name or UDID>` | The one connected device, else the one booted simulator; or the one named |
| `--live` | Send the scenes, assets and graphs saved here to the running game ([Live link](../mobile.md#live-link-edits-on-the-device)) |
| `--team ID` | The Apple developer team that signs a device build (default: `[ios] team`, then `ACKEE_IOS_TEAM`) |
| `--frames N` | End the game after N frames |
| `--push file` | Put a file in the app's Documents before the game starts; may be repeated |
| `--pull file` | Copy a file the game wrote there to `dist/<name>-ios/pulled/` once it ends; may be repeated |
| `-- ...` | What follows goes to the game as its own arguments |

## `ackee devices`

```text
ackee devices [--json]
```

Lists the iPhones, iPads and simulators `ackee run --device` can reach from this Mac.

## `ackee edit`

```text
ackee edit [project-dir] [--scene level.ron] [--mute] [--frames N]
           [--mcp [--allow list]] [--live-link]
           [--screenshot out.png [--size WxH] [--select Name] [--play frames]
                                 [--device N [--store]] [--graph file.graph.ron]]
```

Builds, then opens the project in the editor. With `--screenshot`, it renders the editor
headless and exits (`--graph` opens a graph file in a graph tab first; `--device` shows the
Game view inside the Nth device of Show → Device, 0 for the iPhone 14, and with `--store` saves
the game alone at that device's own pixels, a store screenshot); `--frames` quits after N
frames.

A project that is already open in an editor is not opened a second time: `ackee edit` asks
that editor to bring its window forward, and returns. Opening a project adds it to the
launcher's list (see [`ackee projects`](#ackee-projects-and-ackee-engines)).

`--mcp` has the editor listen for an assistant, which `ackee mcp --attach` connects to (see
[`ackee mcp`](#ackee-mcp)). `--live-link` has it listen for Blender's Ackee add-on for this
session, as the **Live link** preference does for every session: it listens on a port of
`127.0.0.1`, writes the port and a token into `<project>/.ackee/livelink.json` (removed when the
editor closes) and imports each model the add-on sends as one undo step. See
[The live link](../editor.md#the-live-link) and the
[Live link protocol](live-link.md).

## `ackee import`

```text
ackee import <model.glb | file.character.ron> [--json]
```

Imports a model and reports on it without putting it in a scene. Given a `*.character.ron`, it
reports on every model the character names: its own, its levels of detail and the libraries
whose clips it plays.

The report covers the joints (against the 65,536-joint limit), the primitives with their vertex
and triangle counts, material and influences each, the materials and `KHR_materials_variants`
variants, the morph targets (and how many of the 52 ARKit shapes are among them, and which are
not), the animations and whether they key morph weights, the textures, what the model comes to
as a cooked model as it is and quantized, and who owns it.

A model that will not import is an error and the command exits non-zero with the importer's
own message — a skeleton over the joint limit says how many it has. Everything else is a
warning and the command still succeeds:

| Warning | |
|---|---|
| Over 1,024 joints | Over the joint budget: the palette costs memory a frame for each one drawn, which a crowd multiplies |
| Weighted to joints past 192 | The Downlevel tier's palette holds 192, so it draws the primitive in skin sections, a draw each |
| Vertices bound to more than eight joints | The Full tier skins all twelve, the Downlevel tier the eight strongest |
| Some ARKit shapes but not all 52 | A face performance will not drive all of the face; a face map can name them instead |
| A texture over 4096 on a side | More memory than most machines have to spare on one character |
| No `asset.copyright` | Nothing in the file says who made it |
| No `LICENSES.md` above the model mentions it | Every asset the engine ships has to be listed with its licence |

`--json` prints the same thing as a JSON array of reports, one per model.

### Bringing a model in

```text
ackee import <model.fbx|.obj|.bvh|.gltf|.glb> --into <dir> [--name N] [--preset P] [--scale S]
             [--up y|z] [--merge] [--regenerate-tangents] [--overwrite] [--asset-root <dir>] [--json]
ackee import --reimport <model> [--asset-root <dir>] [--json]
ackee import --batch <dir> --into <dir> [--preset P] [--asset-root <dir>] [--overwrite] [--json]
```

With `--into`, the command reads a model another tool wrote — FBX, OBJ, a BVH motion-capture
take, a compressed glTF, or a plain glTF — writes the glTF the engine loads into `<dir>` (a glTF with nothing to decode and
settings that change nothing is copied as it is, with the files it names), records the source and
the settings in `<model>.model.ron`, and prints the model's report. See
[Importing assets](../importing.md).

| Option | |
|---|---|
| `--name N` | The model's file name without its extension (default: the source's) |
| `--preset P` | Start from an import preset: the engine's (`maya_fbx`, `max_fbx`, `blender_fbx`, `blender_gltf`, `houdini`, `zbrush`, `substance_gltf`, `substance_unreal`, `marmoset`, `cmu_bvh`) or the project's own in `import_presets/`. The other options apply on top. |
| `--asset-root <dir>` | The folder the game's assets start from: its `import_presets/` is searched beside the project's, and the paths the settings write (levels of detail, collision meshes) are relative to it, as a scene's are. Inside a project it is found from the startup scene; outside one it is `--into` itself, which is wrong for a folder below the assets' root -- `samples/villa_assets/models` takes `--asset-root samples/villa_assets`, or its levels would be named as if they sat beside the scene. Give it to `--reimport` too. |
| `--scale S` | A multiplier on the file's own units |
| `--up y\|z` | Which way is up in a file that says the wrong thing, or nothing |
| `--merge` | Merge rigid primitives that share a material |
| `--regenerate-tangents` | Rebuild tangents with MikkTSpace instead of keeping the file's |
| `--overwrite` | Replace a model at the destination that was not imported from this source |

`--reimport` imports a model again from what its settings file records. `--batch` imports every
model under a folder into `--into`, keeping its subfolders, in sorted order: a file that fails
does not stop the rest, and the command exits non-zero if any did. With `--json` it prints one
entry per file, with the model written or the error.

## `ackee facecap`

```text
ackee facecap <capture.csv> [--rate N] [--out file.facecap.ron]
```

Converts a facial capture CSV into a `*.facecap.ron` a character can play. The CSV needs
columns named after ARKit blendshapes; which capture tool wrote it does not matter, and the
names are read as loosely as the tools spell them. Live Link Face's recordings work, so does
what `tools/face_capture/face_capture.py` writes from MediaPipe's Face Landmarker, and so does a
spreadsheet somebody typed.

The times come from a `Timecode`, `time`, `seconds`, `timestamp_ms` or `frame` column; a file
with none of them is read as rows `--rate` apart (60 by default). Head and eye rotations are
read from `HeadYaw`/`HeadPitch`/`HeadRoll` and the `LeftEye*`/`RightEye*` triples, in radians
unless one of them passes a full turn, in which case the file is read as degrees. The clip is
resampled to 60 frames a second and stored as 8-bit run-length curves, so a minute of face is a
few tens of kilobytes.

The command prints how many frames it wrote and how long they last, which of the 52 ARKit
shapes actually move, and whether head and eye rotation was captured. Without `--out` the file
is written beside the CSV.

## `ackee lipsync`

```text
ackee lipsync <audio.wav> [--rhubarb <path>] [--cues <file.tsv>] [--blend 0.06]
              [--out file.facecap.ron]
```

Turns recorded speech into mouth shapes. It runs [Rhubarb Lip Sync][rhubarb] as
`rhubarb -f tsv -q <wav>` and converts the mouth cues it prints into a `*.facecap.ron`, holding
each shape until the next and cross-fading into it over `--blend` seconds.

**Rhubarb is not bundled and not downloaded.** It is MIT licensed, which means it could be, and
that is not the same as it being ours to ship: an engine that quietly pulls a binary off the
internet during a build is a supply chain nobody asked for. Install it from
[github.com/DanielSWolf/rhubarb-lip-sync][rhubarb] and put it on `PATH`, or pass `--rhubarb
<path>`, or set the `RHUBARB` environment variable; the command looks in that order and says
all of this when it finds nothing.

`--cues <file.tsv>` converts cues that already exist and runs nothing, which is how the
command works on a machine without Rhubarb and how it is tested.

The recording's length comes from the WAV's own header (the `fmt ` chunk's byte rate against
the `data` chunk's length), so the performance lasts as long as the audio does rather than
stopping on the last cue. A file that is not a WAV falls back to the last cue's time.

[rhubarb]: https://github.com/DanielSWolf/rhubarb-lip-sync

## `ackee bake`

```text
ackee bake [project-dir] [--scene level.ron] [--cpu | --gpu] [--reflections [--verify]]
```

Bakes the light probe volumes of the startup scene (or `--scene`, relative to the project
directory) and writes each volume's `file` ([Baked lighting](../rendering.md#baked-lighting)).
Bakes are deterministic: the same scene gives the same files.

`--cpu`, the default, traces on the CPU, and its files are the same bytes on every machine.
`--gpu` traces the same paths in a compute shader on the best GPU of the Full tier (Vulkan first,
then Direct3D 12, then Metal; `WGPU_BACKEND` narrows the choice): the same bytes every run on that
GPU and driver, and within a fraction of a percent of the CPU's
([Baking on the GPU](../rendering.md#baking-on-the-gpu)). Without a suitable GPU, `--gpu` fails
and says why. The last line gives the whole time, the time spent tracing (with the probes baked
a second over it) and, on the GPU, the time spent opening it:

```text
baked 891 probes on the GPU: NVIDIA GeForce RTX 4070 (Vulkan) in 1785 ms: 61 ms tracing (14561 probes/s), 573 ms opening the GPU and building its shaders
```

`--reflections` captures the scene's reflection probes that name a `captured` file instead: the
scene drawn from each probe's centre into a cube on the GPU, prefiltered on the CPU (the
default) or with `--gpu` on the GPU; `--verify` does both and holds them to each other.

## `ackee nav`

```text
ackee nav bake [project-dir] [--scene level.ron] [--gpu | --cpu] [--verify]
ackee nav info [project-dir] [--scene level.ron]
```

`bake` bakes the navigation of the startup scene (or `--scene`) for every agent type its
`environment.navigation` names and writes `<scene>.nav` beside it: the file the player loads while
the scene still matches it, byte for byte what `ackee cook` would write. `info` says what a baked
file holds — each agent type's polygons, tiles and links, or a flyer's grid — and whether it is
still current for the scene as it is now ([Navigation](../navigation.md)). `--gpu` rasterizes
and filters the tiles on the GPU, the same bytes as the CPU (the default); `--verify` bakes on
both and fails on any byte of difference.

## `ackee render`

```text
ackee render [project-dir] --out <dir> [--replay r.ron | --sequence s.sequence.ron]
             [--frames N] [--size WxH] [--samples N] [--fps N] [--shot NAME]
             [--exr half|float] [--passes depth,normals,motion,id] [--burn-in]
```

Builds the module in release and renders the project's startup scene offline, with no window and no frame budget, as a PNG
sequence (`frame_00000.png` onward) in `--out`. Defaults: 1920x1080, 60 frames, 1 sample.
With `--sequence` it renders a sequence (its length at 60 frames a second unless told; `--shot`
renders one of its shots, `--fps` sets the rate); `--exr` writes an OpenEXR a frame beside each
PNG with the `--passes` asked for, and `--burn-in` draws the title, shot, lens, frame and
timecode into the PNGs.

Each output frame is accumulated from `--samples` sub-frames, each a real step of the simulation jittered inside its pixel, averaged in linear light — so the anti-aliasing and the motion blur are the same operation. At `--samples 1` it is the player's `--screenshot` byte for byte. It reads no clock: two runs of the same replay write the same files. See [Cinematic capture](../rendering.md#cinematic-capture).

## `ackee terrain`, `ackee pcg`, `ackee perf`, `ackee trace` and `ackee test`

These are documented with the work they belong to:

| Command | What it does | Where |
|---|---|---|
| `ackee terrain generate / preview / build / import / export / scatter / rivers / obstacles` | Generates a terrain's tiles from a generator graph and a seed, previews one node, rebuilds the tiles from a layer stack, brings heightmaps in and out, scatters, routes rivers and places obstacles | [Procedural terrain](../terrain-generation.md) |
| `ackee pcg nodes / check / run` | Lists the point graph nodes, checks a point graph, and runs one over an area with a seed | [Point graphs](../point-graphs.md#from-the-command-line-and-mcp) |
| `ackee perf` | Plays a project's replay or sequence headless and measures its frames; holds the run against a `--baseline`, or compares two stored runs (`--compare`) | [Profiling](../profiling.md#performance-runs) |
| `ackee trace info / compare / export` | Reads, compares and exports a recorded trace | [Profiling](../profiling.md#traces) |
| `ackee test` | Runs a game's tests, each in a process of its own (`--jobs`) | [Testing a game](../testing.md#running-them) |

## `ackee cook`

```text
ackee cook [project-dir] [--out game.ackpak] [--gpu | --cpu] [--verify] [--full]
           [--small-textures]
```

Cooks the asset directory into a content pack. Default output: `<project>/dist/<name>.ackpak`.
The cook is incremental: each asset's cooked entries are kept in a derived-data cache under a
key of everything the cook read for it, and only what changed is cooked again; it prints the
hits and misses and the time taken. `--full` cooks everything. References that cannot be
followed fail the cook with the file and line, and the `[assets]` rules warn. See
[the incremental cook](../packaging.md#the-incremental-cook). `--small-textures` is
`[cook] small_textures` for one cook: BC4 and BC1 wherever they hold the texture
([Textures and meshes for small cards](../small-cards.md)).

## `ackee assets`

```text
ackee assets find|references|dependents|size|unused|validate|move|fix-redirects|assign-ids
             [project-dir] [--asset A] [--to B] [--text words] [--type T] [--tag T]
             [--licence L] [--folder F] [--all] [--depth N] [--json]
```

The asset database (Phase 73): search the registry, what an asset uses and what uses it, the
size map, unused assets, the reference checks and `[assets]` rules (exits non-zero on an
error), moving an asset with redirects, fixing redirects (the project's code too) and writing
every id down. See [Asset identity and redirects](../importing.md#asset-identity-and-redirects).

## `ackee strings`

```text
ackee strings extract [project-dir]
ackee strings export --locale <tag> [--format po|xliff] [--out <file>] [project-dir]
ackee strings import --file <file.po|file.xlf> [project-dir]
```

`extract` adds the string keys the project's code, graphs and scenes ask for to the default
locale's table. `export` writes a locale's strings for translators as gettext PO (the default)
or XLIFF 2.0, every key of the default locale with its text as the source and the locale's as
the target where it has one (default output `<project>/translations/<locale>.po` or `.xlf`);
`import` reads a translated file back into `strings/<locale>.ron`. See
[Strings, captions and accessibility](../accessibility.md#translators-po-and-xliff).

## `ackee package`

```text
ackee package [project-dir] [--out dir] [--static | --server] [--chunk] [--patch old-dir]
              [--steam [--steam-preview]] [--build-id ID] [--upload-symbols]
              [--gpu | --cpu] [--verify]
ackee package [project-dir] --server --target linux [--server-exe path]
              [--server-module lib.so] [--out dir] [--build-id ID]
ackee package [project-dir] --target macos [--sign identity [--entitlements file]]
              [--notarize keychain-profile] [--chunk] [--out dir] [--build-id ID]
ackee package [project-dir] --target macos --mac-app-store [--sign identity]
              [--installer-sign identity] [--provisioning-profile file]
              [--entitlements file] [--out dir] [--build-id ID]
ackee package [project-dir] --target ios [--simulator] [--out dir] [--build-id ID]
ackee package [project-dir] --target macos|ios --remote <mac> [...]
```

Cooks the assets, builds the module in release mode, and assembles the player, module, pack
and `game.toml` in `<project>/dist/<name>/`. The output directory must be empty or hold a
previous package. With `--static` the module is linked into a player built for the game
instead of shipped as a library (no hot reload; not for graph projects, which have no module).
With `--server` the folder also gets the dedicated server, `<name>_server`, and its
`server.toml`; it can't be combined with `--static`, because the server loads the module as a
library. Projects with `[physics] deterministic = true` need a player built with the
`deterministic` feature. See [Cooking and packaging](../packaging.md). `--server --target linux`
packages the dedicated server alone for Linux (the server, the module, the pack, `server.toml`,
a Dockerfile, a systemd unit and an Agones fleet) in `<project>/dist/<name>_server_linux/`.

Every package's `game.toml` is stamped with a build id (`<name>-<time>`, or `--build-id`), which
crash reports carry. `--steam` writes SteamPipe's app and depot build scripts into
`dist/<name>_steampipe/` for a game with `[platform] steam_app_id` (`--steam-preview` makes a
preview build, which uploads nothing; see [Shipping to Steam](../packaging.md#shipping-to-steam)).
`--target macos` makes a `.app` and `--target ios` an Xcode project (see [macOS, iPhone and
iPad](../macos.md)); with `--remote <mac>` either is built on a Mac over SSH and the `.app` or
`.ipa` brought back, with the build's log, time and peak memory. Neither takes a game of graphs
alone, which has no module to link in. `--gpu`, `--cpu` and `--verify` say where the cook's
texture work runs, as `[tools]` does ([GPU tools](../gpu-tools.md)).
`--upload-symbols` sends the build's PDBs to the project's Sentry or GlitchTip (`[crash]
symbols_url`, `symbols_org`, `symbols_project`, with the token in `SENTRY_AUTH_TOKEN`).

## `ackee token`

```text
ackee token new-key <file>
ackee token issue --key <file> --subject N [--audience HEX] [--lifetime SECONDS]
```

Connect tokens ([Networking](../networking.md#who-may-join)). `new-key` writes a new secret key
(never over an existing file), which a backend signs tokens with and servers take with
`--token-key`. `issue` signs a token for player `N` to join the server named `--audience` (0, the
default, for any server holding the key), good for `--lifetime` seconds (60 by default, a day at
most), and prints it (`ackt1_...`) for `--token`.

## `ackee shaders`

```text
ackee shaders check [shader...] [--dir <shader-dir>] [--features A,B,...]
```

Compiles every engine shader (or the named ones, `forward` or `forward.wesl`) at every feature
set the renderer builds it with, or at the features given, and validates the result with naga
([Shaders](../shaders.md)). Each failing build prints one line, `file:line:column: message
(shader [features])`, at the module that holds the mistake. `--dir` checks a shader directory;
without it the development directory is checked (`ACKEE_SHADER_DIR`, or the checkout's own),
else the built-in shaders. The exit status is non-zero when any build fails.

## `ackee parity`

```text
ackee parity [sample...] [--samples samples] [--out target/parity]
             [--pipeline forward|deferred]
ackee parity [sample...] --device[=<name or UDID>] [--team ID]
```

Runs every sample in `<samples>/parity.toml` (or the named ones) in C++ and Rust (and as
graphs, where the table says so) with the same input and checks that their screenshots and
reports are identical, for dynamic and (where the table says so) packaged and statically linked
builds. `--pipeline deferred` (or `ACKEE_RENDER_PIPELINE`) runs them in the deferred pipeline.

With `--device`, on a Mac, each sample's Rust and C++ projects run here and on an iPhone, an iPad
or the Simulator, and the frames and reports are compared
([The same game on the device](../macos.md#running-on-a-device-while-you-work)).

## `ackee launcher`

```text
ackee launcher [--page projects|new|engines|samples|learn]
```

Opens the [Ackee Launcher](../launcher.md), the window that lists projects, makes new ones,
knows the engines on this machine and opens the editor. It is the program `ackee_launcher`
beside `ackee`, and `ackee launcher` returns as soon as it has started. `--page` opens it on a
page other than Projects.

## `ackee projects` and `ackee engines`

```text
ackee projects list [--json]
ackee projects add <project-dir>
ackee projects remove <project-dir>
ackee projects scan <dir> [--depth N]

ackee engines list [--json]
ackee engines add [checkout-dir] [--bin <dir>] [--label <text>]
ackee engines remove <id>
ackee engines default [id]
```

The Ackee Launcher's two lists (Phase 93a): the projects on this machine, and the engines.
They are yours and not any project's, so they live in your settings folder: `%APPDATA%\Ackee`
on Windows, `~/Library/Application Support/ackee` on macOS, and `$XDG_CONFIG_HOME/ackee` (or
`~/.config/ackee`) elsewhere, as `projects.toml` and `engines.toml`. The launcher, `ackee` and the editor all write them, one at a time under a
lock, and each keeps any key it does not know.

**Projects.** `ackee new` and `ackee edit` add the project they touch and note when, so most
of the time the list fills itself. `list` shows the pinned projects first and then the most
recently opened. What it says about a project is read from the project as it is now: its
title, language, the engine checkout it builds against and the engine that last saved it. A
project whose folder has gone stays on the list, marked missing, until you remove it. `remove`
takes a project off the list and never touches its files. `scan` adds every project under a
folder, no more than three folders down unless `--depth` says otherwise; it does not look
inside `target`, `build`, `dist` or hidden folders.

**Engines.** An engine is a source checkout and the folder its programs were built in. `add`
without a folder lists the engine this `ackee` is from; with one it lists that checkout, with
its programs in `--bin` or else in its `target/release` or `target/debug`, whichever has them.
An engine's id comes from its `--label` or its folder's name. `list` says whether each is
ready, not built or missing. The first engine added is the default, the one new projects use;
`default` changes it.

`--json` prints what the MCP tools `launcher.projects` and `launcher.engines` return.

### `ackee retarget`

```text
ackee retarget [project-dir] [--engine <checkout-dir>]
```

Points a project at an engine: the one this `ackee` belongs to, or the checkout `--engine`
names. A project names its engine in one place, the `ackee` path dependency in a Rust
project's `Cargo.toml` or `find_package(ackee ... PATHS ...)` in a C++ project's
`CMakeLists.txt`. That one path is rewritten, and `[project] engine` in `ackee.toml`; every
other line, comment and space stays as it was. Use it after moving the engine's folder, or to
build a project against another checkout.

A file whose path cannot be recognised (the crate taken by version, the `find_package` call
using a variable) is not guessed at: nothing is written, and the message names the line to
change and what to write there. The debugger's launch files (`.vscode`, `.vs`) still name the
old engine's programs afterwards; delete them and `ackee edit` writes new ones.

Anything started by `cargo test` or `cargo run` inside the engine's checkout keeps these lists
under `target/ackee-user` instead (`.cargo/config.toml` sets `ACKEE_USER_DIR`), so the tests'
temporary projects never appear in yours.

## `ackee doctor`

```text
ackee doctor [--json] [--skip <id,id,...>]
ackee doctor macos|ios [--remote <mac>] [--json]
```

Checks this machine for what the engine needs and says how to fix what is missing. It
installs and changes nothing. Each check is ok, a warning or missing:

| Check (`id`) | What it looks for | When absent |
|---|---|---|
| `rust`, `cargo` | Rust at the engine's minimum (1.97.1) or newer | missing |
| `msvc`, `windows_sdk` | On Windows: Visual Studio or its Build Tools with the C++ tools, and a Windows SDK. Visual Studio older than 17.8 is a warning, since Rust still builds | missing |
| `cc` | Elsewhere: a C and C++ compiler | missing |
| `cmake` | CMake 3.28 or newer, which builds C++ projects | missing |
| `player`, `editor` | `ackee_player` and `ackee_editor` beside `ackee`, the same version as it | missing |
| `launcher` | `ackee_launcher` beside `ackee`, the same version as it | warning |
| `dxc`, `agility` | On Windows: the optional libraries, each with what a game loses without it | warning |
| `dlss` | On Windows: whether DLSS is set up, and if not, whether [NVIDIA's Streamline SDK is on this computer](../upscaling.md#setting-up-dlss), with the command that sets it up | warning |
| `steam` | The Steam shim and Valve's library | warning |
| `gpu` | The adapter, backend and driver the engine would draw with; a software renderer is a warning | warning |
| `disk` | Free space where builds go (`CARGO_TARGET_DIR`, or `target` in the checkout); under 60 GB is a warning | warning |

The exit status is non-zero when something needed is missing; warnings do not change it.
`--skip` leaves checks out by id (`programs` for the player and the editor together): `gpu` takes
a few seconds on D3D12. `--json` prints the same
findings for a program to read, each with its `id`, `title`, `status`, `detail` and, where
there is something to fix, `fix`. `RUSTC`, `CARGO` and `CMAKE` name the tools to check where
they are not the ones on the `PATH`.

`ackee doctor macos` and `ackee doctor ios` check a Mac for building games for Apple's platforms:
the macOS and Xcode versions, the iOS SDKs, the Rust targets, free disk space and memory. It is
this Mac, or with `--remote` one that `ssh <mac>` logs in to with a key
([What you need](../macos.md#what-you-need)).

## `ackee samples` and what the engine says about itself

```text
ackee samples [--json]
ackee new --templates --json
ackee --version --json
```

`ackee samples` lists the samples the engine comes with: each one's name, its title and the
languages it is in.

```text
ackee samples copy <name> [--lang cpp|rust|graph] [--dir <parent-dir>] [--as <folder>]
```

`ackee samples copy` copies a sample out of the engine as a project of your own, into
`<parent-dir>/<folder>` (default: the current folder, and the sample's name). A sample reaches
beside itself for its scene and assets (`../blaster_assets/`), from its manifest, its build
files and its sources alike. So the copy keeps the sample's layout: the project and every
sample folder it names are copied side by side, and no path between them changes.

```text
my_blaster/blaster_rust/      the project: run, edit and build this one
my_blaster/blaster_assets/    what it reaches for
```

Only how the project finds the engine is rewritten: a Rust sample's `Cargo.toml`, which takes
everything from the engine's workspace, becomes a standalone one with the SDK by path, and a
C++ sample's `find_package` names the engine's folder. The copy is added to the launcher's
list.

The three `--json` forms are how the Ackee Launcher asks an engine about
itself, since it links none:

- `ackee --version --json`: the version, the scripting ABI's major and minor, the commit and
  the Rust compiler it was built with, the build profile, the checkout it belongs to, and
  where its player, editor and launcher are (null for one that is not built). Without
  `--json` it prints `ackee 0.1.0` (a downloaded build adds its channel, commit and date); an engine from before these answers
  prints that line either way, which is how the launcher knows it is one.
- `ackee new --templates --json`: the blank project and the starter templates, each with its
  name, title, description, languages, page in the book and picture; and `graphics`, the
  switches `--graphics` takes and its presets of them.
- `ackee samples --json`: each sample's name, title, description, picture, and the project
  folder for each language.

## Environment variables

| Variable | |
|---|---|
| `RUSTC`, `CMAKE` | The Rust compiler and the CMake that `ackee doctor` checks (default: the ones on the `PATH`); `CARGO` likewise |
| `ACKEE_LAUNCHER` | The launcher `ackee launcher` starts, and that the editor starts when it is opened with no project (default: `ackee_launcher` next to them) |
| `ACKEE_USER_DIR` | Where the Ackee Launcher's lists of projects and engines are kept (default: your settings folder; see [`ackee projects`](#ackee-projects-and-ackee-engines)) |
| `ACKEE_FAKE_DLC` | DLC app ids, separated by commas, that a run owns on any platform services backend, with store pages opening without a store: for tests and screenshots of what a buyer sees (see [Platform services](../platform-services.md#dlc)) |
| `ACKEE_ENGINE_ROOT` | The engine checkout that `ackee new` points projects at and `ackee package --static` builds against (default: the tree `ackee` was built from) |
| `ACKEE_LOG` | What the engine, the player, the editor and `ackee mcp` log, in `tracing`'s filter syntax: `debug`, or `warn,ackee_render=debug` for one crate in detail (default: `info`). `RUST_LOG` is read when `ACKEE_LOG` is not set; a filter that does not parse is reported and ignored |
| `ACKEE_DXC_DIR`, `ACKEE_AGILITY_DIR`, `ACKEE_DLSS_DIR` | Where `ackee package` takes the DXC libraries, the Agility SDK (its `D3D12` folder) and the DLSS libraries from on Windows (default: beside `ackee`) |
| `ACKEE_IOS_TEAM` | The Apple developer team `ackee run --device` signs with when neither `--team` nor `[ios] team` says |
| `ACKEE_STEAM_DIR` | Where `ackee package` takes the Steam shim (`ackee_steam.dll`, `libackee_steam.so`) from for a game with a Steam app id (default: beside `ackee`) |
| `STEAMWORKS_SDK` | Valve's Steamworks SDK (the folder with `public/steam/steam_api.h`): `cargo build -p ackee_steam` builds the shim against it, and `ackee package` takes Valve's library from its `redistributable_bin` when it is not beside the shim |
| `SENTRY_AUTH_TOKEN` | The token `ackee package --upload-symbols` uploads debug symbols with; never written anywhere |
| `ACKEE_PLAYER` | The player `ackee run` and `ackee package` use (default: `ackee_player` next to `ackee`) |
| `ACKEE_SERVER` | The dedicated server `ackee run --server` and `ackee package --server` use (default: `ackee_server` next to `ackee`) |
| `ACKEE_SERVER_LINUX` | The Linux server `ackee package --server --target linux` ships when `--server-exe` does not say |
| `RHUBARB` | The Rhubarb Lip Sync program `ackee lipsync` runs (default: the one on the `PATH`) |
| `ACKEE_THREADS` | Engine worker threads, overriding `[engine] threads` in `ackee.toml` (default: available parallelism minus one). `ACKEE_THREADS=1` runs the engine single-threaded, which is what parity and determinism compare against |
| `CARGO` | The Cargo executable used to build Rust modules and static players (default: `cargo`) |
| `CARGO_TARGET_DIR` | Honored when building Rust modules |

## The player

`ackee_player` runs games; `ackee run` and packaged games start it for you.

```text
ackee_player --module <path>... [--graph name=dir]... [--scene level.ron [--input input.ron]]
             [--pack game.ackpak] [--component <Type|module.Type>]...
             [--replay r.ron] [--record r.ron] [--report r.json] [--save-dir dir]
             [--frames N] [--screenshot out.png | --simulate] [--no-hot-reload] [--mute]
             [--record-pipelines] [--sequence s.sequence.ron] [--threads N]
             [--record-take take.sequence.ron [--take-targets A,B/C]]
             [--title T] [--window-size WxH] [--no-vsync] [--hdr] [--keep-open-on-escape]
             [--render-pipeline forward|deferred]
             [--backend auto|vulkan|dx12] [--low-latency off|on|boost]   (the window only)
             [--dynamic-resolution BUDGET_MS[,MIN,MAX] | --no-dynamic-resolution]   (the window only)
             [--pipelined-rendering | --no-pipelined-rendering]   (the window only)
             [--frame-generation | --frame-generation-mode off|2x|3x|4x|5x|6x|dynamic |
              --no-frame-generation]   (the window only)
             [--frame-rate-limit FPS]                       (the window only)
             [--window-mode MODE] [--monitor N]             (the window only)
             [--splash KEY=VALUE,...] [--window-icon FILE]  (the window only)
             [--headless-size WxH] [--frame-times WARMUP] [--perf-report report.json]
                                                            (with --screenshot)
             [--capture dir [--capture-samples N] [--capture-fps FPS] [--capture-from FRAME]
              [--capture-exr half|float] [--capture-passes depth,normals,motion,id]
              [--capture-burn-in TITLE]]
             [--profile trace.json] [--profile-port PORT [--profile-wait]]
             [--trace run.ackt] [--anim-trace run.animtrace]
             [--cvar name=value]... [--cvar-profile NAME]
             [--console-replay lines.txt] [--console-record lines.txt]
             [--live-link PORT]
             [--project ackee.toml] [--physics-debug] [--require-deterministic]
             [--listen addr:port [--token-key FILE]... [--audience HEX] [--insecure]
              | --connect host:port [--token TOKEN]] [--build-id ID]
             [--crash-test panic|native|stack-overflow] [--crash-dsn DSN]
             [--telemetry-endpoint URL] [--game-asks-consent]
             [--locale TAG | -language STEAM_NAME]
ackee_player [--game game.toml] [options]
ackee_player --build-features
```

`--locale pt-BR` picks the string tables' locale, and `-language brazilian` does the same with
the language name Steam passes a game started from it when the player chose a language (see
[Accessibility](../accessibility.md)); a name Steam does not use is warned about and ignored.

`--graph name=dir` loads a graph module after the module libraries. `--component` names the
components of the demo cube and is only used without `--scene`. `--require-deterministic`
refuses to run unless the player was built with deterministic physics (`ackee run` passes it
for projects that ask for it), and `--build-features` prints the Cargo features it was built
with.

`--listen` hosts the game once the level has loaded (a listen server with a local player);
`--connect` joins a server under a random client id.

`--physics-debug` starts with collider outlines and joints drawn over the game; **F3** toggles
them in any running game.

`--crash-dsn` names where crash reports are sent and `--telemetry-endpoint` where telemetry is
(`ackee run` passes the project's `[crash] dsn` and `[telemetry] endpoint`); each goes only with
the player's consent, which the engine asks for on first launch unless `--game-asks-consent`
(the project's `[privacy] prompt = "game"`) says the game asks itself. `--crash-test panic|native|stack-overflow` crashes on purpose as soon as the crash reporter is set
up — a panic, a write through a null pointer or a stack overflow — so a packaged game's crash
reports can be checked end to end (see [Logs and crash reports](../crash-reports.md)).

`--simulate` runs without a window or GPU (physics, gameplay and audio bookkeeping only), which
is how tests compare games quickly. With `--pack`, `--scene` and `--input` are names inside the
pack.

`--screenshot` renders offscreen at 1280x720, or at `--headless-size WxH`; `--window-size` is
for windows only, so a packaged game's configured size doesn't change what a screenshot run
renders. `--frame-times WARMUP` also times each of those frames, waiting for the GPU before it
does, and prints a summary — how `docs/perf.md` measures whole samples.

`--no-vsync` starts the window with V-Sync off: no waiting for the display, and no tearing
where the GPU offers Mailbox (Immediate, which tears, where it does not). `--frame-rate-limit FPS`
starts it held to that many rendered frames a second (1 to 1000; 0, the default, is none). Both
are only where the window starts: a game changes them while it runs with `vsync`, `vsync_mode` and
`frame_rate_limit` by name ([V-Sync and the frame rate limit](../gameplay-api.md#v-sync-and-the-frame-rate-limit)),
and neither changes a `--screenshot`, `--simulate` or `--capture` run.

`--window-mode windowed|borderless_window|borderless_fullscreen|fullscreen` and `--monitor N`
override `[window] mode` and `monitor` for one run (ABI 1.20). Alt+Enter in the windowed player
goes between a window and the last fullscreen mode, whatever either says.

`--splash background=#rrggbb,track=#rrggbb,fill=#rrggbb,progress_end=N,image=PATH` (and `text`,
`font` and `text_color`; a `%`, `,` or `=` in a value is written `%25`, `%2C` or `%3D`) overrides
`game.toml`'s `[window.splash]`, shown while the renderer builds its pipelines
([The startup splash](../rendering.md#the-startup-splash)). `--window-icon icon.ico|icon.png`
is the window's icon where the executable has none of its own; `ackee run` passes
`[package] icon`.

`--backend auto|vulkan|dx12` overrides `[window] backend` for one run: the GPU backend the window
renders with, falling back to the other and then to GL where its device will not come up. A
player's choice saved from the game's options (`backend` by name) wins over both, and
`WGPU_BACKEND` over everything; `--screenshot` and `--simulate` runs keep what `WGPU_BACKEND` gives
them. `ackee run` passes the project's.

`--frame-generation-mode off|2x|3x|4x|5x|6x|dynamic` overrides `[window] frame_generation` for one
run; `--frame-generation` is `2x` and `--no-frame-generation` is `off`. Only a window generates frames; a `--screenshot` or `--simulate` run keeps the setting and
never generates one ([Frame generation](../upscaling.md#frame-generation)). With `--frames N` a
windowed run prints how many images it presented, how many were generated and at what rates, and
the rendered frame times with their 1% lows.

`--low-latency off|on|boost` overrides `[window] low_latency` for one run: the GPU driver's low
latency mode, which is NVIDIA Reflex on an NVIDIA GPU with Vulkan or Direct3D 12 and nothing
anywhere else ([NVIDIA Reflex](../low-latency.md)). Only a window has it, and a run on a fixed
time step (a replay) holds it off. With `--frames N` a windowed run prints its latency when it
ends: the engine's own measure, and the driver's report where there is one.

`--capture dir` writes every frame as a PNG while the game runs, accumulating `--capture-samples` sub-frames into each one; it is `ackee render`'s loop in the player, for capturing a replay at the window's own size.

`--dynamic-resolution`, `--pipelined-rendering`, `--keep-open-on-escape` and `--render-pipeline`
override `[window]` and `[render]` for one run. `--record-pipelines` adds the pipelines a run
built on demand to the level's list ([Pipelines warmed before
play](../macos.md#pipelines-warmed-before-play)). `--live-link` is how `ackee run --device --live`
reaches the game. The profiling and tracing options are in [Profiling](../profiling.md), and the
console's in [The console](../console.md).

## `ackee mcp`

Serves the Model Context Protocol, so an assistant can work on the project. See
[AI assistants](../assistants.md) for how to point one at it, and
[MCP tools](mcp-tools.md) for everything it offers.

```text
ackee mcp [--stdio] [project-dir] [--scene level.ron] [--allow read,edit,code,build,run,live,network]
          [--module built-module]...
ackee mcp --attach [project-dir]
```

`--stdio` says what the plain command does; batch scripts and the Python package
(`ackee.headless`, see [Pipeline scripting](../pipeline.md)) start the server with it.

The protocol goes over stdin and stdout; the server's own logs go to stderr. `--scene` opens
a scene other than the project's startup one. `--allow` replaces `[mcp] allow` from
`ackee.toml` for this run; the default is everything but `live` and `network`. `--module` loads a
built gameplay module, so the tools know its components' properties; pass a copy where a build
may replace the file.

`--attach` does not serve anything itself: it connects to the editor already open on the
project (`ackee edit --mcp`) and passes bytes between this process's stdin and stdout and
that editor's socket, so an assistant that speaks stdio can drive a window. The editor writes
where to find it, and the token to use, to `<project>/.ackee/mcp.json`.

## The dedicated server

`ackee_server` runs a scene-based game for its clients, with no window, renderer or audio;
`ackee run --server` and packaged servers start it for you.

```text
ackee_server --module <path>... [--graph name=dir]... --scene level.ron [--input input.ron]
             [--pack game.ackpak] [--project ackee.toml] [--listen addr:port] [--frames N]
             [--token-key FILE]... [--audience HEX] | [--insecure]
             [--report r.json] [--save-dir dir] [--threads N] [--quiet] [--cvar name=value]...
             [--status addr:port] [--fleet agones|none] [--drain-seconds N]
             [--record replay.acknrep [--record-window SECONDS]]
ackee_server [--config server.toml]
```

It listens on `--listen` (default: every interface, on the `[net]` port), steps the game at the
`[net]` tick rate in real time, and prints when clients join and leave (and a status line once a
minute; `--quiet` turns both off). It runs until it's stopped, or for `--frames` frames; then it
disconnects its clients and writes `--report`. Started without a module or scene, it reads
`server.toml` next to itself.

It admits only clients with a connect token signed by a key given with `--token-key` (Phase
69c), for its audience (`--audience`, or the random one it prints) or for any; `--insecure` lets
anyone in and says so ([Networking](../networking.md#who-may-join)).

`--status` serves the server's health, state and metrics on a port of its own, `--fleet agones`
reports to Agones, `--drain-seconds` is how long a server asked to stop waits for its players,
and `--record` writes the session for replays, all of it or the last `--record-window` seconds
([Dedicated servers in production](../networking.md#dedicated-servers-in-production)).

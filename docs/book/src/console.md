# The console

Ackee keeps its settings that can change while a game runs in one registry of **console
variables**, and has a drop-down **console** to show and set them, run commands and turn on
stat lines (Phase 85b and 85c, ADR 0106).

## Console variables

Each variable has a name with a category in front (`r.` rendering, `a.` audio, `net.`
networking, `trace.`, `console.`, `core.`, `platform.`, `tools.`), a kind with a range (a flag,
an `auto`/`on`/`off` switch, a number, text or one of a list of words), a default, a help line,
and a scope:

- **shipping** variables work in every build, the game a player bought included:
  `r.render_tier`, `r.ray_tracing`, `r.dlss`, `core.threads`, `a.master_volume`;
- **development** variables work only in the editor, `ackee run`, tests and test builds:
  `r.shader_dir`, `r.backend_fail`, `net.lag_ms`, `platform.fake_dlc`. A shipping build refuses
  them from every source and ignores their environment variables.

A value can come from five places, and the highest one given wins:

| Source | How |
|---|---|
| The console | the drop-down, the editor's Console tab, MCP's `console.set` and `console.run` |
| The command line | `--cvar name=value`, as often as needed |
| The environment | the variable's old `ACKEE_*` name (below) |
| A profile | `[cvars]` in `ackee.toml` (or the packaged `game.toml`) |
| The default | the definition |

A value that is not of the variable's kind or is outside its range is refused with what it
takes (`` `9000` is not a value of `net.lag_ms`, which takes 0..=5000 ``), never clamped.

### Profiles in ackee.toml

```toml
[cvars]
profile = "high"            # applied unless --cvar-profile names another
r.gpu_breadcrumbs = true    # applied whichever profile is chosen

[cvars.profiles.high]
r.ray_tracing = "auto"

[cvars.profiles.low]
r.ray_tracing = "off"
r.voxel_settle = "off"
a.max_voices = 24
```

A dotted name is the variable's name, quoted or not. `ackee package` copies `[cvars]` into the
game's `game.toml`. `ackee_player --cvar-profile low` picks a profile.

### The old environment variables

Every `ACKEE_*` switch the engine used to read keeps working as an alias of its variable, so
scripts and CI are unchanged: `ACKEE_MESH_SHADERS=off` is `r.mesh_shaders=off`. The ones moved:

| Variable | Environment | Scope |
|---|---|---|
| `r.ray_tracing`, `r.mesh_shaders`, `r.gpu_driven` | `ACKEE_RAY_TRACING`, `ACKEE_MESH_SHADERS`, `ACKEE_GPU_DRIVEN` | shipping |
| `r.dlss`, `r.ray_reconstruction`, `r.render_tier` | `ACKEE_DLSS`, `ACKEE_RAY_RECONSTRUCTION`, `ACKEE_RENDER_TIER` | shipping |
| `r.mega_geometry`, `r.opacity_micromaps` | `ACKEE_MEGA_GEOMETRY`, `ACKEE_OPACITY_MICROMAPS` | shipping |
| `r.dxc`, `r.dxc_cache`, `r.dxc_cache_dir` | `ACKEE_DXC`, `ACKEE_DXC_CACHE`, `ACKEE_DXC_CACHE_DIR` | shipping |
| `r.ray_opaque_geometry`, `r.gpu_skinning`, `r.parallel_pipelines` | `ACKEE_RAY_OPAQUE_GEOMETRY`, `ACKEE_GPU_SKINNING`, `ACKEE_PARALLEL_PIPELINES` | development |
| `r.voxel_rows`, `r.voxel_settle` | `ACKEE_VOXEL_ROWS`, `ACKEE_VOXEL_SETTLE` | development |
| `r.shader_dir`, `r.backend_fail`, `r.dlss_splice`, `r.dlss_dir`, `r.graphics` | `ACKEE_SHADER_DIR`, `ACKEE_BACKEND_FAIL`, `ACKEE_DLSS_SPLICE`, `ACKEE_DLSS_DIR`, `ACKEE_GRAPHICS` | development |
| `a.microphone` | `ACKEE_NO_MICROPHONE` (set at all: off) | shipping |
| `core.threads`, `core.log`, `core.locale` | `ACKEE_THREADS`, `ACKEE_LOG`, `ACKEE_LOCALE` | shipping |
| `core.assets` | `ACKEE_ASSETS` | development |
| `platform.fake_dlc` | `ACKEE_FAKE_DLC` | development |
| `tools.gpu_software` | `ACKEE_GPU_SOFTWARE`, `ACKEE_BAKE_SOFTWARE` | development |

The variables of the test harness (`ACKEE_REQUIRE_GPU`, `ACKEE_TEST_OUTPUT`, `ACKEE_BLESS`,
`ACKEE_PARITY_ONLY`), of build scripts (`ACKEE_BUILD_COMMIT`) and of the `ackee` tool's paths
(`ACKEE_PLAYER`, `ACKEE_ENGINE_ROOT`, `ACKEE_DXC_DIR`, `ACKEE_AGILITY_DIR`, `ACKEE_STEAM_DIR`)
stay environment variables: they belong to a run of a tool, not to a running engine.

The new ones: `r.gpu_breadcrumbs` ([Profiling](profiling.md#gpu-crash-breadcrumbs)),
`a.master_volume` and `a.max_voices`, `net.lag_ms`, `net.jitter_ms` and `net.loss` (simulated
conditions on the packets a session receives, from the next session started),
`net.allow_cheats`, the `trace.*` variables and `console.key`; and Phase 88's
`net.compression`, `net.adaptive_budget` and `net.parallel_snapshots_from` (see
[Networking](networking.md#replication-at-scale)).

A shipped game is a shipping build unless its `[debug]` says it is a test build:

```toml
[debug]
development = true    # the console opens, and development variables work
```

## The drop-down console

In a development build's window, the backquote key (`` ` ``, left of 1) drops the console down
over the game; `[debug] console_key` (or `console.key`) picks another key, or `none`. A line is:

- a variable's name, which shows it: `r.ray_tracing = auto (default)`;
- a name and a value, which sets it: `net.lag_ms 120`;
- a command and its arguments.

Up and Down walk the lines already run, Tab completes a name, Enter runs the line and Escape
closes the console. While it is open the console has the keyboard: gameplay sees no keys, and an
input recording made meanwhile records none, so it replays the same.

| Command | Does |
|---|---|
| `help [name]` | what a command or variable does: its kind, range, default, scope and environment name |
| `find <text>` | the variables and commands whose name or help has the text |
| `reset <name>` | forgets the value the console gave a variable |
| `stat [name\|none]` | shows or hides a stat (below) |
| `exec <file>` | runs a file's lines (`#` starts a comment) |
| `echo <text>`, `history` | prints the text; the last lines run |
| `trace.start [s]`, `trace.stop`, `trace.save [file]`, `trace.hitch <ms\|off>` | traces ([Profiling](profiling.md#traces)) |

### Stats

| Stat | Shows |
|---|---|
| `stat fps` | frames a second and the frame time, smoothed |
| `stat unit` | the frame, the main thread's busy time (the game), the render thread's, and the GPU's frame |
| `stat gpu` | the GPU's frame and its longest passes |
| `stat memory` | CPU memory by tag (the ledger, switched on) and the renderer's video memory |
| `stat net` | each connection's round trip, packet loss and traffic |
| `stat audio` | positioned voices, sounds started and the buses' volumes |

A stat turns the profiler on while it shows, as the performance overlay does.

### Cheats

A command or variable can be a cheat. Playing alone, cheats run. In a networked session they are
refused unless the host allows them: a host with `net.allow_cheats` on runs them, and a client is
refused them (the host's answer is not yet sent to clients).

### Replaying a session

`--console-record lines.txt` writes every line run, with its frame, when the game ends;
`--console-replay lines.txt` runs them again on the same frames, also in a headless run. A
session replayed into a fresh console prints the same and leaves the same values (tested).

### Fogbound's console

Fogbound wrote a console of its own (3,391 lines) before the engine had one. It lives in
Fogbound's repository and stays there; the engine's is what a new game gets, and what Fogbound
can move onto when its commands are registered through the ABI.

## The editor and MCP

The editor's **Console** tab has a command line: lines run there act on the editor's process
(its renderer, its play session), and what they print goes into the log. MCP has
`console.cvars` (list with values, sources, ranges and help), `console.set` (set or reset) and
`console.run` (run lines and return their output); see [MCP tools](reference/mcp-tools.md).

## Modules' own variables and commands

Gameplay modules cannot register variables or commands yet: that takes a step of the C ABI
(planned as 1.51), with `cvar_register`, `cvar_get` and `console_command_register`. Until then a
profile or `--cvar` may already name a module's variable; the value waits for the name to be
registered.

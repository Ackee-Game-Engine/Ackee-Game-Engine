# ADR 0149: DLSS and Reflex through NVIDIA Streamline

- **Status:** Accepted
- **Date:** 2026-12-24
- **Phase:** 117 (DLSS 4.5)
- **Replaces:** in [ADR 0047](0047-temporal-upscalers.md) and
  [ADR 0048](0048-frame-generation-and-presentation.md), NGX without Streamline and the
  `ackee_ngx` shim, and for DLSS Frame Generation the engine presenting the frames itself; in
  [ADR 0126](0126-nvidia-reflex.md), Reflex without Streamline, for a window Streamline serves
- **Builds on:** [ADR 0076](0076-the-engines-own-changes-to-wgpu-hal.md) (the engine's own changes
  to wgpu-hal)

## Context

The engine reached DLSS through NGX, NVIDIA's lower layer, with a C++ shim of its own, and Reflex
through the driver's two interfaces. ADRs 0047 and 0048 passed over Streamline, NVIDIA's own way of
integrating both, because it stands between a program and its swapchain, and wgpu owns that.

Three things changed. DLSS Multi Frame Generation's dynamic mode exists only in Streamline.
NVIDIA supports Frame Generation only through it. And the engine's own pacing of generated frames
turned out to be where their latency came from ([`perf.md`](../perf.md), *NVIDIA Reflex*): about
three frame intervals between a frame's input being read and its presentation, which no setting of
Reflex's could take out. The owner decided on 2026-11-11 to switch.

## Decision

### Streamline is a library the engine finds, or does not

`ackee_streamline` declares Streamline's C interface in Rust and looks it up in `sl.interposer.dll`
at run time. There is no C++ in it, so building the engine needs no SDK, and `ackee_ngx`, which
did, is gone. The tests hold every structure to the sizes and offsets NVIDIA's own headers compile
to where the SDK is on the machine.

It is started only where all of this holds, and otherwise the renderer is made exactly as before
and the log says why:

- a window's renderer asked for DLSS or a low latency mode (a headless run, a replay's screenshot,
  parity, the editor and a test that says nothing never do);
- `r.streamline` (`ACKEE_STREAMLINE`) does not say `off`;
- the machine has an NVIDIA GPU, asked of DXGI before anything of NVIDIA's is loaded;
- the files are beside the executable, or in `ACKEE_DLSS_DIR`;
- both of NVIDIA's signatures on the interposer verify: the certificate Windows trusts, and the
  nested one made with NVIDIA's own key, whose hash the engine carries. The file is held open
  against writing from the check until it is loaded. The interposer checks its plugins itself;
- the GPU the renderer would use runs DLSS or Reflex.

Streamline is process-wide and serves one device. A second renderer made meanwhile is made without
it, and it is shut down before the device it serves is, after which another may start, for the same
graphics API. For the other it is refused, and from then on for both: NVIDIA's libraries throw a
C++ exception while they set themselves up for Direct3D 12 in a process where they ran on Vulkan,
which nothing outside them can catch, and crash when Vulkan follows that. So a window whose first backend fails after Streamline started has the second without
DLSS. If Streamline reports an exception of its own as the device is made, the engine never calls it
again in that process.

**Its own updates are off.** Streamline can ask for newer versions of its plugins and of DLSS
while a game runs. A game made with Ackee contacts nobody its author did not choose to contact, so
the engine never asks. Two things of the player's own machine remain, and are the same for every
game with DLSS: NVIDIA's display driver starts its updater (`nvngx_update.exe`) when any program
starts DLSS, which it did with the old shim too and which no setting of Streamline's covers; and the
NVIDIA app can replace the plugins and the models, and what it put there is what runs.

### Where it stands

*Manual hooking*, in NVIDIA's terms: the engine does not link the interposer in place of the
system's libraries, it routes to it only what Streamline has to see. That is one patch to the
vendored wgpu-hal ([`PATCHES.md`](../../third_party/PATCHES.md), wgpu-hal 12).

- **Vulkan:** the instance is made from the interposer's entry points, so the device and the
  swapchain go through it and it adds the extensions, features and queues it needs.
- **D3D12:** the device is made as ever. The command queue is made through Streamline's proxy of
  the device, and the window's swapchain through its proxy of the factory.

### Each frame

One frame token is made per frame, with the camera's matrices, jitter and the scales of the motion
vectors. Buffers are tagged for that token with the state each is in, which the engine puts them in
with a pass of its own just before: Streamline does no state tracking for the engine. Super
Resolution and Ray Reconstruction record into the frame's command buffer, as they did (ADR 0076).

### Frame Generation is NVIDIA's from the swapchain down

With DLSS drawing, Frame Generation on and Reflex running through Streamline, the engine presents
once per frame it draws, and Streamline generates, composites the interface, presents and paces.
The engine hands it the scene without the interface, and the interface as a buffer of its own. The
engine's presenter and its pacer (ADR 0048) stand aside, and run as they did for FSR 3, which is
what every other GPU gets.

- **The plugin is loaded only while frames are generated**, because it takes the swapchain over
  when it is there at all. Turning generation on or off lets the generator go, discards the
  swapchain, loads or unloads the plugin and makes the swapchain again.
- **Reflex cannot be off meanwhile.** NVIDIA's plugin refuses to run without it, so a mode asked
  for as `off` runs as `on` while DLSS generates frames, and what was asked for comes back after.
- **V-Sync on Vulkan is off meanwhile**, which is a limit of the plugin's; D3D12 keeps it.
- **An scRGB window** (16-bit float) generates with FSR 3, because the plugin takes no such
  swapchain.
- **Only the window in front.** NVIDIA's plugin generates nothing for a window without the
  keyboard focus. The engine neither works round that nor reports it as a fault.
- **A short pause after each new swapchain.** The plugin (2.14.16) generates for some 40 frames,
  stops for about 0.12 s and goes on, on Vulkan and D3D12 alike, after a start, a resize or a
  switch from off to on. The options stay the same, it reports no fault, and the drawn frames keep
  coming. The windowed test counts once that is over.

**What NVIDIA asks of a game, the engine does.** Nothing is generated while the game is paused or
loading, or while the game says it shows a full-screen menu (`frame_generation_paused`); motion
blur is halved while frames are generated, since each covers half the time.

### How many frames

`frame_generation` is `off`, `2x` to `6x` or `dynamic`; `frame_generation_max` says what the
machine does. More than the machine does is given as the most it does. With V-Sync on, more than
the display shows is given as what NVIDIA's guide allows for its rate.

`dynamic` on D3D12 is NVIDIA's own (driver 595.41 or newer). Streamline has none for Vulkan, so
there the engine picks the count each frame, to reach the display's rate or
`frame_generation_target`: it goes up only after a run of frames that needed it and comes down
sooner. Streamline takes a changed count without a new swapchain. The engine does not call its own
by NVIDIA's name, and it goes when Streamline has one there.

### When a frame starts

- **Through Streamline**, Reflex holds the start of the frame, and it sees the generated frames.
  Nothing is added.
- **Without it** (FSR 3 on an NVIDIA GPU, through ADR 0126's path) the driver looks for a queue in
  front of the GPU and there is none: a frame waits for the render thread to finish the one before,
  and then for the presenter to show it. `FrameStart` holds the frame's start by what those two
  waits came to over the last few frames, less 1.5 ms, and gives time back at once when a frame
  comes late.

### Which model

`dlss_model` is `auto`, `transformer`, `cnn` or `transformer_2` (DLSS 4.5's second generation).

| | DLAA, Quality, Balanced | Performance | Ultra Performance |
|---|---|---|---|
| `auto`, RTX 40 and newer | K | M | L |
| `auto`, RTX 20 and 30 | K | K | K |
| `transformer` | K | K | K |
| `transformer_2` | M | M | L |
| `cnn` (deprecated by NVIDIA) | E, and F for DLAA | E | F |

NVIDIA's guide calls L and M "peak performant on RTX 40 series GPUs and above", and its own table
shows why: at 4K in Performance mode an RTX 3070 takes 11.1 ms for M against 5.05 ms for K. So on
the older cards `auto` keeps the first-generation model in every mode.

NGX does not say which model it runs, and may run another: the player can choose one for every game
in the NVIDIA app. The models differ in the video memory they hold, so a model that is not the
mode's default is checked by that, `dlss_model_active` says which it is, and the log says when it
is not the one asked for.

Ray Reconstruction runs NVIDIA's default, preset F, on every RTX card, as its guide recommends.

### Packaging

`ackee package` carries the files `scripts/fetch-dlss.ps1` took from a Streamline SDK: production
builds, x64, each feature's plugin with the library it loads, and four texts (Streamline's licence,
the NVIDIA RTX SDKs licence, the Reflex SDK licence and the notices of what is built into DLSS).
It refuses one of NVIDIA's development builds. None of it is in the repository.

## Consequences

- **Latency with DLSS Frame Generation is about a third of what it was**: on the villa at 4K the
  driver's own figure went from 60.3 ms to 18.1 ms on Vulkan. `docs/perf.md` has the tables.
- **On Vulkan the interposer costs about 0.4 ms a frame**, whether or not a feature runs; on D3D12
  nothing that can be measured. It is not a plugin's cost: with one plugin or five it is the same.
- **A game starts about three seconds later**, in NVIDIA's checks of what the GPU can do. A game
  that wants neither DLSS nor Reflex can say `r.streamline = off`.
- Nothing changes on another vendor's GPU, on another platform, or without the files.
- An interposer is in the process: the book says what that means for RenderDoc, overlays, the
  D3D12 debug layer and crash reports.
- The rebase of wgpu-hal onto each wgpu release has one more change to carry.
- 3× to 6× and both dynamic modes are built and have not been seen running: the machine they were
  built on has an RTX 4070, which does 2×.

## Alternatives considered

- **Staying on NGX.** It does Super Resolution and Ray Reconstruction equally well: the images are
  the same and the cost is lower by the interposer's 0.4 ms on Vulkan. It has no dynamic mode, no
  supported Frame Generation, and left the engine to win back the latency NVIDIA's pacer already
  does without.
- **Both: NGX for upscaling, Streamline for generating.** Two integrations of one vendor's
  features, two sets of files in every package, and two paths to test on each API, for 0.4 ms on
  one of them.
- **Linking the interposer in place of `dxgi.lib`, `d3d12.lib` and the Vulkan loader.** NVIDIA's
  simplest route puts it under every renderer in every process, tests and the editor included.
- **Letting Streamline update itself**, as its samples do. A game would then download and run code
  its author never saw, from a server its author never named.

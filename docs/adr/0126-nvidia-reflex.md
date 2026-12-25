# ADR 0126: NVIDIA Reflex through the driver's own two interfaces

- **Status:** Accepted
- **Superseded in part by [ADR 0149](0149-nvidia-streamline.md):** a window NVIDIA Streamline serves
  has Reflex through its plugin; this is the path everywhere else. While frames are generated the
  engine now holds the frame's start itself
- **Date:** 2026-11-09
- **Phase:** 22 (upscaling, which left Reflex out)
- **Builds on:** [ADR 0048](0048-frame-generation-and-presentation.md) (the engine presents,
  through wgpu), [ADR 0058](0058-frame-pacing.md) (the frame rate limit),
  [ADR 0076](0076-the-engines-own-changes-to-wgpu-hal.md) (the engine's own changes to
  wgpu-hal), [ADR 0125](0125-abi-1-51.md) (ABI 1.51)

## Context

NVIDIA Reflex is the driver's low latency mode. It has three parts. The application calls a
**sleep** once a frame, before it reads input, and the driver holds it there just long enough
that the frame reaches the GPU as the GPU comes free: nothing waits in a queue with old input in
it. The application sends **markers** as its frame passes each stage (simulation, render submit,
present), each with the frame's number, so the driver knows where the frame is. And the driver
keeps a **report** of the last 64 frames' timestamps that the application can read back.

ADR 0047 and ADR 0048 chose NGX directly for DLSS and DLSS Frame Generation, without Streamline,
because Streamline interposes on presentation and wgpu owns the surface. Reflex came with
Streamline in NVIDIA's packaging, so the engine had none, and every latency figure it recorded
was its own ("Reflex is not integrated", in the roadmap, the book and `docs/perf.md`). That
packaging is not the only way in. The driver exposes Reflex through two interfaces of its own:

- **Vulkan:** the `VK_NV_low_latency2` extension. It is in the Vulkan registry, and in the `ash`
  0.38 the renderer already builds for wgpu-hal.
- **D3D12:** NVAPI, which is `nvapi64.dll` in the system directory, installed by the display
  driver. NVIDIA's `nvapi64.lib` is a stub: each function loads that library, asks its one
  export, `nvapi_QueryInterface`, for the function by a numeric id, and calls it. The ids and the
  structures are in NVIDIA's public headers under the MIT licence.

Neither needs the Reflex SDK, the NVAPI SDK or Streamline to be downloaded, linked or shipped.

What was read to write this: the Vulkan registry's `VK_NV_low_latency2`, NVIDIA's NVAPI headers
(for the declarations transcribed below), and Streamline's public source (MIT) for how NVIDIA
itself calls the two interfaces: its lock around the swapchain, its timeline semaphore, which
markers it sends on which. No code of Streamline's was copied.

## Decision

### A low latency layer with a driver behind it

`ackee_render::low_latency` is the whole of it: `LowLatency`, one per renderer, shared by the
threads a frame passes through, and behind it a `LatencyBackend`, the driver's mode. The layer
is named for what it does rather than for NVIDIA: a mode (`Off`, `On`, `Boost`), a sleep,
markers, a report, and `LatencyTechnology` to say whose it is (`NvidiaReflex` today, and
`#[non_exhaustive]`). Another vendor's mode is another `LatencyBackend`; nothing above the trait
names NVIDIA except to print the technology's name.

The backend trait is small: `set_sleep_mode`, `sleep`, `marker`, `timings`, an optional
`status`, and `reconfigure`, which runs a surface reconfiguration with no call into the backend
under way. Three implement it: `vulkan::VulkanLowLatency`, `nvapi::NvapiLowLatency`, and
`fake::FakeLatency`, which writes down what it is told and waits as a driver keeping a least
interval would, for tests on a machine without the mode.

A mode that is not there is never an error. `LowLatency::availability()` gives the technology or
an `Unavailable` that reads as a sentence: not asked for, no window, a backend without one (GL,
WebGPU, Metal), not an NVIDIA GPU, or a driver that does not offer it. A mode asked for is kept
and does nothing.

### Asked for, never assumed

As DLSS is ([ADR 0047](0047-temporal-upscalers.md)): only a window's renderer made after
`ackee_render::allow_low_latency(true)` has a driver's mode, and the windowed player is what
calls it. `r.low_latency` (`ACKEE_LOW_LATENCY`) goes over it: `off` makes the device and the
swapchain exactly as a machine without the mode makes them. A headless run, a capture, parity,
the editor and every test that does not ask have a `LowLatency` that is unavailable ("the
renderer draws to no window"), which sends nothing and never waits.

A run on a fixed time step (a replay) is **held**: `LowLatency::hold(true)` leaves the driver
alone whatever mode is asked for, as dynamic resolution is held in such a run. So the mode
cannot change what a run that must reproduce itself does, on any machine. It could not change
what a simulation computes in any case: it moves when a frame starts, and a fixed step does not
read the clock.

### Vulkan: `VK_NV_low_latency2`

- **The device** is made with the extension where the mode was asked for and the driver offers
  it, by the path that already makes the device for RTX Mega Geometry and opacity micromaps
  (`vulkan_device.rs`), with NGX's extensions beside it where DLSS was asked for too. The
  extension has no feature structure.
- **The swapchain** must be created with `VkSwapchainLatencyCreateInfoNV::latencyModeEnable`,
  or the extension's sleep is never signalled. wgpu creates the swapchain inside
  `Surface::configure` and offers no way to add to its create info, so this is the one change to
  the vendored wgpu-hal (`third_party/PATCHES.md`, wgpu-hal change 8): a device that has the
  extension creates its swapchains with the latency mode. No other device's swapchains change.
- **Every call but the wait takes the swapchain**, and wgpu makes a new one whenever the surface
  is configured, on whichever thread draws. The backend keeps the swapchain's raw handle behind
  a lock of its own: each call holds it while the driver has the handle, and every
  `surface.configure` of a window goes through `LowLatency::reconfigure`, which holds it while
  wgpu replaces the swapchain and takes up the new one after. A marker from the main thread can
  therefore never name a swapchain the render thread is destroying. The lock is not wgpu's own
  swapchain lock, which a present holds for as long as the present takes, so a marker never
  waits for a present. A new swapchain is told the mode again.
- **The sleep** is `vkLatencySleepNV` with a timeline semaphore of the backend's own, under the
  lock, and then a wait on the semaphore outside it. A wait that outlasts twice the least
  interval and a quarter of a second is a driver that is not going to signal: the sleep reports
  it once and is not called again until the mode is next set.
- **There is no status query** in the extension. What the driver did is read from what it does
  (below) and from its report.

`VkLatencySubmissionPresentIdNV`, which tags a queue submission with its frame's number, is not
chained into wgpu's submits: that would be a second change to wgpu-hal's submit path, and the
driver's report comes back whole without it (the render-submit markers bracket the submits on
the thread that makes them, as they do on D3D12, where there is no such tag). `VkPresentIdKHR`
is not used either. The cost is in the report's detail, not its total: the driver counts with a
frame whatever reached the queue since the frame before it was presented, the engine's
read-backs and uploads among it, so a frame's OS render queue can be reported as starting before
its simulation did, and the time from that start to the GPU's end can exceed the time from the
simulation's start to the GPU's end. The second is the figure to read.

### D3D12: NVAPI from the driver's own library

`nvapi.rs` loads `nvapi64.dll` by its full path in the system directory (never by name, so a
file of that name beside a game is not loaded in its place), calls `nvapi_QueryInterface` for
`NvAPI_Initialize`, `NvAPI_GetErrorMessage`, `NvAPI_D3D_SetSleepMode`,
`NvAPI_D3D_GetSleepStatus`, `NvAPI_D3D_Sleep`, `NvAPI_D3D_SetLatencyMarker` and
`NvAPI_D3D_GetLatency`, and keeps the library for the life of the process. The device handed to each call is wgpu's own `ID3D12Device`, reached through
`as_hal`, with a COM reference of the backend's own. Nothing in wgpu-hal changes for D3D12.

The ids, the four parameter structures, their version numbers and the marker numbers are
transcribed from NVIDIA's `nvapi.h`, `nvapi_lite_common.h` and `nvapi_interface.h`
(<https://github.com/NVIDIA/nvapi>, MIT, Copyright (c) 2019-2026 NVIDIA Corporation &
Affiliates). The file says so at its head, the licence text is `licenses/components/NVAPI.txt`,
and the notices generator carries it into `licenses/engine-notices.txt` and
`licenses/game-notices.txt`. Compile-time assertions hold every structure to the size and field
offsets the header's declarations give under its `#pragma pack(push, 8)`, and a test holds each
version number to the value the header's `MAKE_NVAPI_VERSION` comes to.

The marker numbers differ between the two interfaces from 8 on (NVAPI has `PC_LATENCY_PING`
there), so each backend maps the layer's markers itself.

The driver takes a mode up only for a device that presents. On a D3D12 device with no
swapchain every call succeeds and the driver's status says it sees the sleep being called, but
the mode stays off in it and the sleep does not wait. Behind a window, hidden or not, the
status reads the mode and the interval back.

### Frames are numbered on the main thread

`LowLatency::begin_frame` numbers a frame from 1 and sends its first marker. The number is read
into the frame's settings when the world is read (`FrameSettings::latency_frame`), travels to
the render thread in the packet, and from there to the presenting thread in the held frame. A
marker always carries the number of the frame it belongs to, whichever thread sends it and
however far the main thread has moved on. Frame 0 is no frame: a renderer nobody began a frame
on (headless, the editor, a test) sends nothing.

| Marker | Where | Thread |
|---|---|---|
| Simulation start | `runner.rs`, at the top of a redraw, straight after the wait that ended the last one | main |
| Input sample | after the pads are read (the window's own events arrived just before the redraw) | main |
| Trigger flash | the same place, in a frame where the left mouse button went down | main |
| Simulation end | `Renderer::render_world`, once the world is read into the frame's packet | main |
| Render submit start | the start of the draw (`RenderFrame::draw_packet`) | the render thread, or main without one |
| Render submit end | after the frame's command buffers are submitted | the same |
| Present start, end | around the real frame's `present` | the render thread; the presenting thread where frames are generated; main without either |
| Generated present start, end | around a generated frame's `present` | the same |

### Pacing: one limiter at a time

The sleep goes where the engine's frame rate limiter already waited
([ADR 0058](0058-frame-pacing.md)): after a frame is presented and before the next reads its
input, which is where NVIDIA asks for it.

- **While the mode is on**, the driver paces. The engine's frame rate limit is handed to it as
  the least interval between frames (`minimumIntervalUs`), the engine's own limiter stands
  aside, and the only wait is the driver's. Two limiters each waiting for its own grid would
  hold a frame for whichever was later.
- **While the mode is off**, the engine's limiter keeps the limit as before and the driver is
  told of no limit. The driver's sleep is still called, after the limiter's wait, as NVIDIA's
  guide asks of an application that has the mode: it returns at once unless the player's own
  driver settings give it a reason to wait. Markers are still sent, so the driver's report and
  NVIDIA's overlay work with the mode off.
- **The limit counts rendered frames** either way, as it always has: the sleep is called once a
  rendered frame.
- With V-Sync on and a limit at or above what the display allows, the limiter already stood
  aside for the display; the driver is then told of no limit either.

The driver is told the mode and the interval when either changes and not again. On D3D12
`bUseMarkersToOptimize` is set while the mode is on.

### The report, and the engine's own measure

`LowLatency::report()` is what a game, the overlay and the player's end-of-run report read:

- **The engine's own measure**, with or without a driver: from a frame's input being read (its
  input-sample marker) to the present of its real frame returning, smoothed. It is what
  `docs/perf.md` calls "input to present", now taken across the render thread and the presenting
  thread rather than as the main thread's frame. The driver's queue, the GPU's work after the
  present returns and the display's scan-out come after it and are not in it.
- **The driver's report**, read every 30th sleep: the mean over the frames it timed whole of
  the time from the simulation's start to the GPU finishing the frame, and each stage's own
  time (simulation, render submit, present, driver, OS render queue, GPU render).

They measure different things and are shown side by side, never mixed.

The performance overlay (F10) has a latency line with both; the player prints both when a
windowed run ends, with what the driver was told and, on D3D12, what it says of itself.

### Settings

The mode is a display setting like V-Sync and the frame limit, and lives where they live:

- `[window] low_latency = "off" | "on" | "boost"` in `ackee.toml`, carried into a packaged
  game's `game.toml`; `--low-latency` on the player; the editor's Project Settings; the MCP
  `project.set_settings` tool.
- `low_latency` by name (0, 1, 2) for a game's options, with `low_latency_available`,
  `latency_ms` and `latency_driver_ms` read-only.
- Five calls in ABI 1.51 (`ACKEE_LOW_LATENCY_MINOR`), in both SDKs and as graph nodes:
  `low_latency_technology`, `low_latency_reason`, `low_latency_set`, `low_latency_get` and
  `latency_report`. A reason is text and a report is a struct, which a setting by name cannot
  carry.

Off by default. Reflex changes how frames are paced, and a project turns that on knowingly, as
it does frame generation.

### Frame generation

**What NVIDIA's model expects.** With Streamline, the game marks its frame as usual and hands it
to Streamline's present. DLSS Frame Generation's pacer then presents the generated frame and
the real one itself, from a thread and a command queue of its own. It tells the driver that
queue runs out of band from the game's cadence (`NvAPI_D3D12_NotifyOutOfBandCommandQueue`,
`vkQueueNotifyOutOfBandNV`) and marks the presents it makes with the out-of-band markers
(`OUT_OF_BAND_PRESENT_START` and `_END`, through `NvAPI_D3D12_SetAsyncFrameMarker` on D3D12),
so the driver counts the game's frames and not the pacer's presents. The driver knows the
multiplier (`fgMultiplier` in its sleep status) and paces the game's frames for it.

**What the engine does.** Its generators write a texture and the engine presents both frames
through wgpu, on wgpu's one queue (ADR 0048). So:

- A rendered frame sends its simulation and render-submit markers once, and its sleep is
  called once. The frame rate limit handed to the driver counts rendered frames.
- The real frame's present is the frame's `PRESENT_START` and `_END`.
- The generated frame's present is marked as an out-of-band present
  (`LatencyMarker::GeneratedPresentStart` and `End`: `VK_LATENCY_MARKER_OUT_OF_BAND_PRESENT_*`
  on Vulkan, NVAPI's `OUT_OF_BAND_PRESENT_*` through the ordinary `NvAPI_D3D_SetLatencyMarker`
  on D3D12), under the number of the frame it was made with. In the engine it comes *before*
  that frame's own present, since the generated frame is shown first.
- On a render thread the two presents are made by the presenting thread
  (`present_held_image`), which carries the frame's number; without one, by the thread that
  drew.

**Where that differs from a Streamline integration**, plainly:

- **No queue is out of band.** wgpu has one queue, and the generator's pass, the copies into
  the window and both presents go through it, after the frame's render-submit-end marker. The
  driver is not told of an out-of-band queue because there is none to name; it sees that work
  as the frame's own tail. NVAPI's call for a pacer's markers,
  `NvAPI_D3D12_SetAsyncFrameMarker`, takes such a queue, and on wgpu's queue the driver refuses
  it (`NVAPI_ERROR`, driver 617.14); the same marker types through the ordinary marker call it
  takes, so that is how they are sent.
- **The driver does not know frames are being generated.** `fgMultiplier` stays what the driver
  detects by itself, and the engine does not send Streamline's frame generation hints. The
  driver paces the rendered frames; the spacing of the generated frame and the real one is the
  engine's own (ADR 0048, *On the GPU's times*), as it was.
- **The frame the generator holds back is still held back.** Reflex removes the wait before a
  frame is drawn. The real frame waiting half an interval behind its generated frame is how an
  interpolating generator works and is not Reflex's to remove.
- **DLSS Frame Generation runs without Streamline's pacer**, as it has since Phase 22. NVIDIA
  supports Frame Generation through Streamline; through NGX's `DLSSG` feature with the
  application presenting is what ADR 0048 chose, and Reflex does not change that.

**What it comes to.** With frames generated, Reflex is engaged (on D3D12 the driver says so,
and reports its sleep interval) and gains nothing that can be measured, with either generator
on either backend: the villa's figures are the same with the mode off, on and on with boost
(`docs/perf.md`, *NVIDIA Reflex*). The frame rate there is set by the engine's own pacing of
the two presents, not by a queue in front of the GPU, and the wait that is there is between the
engine's own threads: a frame's draw starts a frame after its simulation ended, because the
render thread is still on the frame before. Starting the simulation later would take that out.
That is the engine's to do, with or without Reflex, and is not built.

### 2D

A 2D game's frames are read, drawn and presented by the same renderer and the same runner, so
the mode is the same for them: the same markers in the same order, the same sleep. A test holds
it (`a_2d_frame_sends_the_same_markers`): a 2D scene presented through the window's path sends
a frame's seven markers, and the image presented is the image a headless renderer draws.

### Tested without a window on the screen

The machine this was built on was in use, so nothing automated puts a window on its screen:

- **Against the fake driver** (`ackee_render`'s `low_latency` unit tests and
  `tests/low_latency.rs`, `tests/frame_generation.rs`; `frame_pacing`'s in the engine): the
  modes, the reasons, the limiter standing aside, the markers' order and frame numbers on the
  calling thread, on a render thread and around generated frames, and 2D. No GPU feature of
  NVIDIA's is needed.
- **On a D3D12 device alone** (`nvidia_reflex_drives_a_d3d12_device_without_a_window`, with
  `WGPU_BACKEND=dx12`): NVAPI's calls take the device, so an offscreen renderer sets each mode,
  calls the sleep, has the driver say it saw the sleep and sends every marker. No latency
  report and no mode read back: the driver gives neither to a device that presents nothing.
- **Behind a window that is never shown** (`crates/ackee_engine/tests/reflex.rs`, once on each
  backend): `App::hide_window` (and `ACKEE_WINDOW=hidden` for any windowed run) makes the
  window and never shows it. A hidden window is sent no redraws, so the runner runs its frames
  itself, a frame a turn of its event loop. Presents to it reach the driver on Vulkan and on
  D3D12: the test holds the mode read back from the driver on D3D12, every marker accepted (a
  click's flash and a generated frame's present among them), and a latency report of whole
  frames in order, numbered as the engine numbered them. The frames' pace under a limit (100,
  200 and 50 frames a second) is held from below only, since the desktop may throttle a window
  that is not on the screen: with a video playing in a browser in front, presents to the hidden
  window took 35 ms each whatever was asked. Left alone they come at the limit to the
  microsecond, in both modes. On Vulkan the driver's sleep is also timed by itself, which
  needs no present: 5.000 ms apart for a 5 ms interval. `--visible` shows the window and holds
  the limit from both sides.

What needs a window on the screen, and in front, is measurement: a window the desktop does not
compose, or one behind another, is not paced as a game's is. The figures in `docs/perf.md` were
taken with the player's window shown and in front. (`ACKEE_WINDOW=background` shows a window
without taking the keyboard. It was not used for the figures: a window that is not in front may
be held back as a hidden one is.)

### NVIDIA's name

"NVIDIA Reflex" is NVIDIA's mark. The engine uses it to say what the setting runs: the editor
labels the setting "NVIDIA Reflex Low Latency" with NVIDIA's names for its modes (Off, On,
On + Boost), and `LatencyTechnology::name()` gives a game's menu the same name.
`THIRD-PARTY-NOTICES.md` credits the mark. A game that shows it is using NVIDIA's mark and
follows NVIDIA's guidelines for it, as with DLSS (`docs/book/src/upscaling.md`); whether a game
needs NVIDIA's sign-off to ship the label is for the game to check with NVIDIA.

## Measured

On the villa in a 3840×2160 window on the RTX 4070, with the tables in `docs/perf.md` (*NVIDIA
Reflex*). Two figures: the driver's own report, from the simulation's start to the GPU finishing
the frame, and the engine's, from input to present.

| | Reflex off | Reflex on |
|---|---|---|
| Vulkan, FSR Quality, 79 fps (12.7 ms) | 46.95 ms driver, 25.13 ms engine | 16.88 ms, 3.60 ms |
| Vulkan, DLAA, 48.7 fps (20.5 ms) | 80.67 ms, 40.95 ms | 24.87 ms, 2.91 ms |
| D3D12, FSR Quality, 74.6 fps (13.4 ms) | 46.71 ms, 26.70 ms | 18.70 ms, 3.54 ms |
| Vulkan, FSR Quality under a 60 fps limit (16.7 ms) | 16.74 ms, 3.59 ms | 16.46 ms, 3.11 ms |
| Vulkan, FSR Quality with FSR 3 frame generation, 52 fps rendered (19 ms) | 84.82 ms, 57.98 ms | 77.68 ms, 55.32 ms |
| D3D12, DLAA with DLSS Frame Generation, 38.7 fps rendered (25.8 ms) | 64.89 ms, 76.30 ms | 65.39 ms, 75.97 ms |

Where the GPU sets the pace and no frames are generated, the queue goes and the frame rate
stays. Under a limit the GPU can hold there was no queue. With frames generated nothing moves
beyond run-to-run noise.

## Consequences

- An NVIDIA GPU on Vulkan or D3D12 has Reflex in every windowed game, off until asked for,
  with nothing added to the build and nothing new to ship.
- The Vulkan device is made by the engine's own path wherever the mode is asked for and
  offered, which is every windowed player on an NVIDIA GPU.
- The driver's interfaces are used as their headers document them, not as an SDK wraps them.
  A change NVIDIA makes inside its SDKs does not reach the engine by itself.
- One more change to the vendored wgpu-hal to carry across wgpu releases.
- `ackee_render` has more `unsafe` blocks: the driver calls
  (`scripts/unsafe-allow.toml` names them).

## Not built

- **Reflex 2 Frame Warp.** It re-projects the finished frame to the newest mouse position just
  before scan-out, and needs the camera's pose handed to NVIDIA's library and a hook late in
  presentation.
- **Streamline.** Still not used, for ADR 0048's reasons.
- **AMD Anti-Lag 2 and Intel XeLL.** Each would be a `LatencyBackend` behind the same setting:
  both are, like Reflex, a wait before input is read with the driver deciding its length.
  Neither is built, and `LatencyTechnology` has one variant.
- **A low latency mode of the engine's own**, for GPUs with none: the same wait, timed from the
  engine's own measurements. The measurements in `docs/perf.md` say what it would be worth: the
  queue Reflex removes on the villa is there on every GPU.
- **NVIDIA's PC Latency statistics** (the `PCLStats` event provider and its ping thread), which
  is what NVIDIA's overlay and FrameView read a game's latency from. The driver's markers are
  sent; the separate ETW events are not. They could not have been checked here: checking them
  needs NVIDIA's overlay, on screen.
- **The flash indicator is not drawn by the engine.** The trigger-flash marker is sent in a
  frame where the left mouse button went down; the indicator is the driver overlay's to draw.
  Neither was verified: no test run clicks, and nothing here could look at the overlay.
- **`VkLatencySubmissionPresentIdNV` and `VkPresentIdKHR`** on Vulkan (above): wgpu's submits
  and presents are not tagged with the frame's number.
- **An out-of-band queue** for generated frames (above).
- **The low latency mode in the editor's viewports**, which are not windows of a game.

## Alternatives considered

- **Streamline's Reflex plugin.** NVIDIA's packaging, and the one its tools check. It
  interposes on the device and the swapchain, which wgpu owns (ADR 0048), and adds NVIDIA's
  libraries to every game. The driver interfaces underneath it are public and small.
- **NVIDIA's Reflex SDK (the NVAPI SDK's static library, or the older `NvLowLatencyVk`).**
  The static library is the same lookup this does, behind a download and a link step; on
  Vulkan `NvLowLatencyVk` is the predecessor of the extension `ash` already has.
- **A C shim, as for NGX.** NGX needed one because its loader is a C++ static library
  (ADR 0047). NVAPI's entry points are C functions reached through one export, which Rust
  calls directly.
- **Leaving the swapchain alone and creating it outside wgpu.** The engine would own the
  swapchain on Vulkan and hand wgpu its images: far more than one chained structure, and a
  second presentation path to keep.
- **Sending the engine's limit to the driver whatever the mode.** Streamline's frame limiter
  does. With the mode off the engine's own limiter is what every existing measurement was taken
  with, and it is kept there so that turning the feature off is turning it off.
- **Naming the setting `reflex`.** It is what the owner asked for and what players call it.
  The setting is `low_latency`, and the technology is named where it is shown, so that the
  same setting can run another vendor's mode on another vendor's GPU.

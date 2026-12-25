# ADR 0048: Frame generation writes a texture, and the engine presents it

- **Status:** Accepted; "no Reflex" superseded by [ADR 0126](0126-nvidia-reflex.md), and the extra
  submission of DLSS's generator by [ADR 0076](0076-the-engines-own-changes-to-wgpu-hal.md)
- **Superseded in part by [ADR 0149](0149-nvidia-streamline.md):** DLSS Frame Generation is NVIDIA
  Streamline's, from the window's swapchain down; what is here holds for FSR 3's
- **Date:** 2026-09-23

## Context
Phase 22's second half: presenting more frames than the renderer draws.

An interpolating frame generator takes two rendered frames and makes the one halfway between
them in time, so a window shows twice as many frames as the renderer produced. AMD's FSR 3 and
NVIDIA's DLSS Frame Generation both do it, and both arrive wrapped in a way of presenting:
FidelityFX ships a frame-generation *swapchain* that replaces the application's, and NVIDIA's
recommended route is Streamline, which interposes on presentation, paces the frames itself and
expects Reflex markers in the frame.

Ackee's renderer does not own its swapchain. wgpu owns the surface, acquires its textures and
presents them, and the renderer draws into what it is handed. Replacing or hooking the swapchain
underneath wgpu is possible through `as_hal` and would make every wgpu upgrade a question of
whether the hook still holds.

Three further constraints come from the engine's own rules.

- **No screenshot or report may hold a generated frame.** Parity compares screenshots byte for
  byte and a generated frame is an estimate; headless runs, replays, `ackee render`, the editor
  and parity must draw exactly what they drew before.
- **Text must not be interpolated.** A HUD drawn into the frame and then warped along the scene's
  motion smears; the UI has to be handed over separately.
- **The main thread paces.** Phase 15 left the render thread for Phase 23, so whatever holds a
  frame back holds the simulation back with it.

The roadmap also plans **dynamic resolution** for this phase: the GPU's frame time driving the
render scale. It is a question of the same shape — something the windowed player does that a
replay must not — so its determinism rule is recorded here too.

## Decision

### Generators write textures; nothing touches the swapchain
`ackee_upscale::frame_generation::FrameGenerator` takes this frame's HUD-less colour at the
output size, the depth and motion at the render size, an optional UI layer and an output
texture (`InterpolationInputs`), keeps what it needs of the frames before, and writes one frame
— the one halfway between the previous call's `current` and this one's — into `output`. The UI
layer is premultiplied and composited over the generated frame as `(1 - a) * colour + ui.rgb`,
and **never interpolated**. A reset (the first frame, a detected scene change, a camera cut) makes
the generated frame a copy of the current one, as both SDKs do, which the engine does not
present.

Two generators implement it, with the same semantics so the engine can switch between them
without changing what it hands over.

**FSR 3's, ported to WGSL.** The FidelityFX SDK 1.1.4 frame interpolation and the optical flow it
depends on (MIT), on the paths the SDK compiles for GPUs without wave64 and accelerated `msad4`.
What WGSL forced, and `crates/ackee_upscale/src/frame_generation/mod.rs` lists: texture atomics
and the 8- and 16-bit integer surfaces become storage buffers; the cross-workgroup steps (SPD's
last workgroup, the scene change's) are dispatches of their own; wave operations are workgroup
reductions; and **two reads the SDK leaves to scheduling are ordered** — secondary game vectors
after every primary one, and the scene change's history committed after every workgroup has read
it — so two runs on the same inputs give the same bytes. The SDK's swapchain, its HUD-less UI
restoration, distortion field, letterboxing and debug views are not ported: presenting is the
engine's.

Against the true midpoint of a moving disk the generated frame scores SSIM 0.9962 where a 50/50
blend of the two frames scores 0.9408, and 0.9757 against 0.5010 under a panning camera; two
generators agree byte for byte. It costs 1.44 ms at 1080p and 4.6 ms at 4K on the RTX 4070.

**Its buffers fit the device's binding limit.** The port binds each storage buffer whole, so
each must fit the device's `max_storage_buffer_binding_size` (wgpu's 128 MiB default, which
Ackee requests) and its `max_buffer_size`. The game motion vector field, the SDK's two
`R32_UINT` surfaces for X and Y, was first one buffer with the two interleaved: 8 bytes a texel
of the maximum render size, over 128 MiB past 16,777,216 texels. It is two buffers now, as in
the SDK, which puts five storage buffers in three passes (the Full tier binds eight). The
render-sized buffers fit up to 33,554,432 texels: 8K, or a 5K output with a 1.5x maximum render
size. Past that, the generator fails its first frame with the reason before it makes anything,
and frame generation turns off as it does for any FSR 3 failure. Generated frames are
byte-identical to the interleaved layout's wherever it fit. 4K always fit: 66 MB at 3840×2160,
the size the costs above were measured at. What panicked was a 5760×3240 window on its first
generated frame (`Buffer binding 2 range 149299200 exceeds max_*_buffer_binding_size limit
134217728`). `--window-size 3840x2160` is in logical pixels, and the display was scaled to 150 %.
The renderer could instead ask for the adapter's binding limit on the Full tier: Vulkan on the
RTX 4070 reports 4 GiB − 1, D3D12 2 GiB − 1. It does not, because the fog's beam tiles, the
geometry arena, the ray scene and virtual geometry size themselves from that limit. *(Update
2026-12-08: since 2026-10-01 it does ask for it, up to 2 GiB, for the arena alone; the other three
keep 128 MiB. See [ADR 0065](0065-the-geometry-arena-has-one-owner.md), "Large arenas".)*

**DLSS Frame Generation, through NGX rather than Streamline.** NGX's `DLSSG` feature, in
`nvngx_dlssg.dll`, through version 3 of the `ackee_ngx` shim
([ADR 0047](0047-temporal-upscalers.md)). NGX's Frame Generation only *generates*: it needs no
Reflex markers and no present callback, and pacing is the application's. That is what makes it
usable here at all — Streamline's value is the presenting and the pacing, which are exactly the
parts wgpu will not give up. NGX is handed the HUD-less frame and no UI, and the same small pass
the FSR 3 generator uses composites the UI over its output, so the UI is exact rather than
recomposited by NGX. The camera's matrices go over through `set_camera` (without them the camera
is taken to be still and the motion vectors carry it); menus and video set
`set_not_rendering_game_frames`. It follows the Super Resolution encoder contract, one extra
submission included.

It needs an RTX 40 series GPU or later, Windows 10 20H1 or later, `nvngx_dlssg.dll` beside the
shim, and **hardware-accelerated GPU scheduling**, which NVIDIA requires and the availability
check asks Windows for before anything else, so a machine without it is told why. Against the
same moving disk it scores SSIM 0.9980 (0.9727 panning), on D3D12 and Vulkan alike, in about
1.7 ms at 1080p and 3.3 ms at 4K. Exactly one frame is generated per rendered frame; NVIDIA's
multi-frame generation is not exposed.

**Which one draws.** DLSS Frame Generation where DLSS Super Resolution is the active upscaler and
NGX's Frame Generation starts; FSR 3's everywhere else, and wherever DLSS's could not start or
failed a frame. Each falls back once. If FSR 3's cannot be made or fails too, frame generation
turns off for good on that renderer and says so once.

### A generating frame, in the renderer
Only a renderer that presents generates, and only on the Full tier. A generating frame is drawn
as any other up to post-processing, and then:

1. **Post-processing writes a HUD-less frame** at the output size in the window's format, rather
   than into the window; debug lines go onto it.
2. **The UI draws into a layer of its own**, cleared to transparent, with the same pipeline and
   blending as always, which leaves premultiplied colour and coverage in it.
3. **The generator writes the in-between frame**, the UI over it, **straight into a texture
   acquired from the surface**, which is presented at once.
4. **The real frame** is the HUD-less frame with the UI layer composited over it (a small
   full-screen pass) into a second acquired texture. It is left pending, and the runner presents
   it when the pacing says so; a frame that starts with one still waiting presents it first.

So every rendered frame presents twice, and real frame N is shown after generated frame
N − ½. **That is one real frame of latency, by design**: every interpolating generator has to
have the next frame before it can make the one before it.

The composite is exact where it matters. Under opaque UI both presented frames hold the UI's own
bytes; where there is no UI the real frame holds the bytes the same frame has without frame
generation. Only translucent UI can differ, by at most one step, the rounding of the layer's own
storage.

The generator starts its history over on the first frame it draws, after a frame that did not
generate, when the output's size or format changes, when the generator changes, and on the camera
cuts the renderer can see: a pre-pass history thrown away, or an upscaler's reset. Depth and
motion are the pre-pass's, which a generating frame always draws.

### Pacing: hold the real frame for half of what a frame costs to make
**With vsync** the swapchain spaces the two presents, and there is nothing to do.

**Without vsync** a present is shown the moment it is made, so the generated frame and the real
one would land together. The runner (`FramePacer`) holds the real frame until **half the smoothed
production time** has passed since the generated one went out. The production time is from one
real present to the next generated one — what a frame costs to simulate and draw — smoothed by
taking an eighth of each new value. The hold is capped at **25 ms**, and a gap over 250 ms (a
load, a window being dragged) is not taken as a frame's cost. The main thread sleeps to within a
millisecond of the deadline and spins the rest.

**Not the real-to-real interval**, which is the obvious thing to smooth: it includes the hold
itself, so the hold feeds back into the measurement of what it should be, and the loop settles at
a hold as long as the frame — halving the frame rate it was meant to double.

This is simple and bounded, and it is not ideal. The hold is spent on the main thread, so a frame
that takes `p` to produce is shown for `p/2` generated and `p` real: the real frame rate falls to
`1 / 1.5p` while `2 / 1.5p` frames reach the screen. Even pacing at the full rate needs the hold
to overlap the next frame's work, which is what a render thread gives, and that is Phase 23's.

### Only the windowed player, and never a report
`[window] frame_generation` in `ackee.toml` (off by default, carried into `game.toml`), and
`--frame-generation` / `--no-frame-generation` on the player. By name, `frame_generation` is
written straight to the renderer, not blended — no scene or volume sets it — and stored on every
renderer so an options menu reads back what it wrote on any machine;
`frame_generation_available` is read-only and says whether this renderer can act on it: a window,
on the Full tier.

Headless runs, captures, `ackee render`, the editor and parity keep the setting and ignore it. No
screenshot and no report ever holds a generated frame, and the simulation never knows: the demo
graph's replay, windowed with frame generation on, presents 359 frames for 180 rendered with an
identical report. Real frames equal those drawn without frame generation outside translucent UI,
and generated frames repeat byte for byte from run to run.

### What it buys: GPU time, not CPU time
On the villa with DLAA in a 3840×2160 window, frame generation takes it from 65.5 to 100.2
frames a second presented, and at 2561×1440 from 134.8 to 175.4. (The first figures were first
written down as 1440p: they were taken with a 2560×1440 window on a display at 150 %, which is
3840×2160 pixels.) Where the CPU leads it helps little or not at all: the villa at 1080p with FSR
Quality goes from 321 down to 298 presented, and the seasons storm at 1080p, whose frame is the
strand solver's, from 171 to 202 while rendering 101. In every run the rendered rate is half the
presented one and below what it was without frame generation ([`docs/perf.md`](../perf.md)).
That is the pacing above read from
the other side: the generator's own cost goes on the GPU, which has room when the GPU was the
limit and none to give back when it was not, and the hold comes out of the main thread's time,
which is the frame's time when the CPU is the limit. Frame generation is for a GPU-bound frame;
a CPU-bound one wants Phase 23.

### Dynamic resolution: the window's, never a replay's
**What it measures.** The renderer times its own frames with two timestamps a frame
(`FrameTimer`, `ackee_render::dynamic_resolution`), one when the frame's encoder is made and one
after its graph, independent of the profiler, so it runs whether or not anything is recording.
With frame generation on the second one is written before the generated frame, so the budget
is the real frame's. The pair resolves into a small readback buffer that the next frames read
without waiting: a measurement arrives a frame or two late, tagged with the scale it was drawn
at. DLSS submits the caller's encoder partway through, so the pair then spans two submissions on
one queue, which is still the frame's GPU time. A device without timestamps inside encoders is
timed by the CPU's interval from one frame's draw to the next instead, which is the GPU's time
only when the GPU is what the frame waits for, and which vsync holds at or above the refresh
period: a budget at or below the refresh period can then only lower the scale. The log says so
once, and the editor's card says which this GPU would use.

**How it steps** (`ResolutionController`). The controller lives in the renderer, not the runner,
and runs before each frame is sized. It smooths the measurements (the mean of the first four at
a scale, then a quarter of each new one) and acts only when the smoothed time leaves
**0.85 to 1 times the budget**. A step aims at **0.9** of the budget, taking the cost as
proportional to the pixels drawn, moves the scale by **at most 0.2**, in **multiples of 0.05**
or to a bound, and is followed by **four measurements** at the new scale before the next. Three
rules keep it from oscillating: it steps up only where the prediction is under 0.95 of the budget;
a measurement is capped at three budgets, so one hitch does not send the scale to the floor; and a
scale it had to leave within 30 measurements of reaching it is not tried again for 180
measurements, doubling up to 1440 if the same scale fails again, unless the prediction for it
falls to 0.75 of the budget, which means the load changed. Measurements drawn before the last
change are ignored. A real 4 ms load (layers of lit transparent cubes over a 1280×720 frame)
against a 2.66 ms budget settles at 0.75 within 120 frames, two seconds at 60 Hz, with the
measured frame inside the budget, and the scale returns to 1 five frames after the load goes.

**How it meets the upscaler.** The output size never moves; the render size moves inside a
**capacity**: the render size at the upper bound. While it runs, the reactive and transparency
masks are made at the capacity and drawn into the render size's corner, and the colour, depth and
motion are copied into a pool at the capacity before the upscaler reads them. FSR 3 and DLSS then
see the same textures every frame with a smaller render size inside them, which both take as
dynamic resolution and keep their history across: the first frame after a step down scores SSIM
0.9998 against the frame before it, where a history started over scores 0.9955. Without the pool,
a new render size would be new textures and a reset. With an upscaler the upper bound is at most
1; while DLSS draws, both bounds are also clamped to the range of render sizes NGX evaluates the
quality mode at without recreating its feature (at 3840×2160, 1920×1080 to 3840×2160 for Quality,
Balanced and Performance, and 1280×720 alone for Ultra Performance). What still starts over:
a DLSS frame at exactly the output's size is DLAA, another NGX feature, so stepping onto or off a
scale of 1 under DLSS resets it; Ray Reconstruction is never pooled and is recreated at each new
render size; and TAA, FXAA and no anti-aliasing draw at the render size with nothing pooled, so
TAA's history starts over at every change and all three are stretched to the output by the
composite.

The determinism rule is the same as frame generation's, for the same reason: **only the windowed
player moves the render scale**. A controller that follows the GPU's timing makes the frame
depend on how long the previous frames took, which no two runs agree on, so headless runs,
replays, screenshots, `ackee render`, the editor and parity draw at the fixed scale the scene and
the settings give, and reports and screenshots are unchanged by it.

`[window] dynamic_resolution` in `ackee.toml`, and by name `dynamic_resolution`,
`dynamic_resolution_budget`, `dynamic_resolution_min` and `dynamic_resolution_max`, with
`dynamic_resolution_scale` read-only: the scale the controller has chosen.
`dynamic_resolution` is off by default. `dynamic_resolution_budget` is in milliseconds, 1 to
1000, 16.6 by default; `dynamic_resolution_min` and `dynamic_resolution_max` are render scales
from 0.25 to 2, 0.5 and 1 by default, and one set past the other moves the other with it. All
four are written straight to the renderer rather than blended, stored on every renderer and
read back as written, like `frame_generation`, and the numbers are kept while it is off.
`dynamic_resolution_scale` reads the render width over the output width while the controller
runs and the fixed scale everywhere else, so a headless run reads the scale it draws at. While
the controller runs, `render_scale` reads the scale it chose; a scale written by name is stored
and waits, and takes over when dynamic resolution stops. In `ackee.toml` the setting is
`false`, `true` (the defaults) or a table of `budget_ms`, `min` and `max`, with `enabled = false`
to keep the numbers while it is off; on the player it is `--dynamic-resolution
BUDGET_MS[,MIN,MAX]` and `--no-dynamic-resolution`, and `ackee run` and `ackee package` carry it.

**Held, not recorded.** The roadmap allowed a replay to use "a fixed or recorded scale". It uses
the fixed one: the windowed runner holds the controller for any run on a fixed time step, which is
what a replay is, and a held renderer draws exactly what it draws with dynamic resolution off. A
recorded scale would have made a replay's frames depend on the GPU the recording was made on and
added a field to every recording for a setting most never use; the fixed scale makes a windowed
replay's report byte for byte the report without dynamic resolution, which the player's tests
check.

## Consequences

**Generated frames never reach a comparison.** Every check the engine has — parity, the renderer's
golden images, the determinism hash, `--screenshot` — runs offscreen, and offscreen renderers do
not generate. The windowed path is covered by the recording stand-in for a surface that the
renderer's tests use.

**No swapchain is replaced.** Both generators are compute over textures, presented through wgpu's
ordinary acquire and present, so frame generation depends on nothing in wgpu that a triangle does
not.

**A frame of latency, not won back.** Reflex is not integrated, so the latency frame generation
adds is paid in full. NVIDIA recommends Reflex alongside Frame Generation; it is not required for
Frame Generation to run, and the engine does not have it. *(2026-11-09: it has it now, through
the driver's own interfaces rather than Streamline; see
[ADR 0126](0126-nvidia-reflex.md). The frame the generator holds back is still held back: Reflex
shortens the wait before a frame is drawn.)*

**The generators cost in the renderer what they cost on their own.** The renderer's
`frame generation` pass -- the generator and the UI layer composited over its output -- costs
1.41, 2.36 and 5.04 ms for FSR 3's at 1920×1080, 2561×1440 and 3840×2160, against the crate's
1.44 ms at 1080p and 4.6 ms at 4K, and 1.45, 2.43 and 3.21 ms for DLSS's against 1.7 and 3.3 ms.
An earlier note put them at 2.9 ms and 2.3 ms "in the renderer", against the crate's 1080p
figures; those were not recorded with a size, nothing measured since gives 2.9 ms for FSR 3 at
any size, and 2.3 ms for DLSS is its 1440p cost, so the renderer adds nothing to speak of. What
frame generation costs besides the pass is on the CPU: the runner's `frame generation present`,
the hold and the second present, 2.2 to 5.5 ms a frame without vsync. FSR 3's generator at 4K is
dear enough that FSR Quality there gains only 10 % presented where DLSS's gains 32 %.

**The pacing is on the main thread.** Without vsync, a frame's hold is a frame's simulation that
did not happen.

## Not done

- **Reflex**, and with it any measurement of the latency frame generation adds. *(Done
  2026-11-09: [ADR 0126](0126-nvidia-reflex.md), with the measurements in `docs/perf.md`.)*
- **Multi-frame generation** (RTX 50 series): one generated frame per rendered one.
- **HDR frame generation beyond HDR10.** NVIDIA supports PQ in `Rgb10a2Unorm`; scRGB and
  scene-linear colour are passed as HDR and may interpolate worse.
- **Pacing off the main thread**, which waited for Phase 23's render thread: done by it, on the
  GPU's own times (see *Phase 23* and *On the GPU's times* below). What is left is a cost rather
  than a gap: the real frame has to reach the GPU before the next frame-generation pass, so a
  frame shorter than twice the pass is held to that; splitting FSR 3's pass would ease it.
- **Frame generation on Downlevel.** It is compute, so it is the Full tier's.

## Phase 23: the real frame off the main thread
With `[window] pipelined_rendering` (on by default) the windowed player draws on a render thread,
and the real frame goes with it; the main thread's `FramePacer` presents it only for a
synchronous window, as above.

- **A generating frame acquires late.** A render thread's window acquires its texture after the
  frame is submitted, just before the frame-generation pass (which leaves the frame graph for an
  encoder of its own), presents the generated frame, and puts the real frame together into a
  texture it holds rather than into the window's.
- **A thread of its own presents the real frame** (`ackee-present`): it acquires the window's next
  texture, waits for the real frame's time, copies the held frame in and presents it, while the
  render thread draws the next frame. The render thread waits for it before its next acquire, so
  the window still shows generated, real, generated; a resize, a V-Sync change or turning the
  render thread off has the held frame shown first. The hold is spent on neither the main thread
  nor the render thread.
- **The measure is generated to generated.** The objection above to smoothing a whole interval —
  that the hold sits inside it and feeds back into itself — was an objection to a hold spent on the
  thread that also simulates. Off it, the interval between two generated frames is the frame's
  own, and the real frame is shown half of it after its generated frame
  (`ackee_render::presentation::RealFramePacer`: smoothed by an eighth, gaps over 250 ms ignored,
  at most 25 ms). Under a frame rate limit that interval is the limit's.
- **What it measured** ([`docs/perf.md`](../perf.md), *Frame generation's pacing*), by when each
  image was *presented* (which the next section found is not when it was shown): under a 60 or
  100 fps limit the real frame is within a tenth of half the interval for 96–99.7 % of frames on
  the RTX 4070, where a synchronous window at 100 fps with the villa missed the limit and showed
  the real frame at a third of the interval. Unlimited and bound by the CPU (the demo at 280 rendered
  frames a second, a 3.6 ms interval) the median is 55 % with 43–48 % of frames within a tenth;
  unlimited and bound by the GPU (the villa) it is 62 %: the presenting thread's acquire waits for
  the GPU to give back a texture, and the present follows it.
- **With V-Sync** the display spaces the two, as before.
- **Latency** is two frames with the thread: one from generation, one from the pipeline.

The windowed player's tests present the same counts (359 presents for 180 rendered) and write the
same reports on the thread as without it, and the recording surface's generated and real frames are
byte-identical to a synchronous run's (`crates/ackee_render/tests/render_thread.rs`).

### On the GPU's times (2026-09-30)
A present is shown no sooner than the GPU finishes its image, and a generated frame is presented as
soon as its frame-generation pass is *submitted*: the pass then runs 2.6 ms (FSR 3 at 2400×1350,
a 1600×900 window at 150 %, on the RTX 4070; DLSS's 2.2 ms) behind whatever the GPU still had queued. Timed on the GPU, the design
above showed the real frame 0.4–30 % of the interval after its generated frame under a limit and in
the demo, and at 68 % in the villa uncapped (behind the next frame's work), with under 1 % of real
frames within a tenth of half in every case: on the display the two came nearly together, which the
present calls hid. So the pacing moved onto the GPU's times.

- **Presents are timed on the GPU** (`ackee_render::present_timing::ReadyClock`): a timestamp after
  the last commands that draw each image a render thread's window presents, read back a frame or two
  later without waiting, and `PresentRecord::ready` in the log. The GPU's clock is put on the CPU's
  with an offset learnt from the same timestamps: the GPU cannot finish commands before they were
  submitted, so each bounds the offset from below, and a copy submitted to an idle GPU bounds it
  within its own few microseconds; the bound is the largest seen, let down 20 µs a second for drift.
  The player prints a second pacing line, `on the GPU`.
- **The presenter presents both images.** The generator writes the generated frame into a texture
  held for the presenting thread, beside the real frame (two frames' worth), and `ackee-present`
  copies each into the window's next texture and presents it. The render thread no longer acquires,
  so the frame-generation pass runs on the GPU while the real frame before it is held.
- **By time**, where the GPU has room: the generated frame as soon as its pass is done (its copy is
  submitted behind it on the queue), but no sooner than a floor after the one before (97 % of the
  interval; 99.5 % where the render thread waits for its frames, as under a frame rate limit, which
  holds the generated frames to the limit's grid however the frame's own work wavers); the real
  frame half the smoothed interval between generated frames after the GPU *finished* the generated
  one, less a correction learnt from where the real frames landed
  (`presentation::ReadyPacer`).
- **The render thread submits around the copies** (`CopySchedule`): one queue runs everything in
  order, and a copy submitted at its time waits behind whatever was submitted before it. The render
  thread submits a frame's command buffers one at a time while a copy is pending, and one that would
  still be running when the copy is due waits for it (all of it where the GPU is idle, its first half
  where the GPU is behind). How long each takes comes from timestamps between them
  (`present_timing::ChunkTimer`), with DLSS's own submits between them counted in.
- **By place**, where the frame's own work leaves no room to wait for a command buffer: the copies
  go where one of the next frame's command buffers ends and the next begins, the render thread
  letting each go as its submits get there, at a pair of places chosen from those timestamps to put
  the real frame half an interval after the generated one (the generated frame is then shown up to
  a millisecond later than its pass allows).
- **The real frame always goes to the GPU before the next frame-generation pass.** The pass runs
  right up to the generated frame it makes, so a real frame due during it would be shown late. The
  interval is therefore at least twice the pass: a light scene uncapped renders fewer frames (the
  demo 250 to 141 a second with FSR 3, 233 to 168 with DLSS), evenly; a GPU-bound one about 1 %
  fewer. Before, the extra frames were shown in near-pairs.
- **Without timestamps inside encoders** the presenter presents the generated frame at once and the
  real frame half the interval between generated presents later, as before; **with V-Sync** both go
  at once and the display spaces them; **the web** has no render thread.
- **What it measures** ([`docs/perf.md`](../perf.md), *On the GPU's times*), on the GPU's times on
  the RTX 4070: under a 60 or 100 fps limit 99–100 % of real frames within a tenth of half the
  interval (92.3 % for FSR 3 in the villa at 100 fps, by place); uncapped 95.7–99.5 %, and 87.4 %
  for DLSS in the villa (by place, where DLSS's own submits sit between the places).
- **Latency** stays two frames: the generated frame is shown when its pass is done (by place, up to
  a millisecond later), the real frame half an interval after it.

## Alternatives considered

- **The FidelityFX frame-generation swapchain.** It replaces the application's swapchain and owns
  presentation and pacing. wgpu owns the surface; putting AMD's swapchain underneath it would
  mean hooking wgpu-hal's native one, on D3D12 and Vulkan separately, and holding the hook
  through every wgpu upgrade. The interpolation is the valuable part, and it ports.
- **Streamline for DLSS Frame Generation.** The same problem from NVIDIA's side: an interposer on
  presentation, Reflex required, and more libraries. NGX's `DLSSG` feature generates and nothing
  else, which is the part that was wanted.
- **Drawing the UI into the frame and letting the generator warp it.** Text smears along the
  scene's motion. Both SDKs have a mode that restores UI pixels from a second back buffer; handing
  the UI over as its own layer makes that unnecessary and makes the UI exact.
- **Pacing on the real-to-real interval.** It feeds the hold back into itself and halves the
  frame rate.
- **Generating in headless runs too, so tests see what players see.** Then a screenshot would hold
  an estimate, and parity would be comparing two estimates. The windowed path is tested through
  the recording surface instead.
- **Dynamic resolution in replays, with the scale recorded.** Possible — a replay could carry the
  scale each frame had — and it would make the render size of a replay a property of the machine
  that recorded it. A fixed scale is the rule parity already relies on.
- **Present timing from the swapchain** (Phase 23). NVIDIA's driver 617.14 offers
  `VK_KHR_present_wait`/`present_id` and `VK_EXT_present_timing` on Vulkan, not
  `VK_GOOGLE_display_timing`; DXGI's frame statistics on D3D12 are the counterpart. wgpu-hal 30
  chains no present id or target time into `vkQueuePresentKHR`, so using them means a wgpu-hal
  patch that is not a backport, which `third_party/PATCHES.md` did not take then
  ([ADR 0076](0076-the-engines-own-changes-to-wgpu-hal.md) changed that); and all of them say
  when an image was *shown*, which above the refresh rate (Mailbox at 144 Hz, 300–560 presents a
  second) is only some of them, at refresh boundaries. When the GPU finished each image is what the
  copies' places and times need, on Vulkan and D3D12 alike, and timestamps give it.
- **Holding the real frame on a second queue.** A copy on a queue of its own would not wait behind
  the next frame's work; wgpu 30 opens one queue.

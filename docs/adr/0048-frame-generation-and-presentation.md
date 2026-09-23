# ADR 0048: Frame generation writes a texture, and the engine presents it

- **Status:** Accepted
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
At 1440p on the villa with DLAA, frame generation takes the window from 65 to 100 frames a second
presented. At 1080p, where the CPU leads, it does not help. That is the pacing above read from
the other side: the generator's own cost goes on the GPU, which has room when the GPU was the
limit and none to give back when it was not, and the hold comes out of the main thread's time,
which is the frame's time when the CPU is the limit. Frame generation is for a GPU-bound frame;
a CPU-bound one wants Phase 23.

### Dynamic resolution: the window's, never a replay's
<!-- 22h: the controller as built -- what it measures (the GPU timer's frame), how it steps the
     scale (step size, hysteresis, the settle time), where it runs (the runner or the renderer),
     and how it meets the upscaler (the render size moving inside the size an upscaler was
     allocated for, which FSR handles as dynamic resolution and DLSS as a render size inside the
     mode's range). -->

The determinism rule is the same as frame generation's, for the same reason: **only the windowed
player moves the render scale**. A controller that follows the GPU's timing makes the frame
depend on how long the previous frames took, which no two runs agree on, so headless runs,
replays, screenshots, `ackee render`, the editor and parity draw at the fixed scale the scene and
the settings give, and reports and screenshots are unchanged by it.

`[window] dynamic_resolution` in `ackee.toml`, and by name `dynamic_resolution`,
`dynamic_resolution_budget`, `dynamic_resolution_min` and `dynamic_resolution_max`, with
`dynamic_resolution_scale` read-only: the scale the controller has chosen.
<!-- 22h: the defaults and ranges of each name, whether `dynamic_resolution_scale` reads the fixed
     scale outside a window, and what `render_scale` set by name does while the controller runs. -->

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
Frame Generation to run, and the engine does not have it.

**The generators cost more in the renderer than on their own.** FSR 3's generator measured 1.44 ms
in the crate's benchmark and 2.9 ms in the renderer; DLSS Frame Generation 1.7 ms and 2.3 ms.
<!-- perf: the output size the in-renderer 2.9 ms and 2.3 ms were taken at, and what the difference
     is made of (the HUD-less copy, the UI layer and its composites, the second acquire). -->

**The pacing is on the main thread.** Without vsync, a frame's hold is a frame's simulation that
did not happen.

## Not done

- **Reflex**, and with it any measurement of the latency frame generation adds.
- **Multi-frame generation** (RTX 50 series): one generated frame per rendered one.
- **HDR frame generation beyond HDR10.** NVIDIA supports PQ in `Rgb10a2Unorm`; scRGB and
  scene-linear colour are passed as HDR and may interpolate worse.
- **Pacing off the main thread**, which waits for Phase 23's render thread.
- **Frame generation on Downlevel.** It is compute, so it is the Full tier's.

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

# ADR 0058: V-Sync at run time, and a frame rate limit that waits before input

- **Status:** Accepted; while a driver's low latency mode is on it keeps the limit instead
  ([ADR 0126](0126-nvidia-reflex.md))
- **Date:** 2026-09-28

## Context
A game's options menu wants two things the engine fixed at start-up or did not have at all.

- **V-Sync** was chosen once, by `[window] vsync` or `ackee_player --no-vsync`, and handed to the
  surface as wgpu's `AutoVsync` or `AutoNoVsync`. A player who turned it off in a menu had to
  restart, and `AutoNoVsync` picks Immediate first, so "off" meant tearing on every driver that
  offers Immediate.
- **A frame rate limit** did not exist. `App::set_frame_limit` is a frame *count* for tests.
  Without V-Sync a menu ran at a thousand frames a second, and a player on a 240 Hz display with
  a GPU that manages 150 had no way to hold an even 120.

Games already change graphics settings by name (`ctx.set_graphics`), which costs no ABI, and
frame generation and dynamic resolution (ADR 0048) set the pattern for settings that only a
window acts on: stored on every renderer and read back as written, acted on by the windowed
runner alone, so headless runs, replays and screenshots draw exactly what they drew before.

Two things constrain where a limiter can wait. The main thread simulates, draws and presents in
one frame until Phase 23's render thread, and frame generation's pacer (ADR 0048) already holds
the real frame on that thread for half a frame when V-Sync is off. And a wait adds latency
wherever it sits between reading input and showing its result.

## Decision

### V-Sync is a mode, and the surface takes it at once
`vsync_mode` by name is one of four behaviours, each a list of present modes in order of
preference; the first the surface offers is used, and FIFO, which every surface has, ends every
list (`ackee_render::presentation`).

| `vsync_mode` | | Present modes |
|---|---|---|
| 0 Off | no waiting, no tearing where possible | Mailbox, Immediate, FIFO |
| 1 On (default) | every frame at a refresh | FIFO |
| 2 Adaptive | a late frame is shown at once, torn | FIFO relaxed, FIFO |
| 3 Tearing | no waiting, torn frames allowed | Immediate, Mailbox, FIFO |

`vsync` (0 or 1) is the switch most games show: on is `On`, off is `Off`, and it reads 1 for
`On` and `Adaptive`. **Off prefers Mailbox**: the display shows the newest whole frame at each
refresh, so nothing tears, the game runs as fast as it likes, and the latency is within a
refresh of Immediate's. Immediate stands in where there is no Mailbox. `[window] vsync = false`
and `--no-vsync` now mean `Off`, so they no longer tear where Mailbox exists; `Tearing` keeps
Immediate for whoever wants the last fraction of a refresh.

`Renderer::set_vsync_mode` reconfigures the window's surface immediately with the new present
mode and the same size and format. Nothing is lost: no surface texture is held between frames
(a frame acquires, draws and presents inside `render_world`, and frame generation's waiting real
frame is in the generator's own texture until `present_pending` acquires again), and every
other GPU resource is independent of the present mode. A renderer without a surface stores the
mode and reads it back. Read-only names say what the machine can do: `present_mode` (the mode in
use: 1 FIFO, 2 FIFO relaxed, 3 Mailbox, 4 Immediate, 0 without a window),
`present_mode_available_{fifo,fifo_relaxed,mailbox,immediate}`, and `display_refresh_rate` in
hertz, which the windowed runner reads from winit's monitor when the renderer is made and again
whenever the window moves, resizes or changes scale.

### The limiter waits after the present, before the next frame's input
`frame_rate_limit` by name (frames a second, 1 to 1000, 0 for none; `--frame-rate-limit` and
`WindowConfig::frame_rate_limit` for the first frame) is paced by
`ackee_engine::frame_pacing::FramePacer::limit_frame_rate`, which the windowed runner calls at
the end of each redraw: after the frame and frame generation's real frame have been presented,
before winit delivers the next events and the next redraw reads the pads and advances the
clock. A frame is then simulated, drawn and presented straight after its input was read, so the
limit adds no latency beyond the frame's own work. Waiting before the present would hold a
finished frame for the length of the wait; waiting between reading input and simulating would
age the input by it.

**Frames start on a grid.** The next frame may start one interval after this one was *due*
(`FrameLimiter`), not after it actually started, so an oversleep of a fraction of a millisecond
is taken back by the next wait and the rate does not drift. A frame whose work took longer than
the interval starts at once and the grid restarts from it: late frames are not followed by
hurried ones.

**The wait sleeps, then spins.** On Windows `std::thread::sleep` is a high-resolution waitable
timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`, Windows 10 1803 and later) with no
`timeBeginPeriod`; measured on the development machine it oversleeps by about 0.5 ms (0.9 ms at
the 99th percentile). The limiter sleeps until a margin before the deadline and spins the rest;
the margin is the recent oversleep plus 0.2 ms, raised at once by a bad sleep and lowered slowly
(`SleepMargin`), so about 0.2 to 0.5 ms a frame is spun. Without a limit nothing sleeps or spins.

**V-Sync governs where it can.** With a present mode that waits for the display (FIFO or FIFO
relaxed) and a limit at or above 99.5 % of what the display allows, the limiter stands aside;
below that, the limiter governs and the display shows each frame at the next refresh. "What the
display allows" is the refresh rate, halved while frame generation generates.

### The limit counts rendered frames
The limiter runs once per `App::frame`, so it limits simulated and drawn frames. With frame
generation on, a limit of 60 presents 120 frames a second. Frame generation's hold without
V-Sync (ADR 0048) changes under a limit: its production time leaves the limiter's wait out, and
the real frame is held half the interval after its generated frame while the work fits in half
the interval, then what is left of the interval, and past two thirds of the interval half the
work as before (`real_frame_hold`). So under a limit the generated and real frames are evenly
spaced, which ADR 0048 could not do without a render thread: the hold now fits inside the time
the limiter would otherwise have waited.

### Determinism
The limiter and V-Sync change when frames happen, never what they compute. A replay steps a
fixed delta whatever the wall clock does; headless runs, captures, `ackee render`, the editor and
parity have no pacer. Neither setting is a blended render-volume setting, so no scene or volume
can change it.

## Consequences
- A game offers V-Sync and a limit in its options, applied at once. Fogbound offers V-Sync, a
  limit (off, 30 to 240, or the display's rate) and a separate limit for its menus.
- `--no-vsync` no longer tears where Mailbox is offered. Uncapped benchmarks are unaffected
  (Mailbox does not wait), but a measurement of tearing latency wants `vsync_mode` 3.
- Measured on the RTX 4070 and a 144 Hz display (`crates/ackee_engine/tests/window_pacing.rs`,
  a 320 × 240 window): a 60 fps limit gave a mean frame of 16.667 ms with each frame start
  within 0.05 ms of the grid at the 99th percentile; 144 fps under Immediate gave 6.944 ms
  (0.20 ms at the 99th percentile); 30 fps under FIFO gave 33.335 ms. The limiter's own test
  on the real clock, with work in each frame, keeps the mean within a microsecond at 60, 144 and
  240 fps.
- The spin costs up to a millisecond of one core a frame while a limit is set.
- The editor's own window and its play-in-editor viewports use their own present mode and pace;
  they store the settings and ignore them, as they do frame generation.

## Phase 23
The render thread moves the surface, the present and frame generation's pacer to the frame
half. The limiter does not move: it gates the start of each simulated frame on the main thread,
which is where input is read, and the single-slot channel then holds drawing to the same rate.
`set_vsync_mode` becomes a message to the render thread, applied before its next acquire, like
resize; the main thread keeps the mode it asked for, which is what `vsync` reads back.
Frame generation's hold moves with the pacer and takes the limit's interval from the packet.

*As built (2026-09-30):* the limiter stays on the main thread, as above, and the V-Sync mode goes
to the render thread as a setting in the next packet rather than a message of its own (every
setting does); `present_mode` by name reads it back a frame after it takes effect. Frame
generation's hold needed no interval from the packet: the render thread measures the interval
between generated frames, which under a limit is the limit's (ADR 0048, *Phase 23*). The limit
test, `window_pacing` and Fogbound's menu limit hold their rates on the thread as they did
without it ([`docs/perf.md`](../perf.md), *The render thread*).

*Frame generation on the GPU's times (2026-09-30):* frame generation's two images are now placed by
when the GPU finishes them (ADR 0048, *On the GPU's times*), and the limit is what they lean on most:
where the render thread waits for its frames, as it does under a limit, the generated frames are
held to 99.5 % of the smoothed interval after the one before (97 % otherwise), which keeps them on
the limit's grid however much the frame's own GPU work wavers, and the real frame goes half the
interval after the generated one. The limiter itself is unchanged: it still gates the start of each
simulated frame on the main thread. Measured on the RTX 4070 at 60 and 100 fps, the real frame is
within a tenth of half the interval on the GPU for 99–100 % of frames (92.3 % for FSR 3 in the villa
at 100 fps, where the frame's own work leaves too little room and the copies go by place), where on
the GPU's times the earlier pacer managed under 1 %. With V-Sync both images go at once and the
display spaces them, as before; `present_mode`, `vsync_mode` and the limit by name are unchanged.

## Alternatives considered
- **`ControlFlow::WaitUntil` instead of sleeping in the redraw.** Winit would handle input while
  waiting, but its wake-ups on Windows are only as precise as the message loop's timer and a
  `request_redraw` is a `WM_PAINT`, which Windows delivers after other messages; hitting a
  deadline within a fraction of a millisecond would still need a spin inside the redraw.
  Input that arrives during the sleep is handled before the next redraw reads it either way.
- **Measuring from the previous frame's actual start.** Simple, and drifts by every oversleep:
  0.5 ms a frame is 3 % at 60 fps.
- **A limit in the renderer's `present`.** It would hold the finished frame (latency) and would
  not know about the simulation's frame at all once there is a render thread.
- **Keeping `AutoNoVsync` for "off".** Its Immediate-first order tears on NVIDIA and AMD
  Vulkan drivers; players asking for "off" mostly want no waiting, not tearing.

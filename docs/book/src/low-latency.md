# NVIDIA Reflex (low latency)

The time between a player's click and the frame that shows it is mostly spent waiting: the frame
is simulated, then sits behind the frame before it until the GPU is free. A **low latency mode**
has the GPU's driver decide when each frame should start, so that the frame reaches the GPU just
as the GPU finishes the last one and nothing queues with old input in it.

Ackee has one where the driver has one: **NVIDIA Reflex**, on an NVIDIA GPU, with Vulkan or
Direct3D 12, in the windowed player. On any other GPU or backend the setting is kept and does
nothing, and nothing is an error: the game can ask why it is not there. The design is
[ADR 0126](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0126-nvidia-reflex.md).

Nothing has to be installed, downloaded or shipped for it. The engine calls the two interfaces
the display driver itself provides (a Vulkan extension, and `nvapi64.dll` on Direct3D 12), not
NVIDIA's Reflex SDK or Streamline.

## Turning it on

```toml
# ackee.toml
[window]
low_latency = "on"    # "off" (the default), "on" or "boost"
```

or for one run, `ackee_player --low-latency on`. The editor's **Project Settings** has it as
*NVIDIA Reflex Low Latency*, and `ackee package` carries it into `game.toml`.

| Mode | What the driver does |
|---|---|
| `off` | Nothing. The engine's own frame rate limiter keeps the limit, as without the mode |
| `on` | Starts each frame just in time for the GPU, and keeps the engine's frame rate limit itself |
| `boost` | As `on`, and keeps the GPU's clocks up while the GPU waits for the CPU, which helps a game the CPU limits, at some cost in power |

It is off by default because it changes how frames are paced, which a project decides on
knowingly, as it does frame generation. A player usually wants the choice in the options menu.

## From gameplay

The mode is a graphics setting by name, like V-Sync and the frame limit, so an options menu
needs nothing new:

| Name | Values |
|---|---|
| `low_latency` | 0 off, 1 on, 2 on with boost. Kept on any machine, acted on where a mode is available, from the next frame |
| `low_latency_available` | Read-only: 1 where the window has NVIDIA Reflex, 0 where it has no low latency mode |
| `latency_ms` | Read-only: the engine's own measure of latency, in milliseconds (below) |
| `latency_driver_ms` | Read-only: the driver's, in milliseconds; 0 until it has reported |

The calls say more: which technology (for the label a menu shows), why there is none, and the
whole report.

```rust
use ackee::LowLatencyMode;

// An options menu's row.
match ctx.low_latency_technology() {
    Some(technology) => {
        // Label the row with the technology's own name: "NVIDIA Reflex".
        label = technology.name();
        ctx.set_low_latency(LowLatencyMode::On);
    }
    // Greyed out, with the reason as its hint.
    None => hint = ctx.low_latency_reason().unwrap_or_default(),
}

// A latency readout.
if let Some(report) = ctx.latency_report() {
    let engine = report.input_to_present_ms;
    let driver = report.driver.map(|driver| driver.total_ms);
}
```

```cpp
// An options menu's row.
if (const auto technology = low_latency_technology()) {
    label = ackee::latency_technology_name(*technology);   // "NVIDIA Reflex"
    set_low_latency(ackee::LowLatencyMode::On);
} else {
    hint = low_latency_reason().value_or("");
}

// A latency readout.
if (const auto report = latency_report()) {
    const float engine = report->input_to_present_ms;
    const std::optional<float> driver =
        report->driver ? std::optional{report->driver->total_ms} : std::nullopt;
}
```

Graphs have the same five as nodes (*Settings / Low Latency*). All of them answer their
default on a host older than the calls (`has_low_latency()`), and are refused in a parallel
tick.

## With the frame rate limit and V-Sync

The driver's wait and the engine's frame rate limiter stand in the same place: after a frame is
presented and before the next one reads its input. Only one of them waits.

- While the mode is **on**, the driver paces the frames. `frame_rate_limit` is handed to it as
  the least time between frames, and the engine's limiter stands aside.
- While the mode is **off**, the engine's limiter keeps the limit, exactly as before.

Either way the limit counts **rendered** frames, and with V-Sync on a limit at or above the
display's rate is left to the display.

## With frame generation

The mode runs with either generator: the rendered frames send their markers and call the
driver's sleep as before, and each generated frame's present is marked as a generated one, so
the driver does not take it for a frame of the game's. The spacing of generated and real frames
is untouched.

**It does not lower latency there yet.** On the villa the figures with frame generation on are
the same with the mode off, on and on with boost ([`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md), *NVIDIA
Reflex*). What Reflex removes is a queue in front of the GPU, and with frames generated the
engine's own pacing of the two presents sets the frame rate, so there is no such queue for the
driver to remove; the wait that is there is between the engine's own threads, which is the
engine's to shorten and is not built. And the time a rendered frame is held back so that its
generated frame can be shown first is how every interpolating generator works
([Frame generation](upscaling.md#frame-generation)).

The engine's generators write a texture and the engine presents it; NVIDIA's own integration
(Streamline) presents the generated frames itself, on a queue of its own, with a pacer that
knows about Reflex. The differences are listed in [ADR 0126](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0126-nvidia-reflex.md).

## Reading latency

Two figures, which measure different things and are never mixed:

- **The engine's own** (`latency_ms`, `LatencyReport::input_to_present_ms`): from a frame's
  input being read to the present of that frame returning. It is there on every GPU and
  backend, with or without a low latency mode. The time the driver and the GPU take after the
  present returns, and the display's scan-out, are not in it.
- **The driver's** (`latency_driver_ms`, `LatencyReport::driver`): NVIDIA Reflex's own report,
  averaged over the frames it timed whole: from the simulation's start to the GPU finishing the
  frame (`total_ms`), and each stage's own time (simulation, render submit, present, driver, OS
  render queue, GPU render). It is there with the mode off too, since the markers are always
  sent.

The performance overlay (F10) shows both on its latency line, and a windowed run with
`--frames N` prints both when it ends.

Neither is the click-to-photon latency a camera or NVIDIA's Reflex Analyzer measures, which
adds the mouse, the display and everything between.

## 2D games

A 2D game's frames are drawn and presented by the same path, so everything above holds for
them unchanged.

## Where it does not run

- **Headless runs, captures, `ackee render`, parity, the editor's viewports:** there is no
  window, so there is no mode. The calls say "the renderer draws to no window".
- **Replays** (a fixed time step): the mode is held off, as dynamic resolution is, so a replay
  is paced by nothing but the replay.
- **Other GPUs and backends** (AMD, Intel, Apple, GL, the web): there is no mode, and the calls say
  why. The engine's own measure still works.

`r.low_latency off` (or `ACKEE_LOW_LATENCY=off`) switches the whole thing off for a process:
the device and the swapchain are then made exactly as on a machine without Reflex.

## The name

"NVIDIA Reflex" is NVIDIA's trademark. Name the setting as NVIDIA does where players choose it
("NVIDIA Reflex Low Latency", with the modes "Off", "On" and "On + Boost"), credit the trademark
where players can read it ("NVIDIA and NVIDIA Reflex are trademarks of NVIDIA Corporation"), and
check NVIDIA's own guidelines for the mark before release, as for DLSS
([NVIDIA's trademarks](upscaling.md#setting-up-dlss)).

## What it does not have

- **Reflex 2 Frame Warp**, which re-projects the finished frame to the latest mouse position.
- **NVIDIA's PC Latency statistics** for its overlay and for FrameView: the engine sends the
  driver's markers, but not the separate event stream those tools read.
- **AMD Anti-Lag 2 and Intel XeLL.** The layer is shaped to take another vendor's mode behind
  the same setting; none is built.

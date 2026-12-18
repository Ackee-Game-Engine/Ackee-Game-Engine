# Upscaling and frame generation

A frame costs roughly what its pixels cost. Drawing a 4K window at two thirds of its size on
each axis draws fewer than half the pixels, and a temporal upscaler can make up most of the
difference: the camera moves by a fraction of a pixel every frame, and the upscaler gathers the
frames it has seen, reprojected by their motion, into one at the window's size. This is what
shipped games do, and what Ackee does when a scene's anti-aliasing is `Fsr` or `Dlss`.

Frame generation goes the other way: the renderer draws every frame it did, and the window
shows an extra one between each two, made from the two around it.

## What each setting does, per tier

| `anti_aliasing` | Full tier (D3D12, Vulkan, Metal) | Downlevel tier (WebGL2-class) |
|---|---|---|
| `None`, `Fxaa`, `Taa` | As before: nothing, FXAA on the final image, or TAA at the render size | The same |
| `Fsr` | **FSR 3.1**: AMD's temporal upscaler, ported to Ackee's own compute shaders. Runs on any GPU of the tier | TAA at the quality mode's size, then **FSR 1**'s spatial upscale on the finished image |
| `Dlss` | **NVIDIA DLSS** on an RTX GPU in the windowed player, where its libraries are installed ([below](#setting-up-dlss)); FSR 3.1 everywhere else | As `Fsr` |

FSR 1 is what a device without compute shaders can run: it keeps no history and sharpens
edges within one frame, so it is better than a plain stretch (it keeps 86 % of the edge
contrast at two thirds scale where the stretch keeps 60 %) and not as good as a temporal
upscaler.

On that tier `spatial_upscaler` chooses the last step in any mode, after whatever anti-aliasing the
mode has: 1 is FSR 1, and 2 Apple **MetalFX** (FSR 1 where there is none). It is set from gameplay
and is for a phone, whose GPU pays more for TAA than upscaling saves: FXAA, a `render_scale` of 0.5
and MetalFX is the cheapest of them.

**Native** quality draws at the window's own size and uses the upscaler as anti-aliasing alone:
DLAA with DLSS, or FSR's native anti-aliasing. It costs more than TAA and is steadier.

## In a scene

```ron
environment: (
    anti_aliasing: Fsr,          // or Dlss
    upscaler_quality: Quality,   // Native, Quality, Balanced, Performance, UltraPerformance
    sharpness: 0.8,              // 0 (none) to 1; 0.8 is the default
),
```

| `upscaler_quality` | Drawn at, per axis | Pixels drawn |
|---|---|---|
| `Native` | 1× (the window's size) | 100 % |
| `Quality` (default) | 1 / 1.5 | 44 % |
| `Balanced` | 1 / 1.7 | 35 % |
| `Performance` | 1 / 2 | 25 % |
| `UltraPerformance` | 1 / 3 | 11 % |

DLSS draws at the size NVIDIA recommends for each mode, which is close to these. `sharpness`
is FSR's RCAS sharpening; DLSS ignores it, because NVIDIA has deprecated its own.

`upscaler_quality` and `sharpness` are left out of the file at their defaults, and a render
volume can change either of them like any other setting ([Volumes and
profiles](rendering.md#volumes-and-profiles)).

**What an upscaler changes in the frame.** The scene is drawn at the smaller size and
everything before the upscale runs there, including subsurface scattering, depth of field and
motion blur; bloom, the exposure, the tonemapper, the grade and the UI run at the window's size
after it, so text is always sharp. Textures are sampled with a mip bias of `log2(render /
output)`, so a wall reads as sharply as it would at the window's size; shadow maps are not
biased. The camera's jitter cycle grows with the ratio, which is what lets the upscaler fill in
the pixels it did not draw.

**What it needs from you: nothing.** Particles, rain and snow, strand hair and `Transparent`
materials have no motion vectors of their own, and an upscaler that moved them with the surface
behind them would leave trails. The renderer keeps a copy of the opaque scene before any of
them is drawn and tells the upscaler where they changed it (the *reactive mask*), so no emitter
or material has to say anything.

## From gameplay

The same settings are graphics settings by name ([The gameplay API](gameplay-api.md#game-state)),
for an options menu:

| Name | Values |
|---|---|
| `anti_aliasing` | 0 none, 1 FXAA, 2 TAA, 3 FSR, 4 DLSS |
| `spatial_upscaler` | On the Downlevel tier: 0 as the mode has it, 1 FSR 1, 2 MetalFX |
| `upscaler_available_metalfx` | 1 where the device has MetalFX; read only |
| `upscaler_quality` | 0 Native, 1 Quality, 2 Balanced, 3 Performance, 4 Ultra Performance |
| `sharpness` | 0 to 1 |
| `ray_reconstruction` | 0 or 1, on by default ([below](#ray-reconstruction)) |
| `dlss_model` | 0 Auto (NVIDIA's default for each mode, the default), 1 Transformer, 2 CNN ([below](#the-dlss-model-transformer-or-cnn)) |
| `frame_generation` | 0 or 1 ([below](#frame-generation)) |
| `dynamic_resolution` | 0 or 1, off by default ([below](#dynamic-resolution)) |
| `dynamic_resolution_budget` | The GPU time a frame may take, in milliseconds: 1 to 1000, 16.6 by default |
| `dynamic_resolution_min` | The lowest render scale it goes to, 0.25 to 2, 0.5 by default; set above the maximum, it moves the maximum up with it |
| `dynamic_resolution_max` | The highest, 0.25 to 2, 1 by default, where it starts; set below the minimum, it moves the minimum down with it |
| `render_scale` | While FSR or DLSS is chosen, the scale it draws at; setting it overrides the quality mode's, up to 1. While dynamic resolution runs, the scale it chose |
| `upscaler_available_fsr` | Read-only: always 1 |
| `upscaler_available_dlss` | Read-only: 1 where DLSS runs as itself here, 0 where asking for it gives FSR |
| `upscaler_available_ray_reconstruction` | Read-only: 1 where Ray Reconstruction can run |
| `dlss_model_active` | Read-only: the model DLSS Super Resolution runs, 1 Transformer or 2 CNN; 0 while DLSS does not draw. A CNN request that reads 1 was not taken |
| `ray_reconstruction_model_active` | Read-only: 1 (Transformer) while Ray Reconstruction draws, 0 otherwise |
| `frame_generation_available` | Read-only: 1 in a window on the Full tier |
| `dynamic_resolution_scale` | Read-only: the render scale in use, which is the fixed one wherever dynamic resolution does not run |
| `frame_rate_limit` | Rendered frames a second (0 for none). With frame generation on, twice as many are presented; see [V-Sync and the frame rate limit](gameplay-api.md#v-sync-and-the-frame-rate-limit) |

Asking for DLSS where it cannot run is not an error: `set_graphics("anti_aliasing", 4.0)`
returns `true` and the frame draws with FSR. The `upscaler_available_*` names are there so a
menu can grey the choice out beforehand. The read-only names refuse a write.

```rust
// Rust
use ackee::prelude::*;

#[derive(Component, Debug, Default)]
pub struct GraphicsMenu;

impl Behaviour for GraphicsMenu {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        // DLSS where this machine runs it, FSR everywhere else.
        let upscaler = if ctx.graphics("upscaler_available_dlss") > 0.5 { 4.0 } else { 3.0 };
        ctx.set_graphics("anti_aliasing", upscaler);
        ctx.set_graphics("upscaler_quality", 2.0); // Balanced
        ctx.set_graphics("sharpness", 0.6);

        if ctx.graphics("frame_generation_available") > 0.5 {
            ctx.set_graphics("frame_generation", 1.0);
        }
    }
}
```

```cpp
// C++
#include <ackee/ackee.hpp>

class GraphicsMenu : public ackee::Component {
    ACKEE_COMPONENT(GraphicsMenu)
public:
    void on_begin_play() override {
        // DLSS where this machine runs it, FSR everywhere else.
        const float upscaler = graphics("upscaler_available_dlss") > 0.5f ? 4.0f : 3.0f;
        set_graphics("anti_aliasing", upscaler);
        set_graphics("upscaler_quality", 2.0f); // Balanced
        set_graphics("sharpness", 0.6f);

        if (graphics("frame_generation_available") > 0.5f) {
            set_graphics("frame_generation", 1.0f);
        }
    }
};
ACKEE_REGISTER(GraphicsMenu);
```

Like every graphics setting, these sit on top of the scene and its volumes and outlive a
`load_game`; keep the player's choice in a player setting and put it back on start, as
[Breachline](samples.md#breachline) does. Its Anti-aliasing / upscaler row offers the same 0 to
4, turns the render resolution row into the quality mode while an upscaler is on, and shows
sharpness, Ray Reconstruction and frame generation only where this machine can run them, and
dynamic resolution (off, or a frame rate of 60, 90 or 120 to hold) only in a window.

## In the editor

The **Upscaling** card in Scene Settings holds the scene's anti-aliasing, quality and sharpness;
quality and sharpness grey out without an upscaler, and each quality mode is listed with the
render scale it gives. Beneath them the card says what this machine can run **in the player**,
and why not: FSR's path (FSR 3.1, or TAA with FSR 1), DLSS, Ray Reconstruction and frame
generation, and the project's own frame generation setting; and how dynamic resolution would
time the frames here (the GPU's timestamps, or the CPU's frame interval). Frame generation and
dynamic resolution are set in **Project Settings**, since they are `[window]` settings.

The editor's viewport never runs DLSS — only the windowed player asks for it, so the editor,
headless runs and tests all make their GPU device the same way on every machine — so a scene
set to `Dlss` draws with FSR in the viewport. The card works DLSS's answer out from the GPU and
the files beside the editor instead, and the player checks the driver and NVIDIA's libraries
when it starts.

While the game is playing the card is tagged `live` and shows what the viewport is drawing with:
the upscaler, the render and output sizes, the mip bias and the jitter cycle.

Three debug views in the viewport's shading menu show what an upscaler is given:

- **Motion vectors**: the direction in red (right) and green (down), brighter the longer, full
  at eight render pixels a frame, black where nothing moved. The sky shows the camera's own
  motion. Useful in any anti-aliasing mode: a ghost behind a moving object is almost always a
  missing or wrong vector here.
- **Reactive mask**: grey where the upscaler is told to trust this frame over its history
  (particles, rain, hair, transparent surfaces), with the transparency mask in blue where it
  reaches further. Black when no upscaler draws.
- **Guide buffers**: what [Ray Reconstruction](#ray-reconstruction) is handed besides the rays,
  in quadrants — the diffuse albedo top left, the specular albedo top right and the reflection
  rays' hit distance bottom left (white at the surface, black by 50 metres and where nothing was
  traced). It turns traced reflections on for the frame, as the reflection views do, and is
  black wherever Ray Reconstruction is not drawing the frame. That includes the editor's
  viewport, which never runs DLSS, so the menu's entry shows black there; the view is for a
  renderer that does, through `Renderer::set_debug_view(DebugView::GuideBuffers)`.

## Setting up DLSS

DLSS is optional, and nothing in Ackee needs it: without it, `Dlss` draws with FSR. It runs on
**NVIDIA RTX GPUs under D3D12 or Vulkan, on 64-bit Windows**, and only in the windowed player.

NVIDIA's libraries are not in the repository and are not downloaded by the build. You need
[NVIDIA's DLSS SDK](https://github.com/NVIDIA/DLSS) on disk (with its Git LFS files pulled),
and three steps.

**`ackee doctor` finds what you already have.** It says whether DLSS is set up, and when it is not
it looks for the SDK on your computer, whether or not `DLSS_SDK` is set, and prints steps 1 and 2
below as one command with your folders filled in:

```
warning  NVIDIA DLSS        NVIDIA's DLSS SDK is at D:\sdks\dlss, not set up for Ackee yet: games upscale with FSR, which every GPU runs
                            fix: in PowerShell, in the engine's checkout: $env:DLSS_SDK = 'D:\sdks\dlss'; cargo build -p ackee_ngx; pwsh scripts/fetch-dlss.ps1 -Destination 'D:\ackee\target\debug'
```

It looks in folders with "dlss" in their name: beside and above the engine, in your Downloads,
Documents, Desktop and home folders, in Program Files and at the top of each fixed drive, and one
level inside folders there that are named for SDKs or code (`sdks`, `dev`, `repos` and the like).
Anywhere else, set `DLSS_SDK`. The editor's Upscaling card says the same under *This machine*. Only
these tools look: a game never searches a player's computer, and DLSS is still loaded only from
beside the executable or `ACKEE_DLSS_DIR`, never from a folder the search found.

**1. Build the shim.** `ackee_ngx.dll` is Ackee's small C++ layer over NVIDIA's NGX. Point
`DLSS_SDK` at the SDK and build it; without `DLSS_SDK` the crate builds a stub that reports no
DLSS, which is what CI and every machine without the SDK get.

```powershell
$env:DLSS_SDK = 'D:\sdks\DLSS'
cargo build -p ackee_ngx --release
```

**2. Copy NVIDIA's libraries beside it.**

```powershell
pwsh scripts/fetch-dlss.ps1 -Destination target/release
```

This copies the production libraries — never the SDK's `dev` builds, which draw a watermark —
the SDK's licence as `DLSS-LICENSE.txt`, and the notices as `DLSS-NOTICES.txt`:

| File | What it is | |
|---|---|---|
| `ackee_ngx.dll` | Ackee's shim, from step 1 | Required |
| `nvngx_dlss.dll` | Super Resolution and DLAA | Required |
| `nvngx_dlssd.dll` | Ray Reconstruction | Copied when the SDK has it |
| `nvngx_dlssg.dll` | Frame Generation | Copied when the SDK has it |
| `DLSS-LICENSE.txt` | The SDK's licence | Always |
| `DLSS-NOTICES.txt` | NVIDIA's notices and the licences of the third-party code inside `nvngx_dlss.dll` | Always |

`nvngx_dlss.dll` has third-party code built into it (curl, stb, a bitmap font, parts of
Microsoft's and Khronos's headers), and NVIDIA's programming guide (section 4.2.3) asks every game
that ships it to include the notices of the guide's section 9.5, which run on through 9.6, in the
game's public documentation. They exist only in the guide's PDF, so the script extracts sections
9.5 and 9.6 from the SDK on your machine with poppler's `pdftotext`, which Git for Windows ships
in `mingw64\bin` (pass `-Pdftotext <path>` to use another).

**3. Give your game its own project id.** NVIDIA's driver keeps its per-application DLSS
settings under an id the game gives it when NGX starts (the guide's section 5.2.1), so each game
has its own, in `ackee.toml`:

```toml
[project]
name = "my_game"
language = "rust"
dlss_project_id = "3b1f9a52-7c4e-4d0b-9e8a-5f2c6d1e0a47"
```

`ackee new` writes a fresh one; for an older project, `ackee package` prints one to paste in when
it packages DLSS for a project without one. It must be 8-4-4-4-12 hexadecimal digits. Keep it for
the game's life, and don't copy it between projects: a game without one uses the id Ackee was
built with, which every such game shares, so to the driver they are all one application.

The player looks for the shim in `ACKEE_DLSS_DIR`, then beside itself. Its first log line says
whether it found DLSS (`dlss=true` beside the adapter and the tier), and when it did not, the
next says why:

```
INFO ackee_render::renderer: DLSS is off; asking for it draws with the portable FSR
  reason="..."
```

`DLSS draws the frames` in the log is DLSS starting when a scene first asks for it; `DLSS
could not start; drawing with the portable FSR` is the driver or NVIDIA's library turning it
down, and the reason says which.

**How DLSS's work reaches the GPU.** NVIDIA's evaluations — Super Resolution, Ray
Reconstruction and Frame Generation — are recorded into a command buffer of their own and put
into the frame between the renderer's own, so a DLSS frame goes to the GPU in one submission
like any other. On D3D12 that needs the shim built from this version of Ackee (interface 6,
which records into the engine's D3D12 command list): an older `ackee_ngx.dll` still works, but
submits the frame up to the upscaler first and DLSS's work after it, which is how every DLSS frame
went before. `ACKEE_DLSS_SPLICE=off` takes that older path on both backends, as an escape hatch;
the frames are the same either way, byte for byte.

`ACKEE_DLSS=off` runs a session as though the machine had no DLSS, and `ACKEE_DLSS=on` lets a
process other than the windowed player ask for it (a test, say).

**Packaging.** `ackee package` copies the shim, NVIDIA's libraries, `DLSS-LICENSE.txt` and
`DLSS-NOTICES.txt` into a Windows game when the shim and `nvngx_dlss.dll` are both beside the
`ackee` you package with, and names what it carried:

```
run it:  dist/my_game/my_game.exe
  with DLSS (ackee_ngx.dll, nvngx_dlss.dll, nvngx_dlssd.dll (Ray Reconstruction), nvngx_dlssg.dll (Frame Generation), DLSS-LICENSE.txt, DLSS-NOTICES.txt)
```

It writes the project's `dlss_project_id` into the game's `game.toml`, and adds a note when the
project has none or when `DLSS-NOTICES.txt` is missing (an older run of the script).

Without them the game is packaged without them and upscales with FSR. Two things to know before
shipping one that carries them:

- **The Visual C++ Redistributable.** The shim needs Microsoft's C++ runtime (`msvcp140.dll`),
  which a Rust game alone does not. On a machine without it DLSS does not load and the game
  falls back to FSR. Ship the redistributable with your installer, or say it is needed.
- **NVIDIA's licence.** The libraries are distributed under the "NVIDIA RTX SDKs LICENSE" in
  the SDK, which lets them ship as part of an application of your own on terms at least as
  protective as NVIDIA's, and asks you to notify NVIDIA before an application that uses DLSS is
  released commercially. Read `DLSS-LICENSE.txt` before you ship. `ackee_ngx.dll` contains
  NVIDIA code as well as Ackee's (it is linked with the SDK's loader library), so it is covered
  by the same terms.
- **The notices.** `DLSS-NOTICES.txt` travels in the game's folder; put its text in the game's
  public documentation too (its credits, manual or website), which is where the programming
  guide asks for it.
- **NVIDIA's trademarks.** Name it "NVIDIA DLSS" where players choose it, as the editor and
  Breachline do, and credit the trademarks somewhere they can read them ("NVIDIA, DLSS and RTX
  are trademarks of NVIDIA Corporation"; Breachline's Game options tab has the line). Check
  NVIDIA's own branding guidelines for the version you ship; they change.

FSR needs none of this: the FidelityFX code is MIT-licensed, ported into Ackee's shaders, and its
notice travels in them and in every package's `THIRD-PARTY-NOTICES.txt`.

## The DLSS model: Transformer or CNN

NVIDIA ships two generations of network for DLSS Super Resolution, and a game can offer the
choice as **DLSS model: Transformer / CNN** (`dlss_model`). The **Transformer** model keeps
fine detail sharper and holds still edges steadier in motion, with less ghosting; the **CNN**
model is the one DLSS used before it, softer and more prone to shimmer, and cheaper to run —
by the most on RTX 20 and 30 series cards, where NVIDIA's own timings put the Transformer
model's K at about two and a half times the CNN's cost, and M and L at five to seven times.
**Auto** (0, the default) is NVIDIA's own choice for each quality mode, which a newer DLSS
library can change.

| `dlss_model` | DLAA | Quality | Balanced | Performance | Ultra Performance |
|---|---|---|---|---|---|
| 0 Auto | NGX's default (K today) | NGX's default (K) | NGX's default (K) | NGX's default (M) | NGX's default (L) |
| 1 Transformer | K | K | K | M | L |
| 2 CNN | F | E | E | E | F |

The letters are NGX's *render presets*, which is how an application picks a network. In the
DLSS SDK Ackee builds against, K is the Transformer model and NGX's default for DLAA, Quality
and Balanced; M and L are the second-generation Transformer, NGX's defaults for Performance and
Ultra Performance; E and F are the CNN model, which NVIDIA has marked deprecated but still
ships, F being the one meant for DLAA and Ultra Performance. So the Transformer choice runs
exactly what Auto runs today, and holds it if NVIDIA changes its defaults.

Changing the model makes NVIDIA's DLSS feature again, as a new quality mode does: the next
frame takes longer (30 to 45 ms in the renderer on the RTX 4070, and about 70 ms the first
time CNN is chosen at a size and mode, for the check below) and starts DLSS's history over.

**Whether the CNN model runs.** NGX takes the preset as a hint, and has no way to be asked
which it used. A DLSS library without the CNN model ignores E and F, and so does a driver-side
override: the NVIDIA app's *DLSS Override — Model Presets* replaces whatever a game asks for
(its log says `Using DRS Overridden Preset K`). Ackee tells them apart by the video memory NGX
reports. A preset NGX ignores falls back to its default, the same network in the same memory,
and the CNN network is about two thirds the size of the default one; so the first time the CNN
model is asked for at a size and mode, a feature with NGX's default preset is made and measured
first, then the CNN one. What came of it is `dlss_model_active` — 2 where the CNN model runs, 1
where the Transformer model runs instead — so a menu can say "CNN isn't available with this
driver" rather than pretend. `ACKEE_NGX_LOG=1` writes NGX's verbose logs to
`%TEMP%\ackee-ngx`, which name the preset each mode ended up with.

**Ray Reconstruction is always the Transformer model.** The SDK has no CNN model for it (its
presets D and E are both Transformer networks), so while it draws the choice applies to
nothing; `ray_reconstruction_model_active` reads 1 then, and the choice takes effect again when
Super Resolution draws.

**What it costs.** NVIDIA's programming guide times the pass on its own at 4K Performance:
the CNN model at 1.02 ms on an RTX 4070 Ti against 1.97 ms for K and 2.74 ms for M, and on an
RTX 3060 2.08 ms against 5.05 ms and 11.10 ms. In the renderer on an RTX 4070 the Transformer
model's pass is 0.63 ms at 1600×900 Quality and 3.5 ms at 3840×2160 Performance
([`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md),
"The DLSS model"). The CNN model could not be timed there: that machine has the NVIDIA app's
override on, and runs the Transformer model whatever is asked.

## Ray Reconstruction

Ray-traced reflections ([Traced against the scene](rendering.md#traced-against-the-scene)) trace
one ray a pixel and denoise the result over time. With DLSS drawing the frame on a GPU that
traces, **Ray Reconstruction** replaces the engine's denoiser and the upscaler with one pass of
NVIDIA's: the rays are traced at the render size and handed over raw, with the surface's albedo,
normal and roughness to guide it.

It is on by default wherever it can run (`ray_reconstruction`, 1). On a rough metal floor the
frame-to-frame flicker falls to about a third of what the engine's denoiser leaves, a mirror
stays sharp where the denoiser softened it, and a moving camera settles faster. It is also
dearer: about 2.7 ms at 1080p Quality, where Super Resolution and the engine's denoiser
together are about 1 ms.

It needs `nvngx_dlssd.dll` beside the shim. `ACKEE_RAY_RECONSTRUCTION=off` keeps DLSS with the
engine's own denoiser. Virtual geometry, terrain, foliage and hair give it a neutral grey albedo
rather than their own, which it tolerates; everything else gives it the real one.

## Frame generation

Frame generation presents a generated frame between every two the renderer draws, so a window
shows about twice as many. It is set per project, and it is off by default:

```toml
[window]
frame_generation = true
```

or for one run, `ackee_player --frame-generation` (and `--no-frame-generation`). The editor's
**Project Settings** has the switch; `ackee package` carries it into `game.toml`. From gameplay,
`frame_generation` by name turns it on and off, and `frame_generation_available` says whether
this window can.

**Which generator.** DLSS Frame Generation where DLSS is drawing the frame, on an RTX 40 series
GPU or later, with `nvngx_dlssg.dll` beside the shim and **hardware-accelerated GPU scheduling**
turned on in Windows' graphics settings, which
NVIDIA requires; the log says so when it is off. FSR 3's generator everywhere else on the Full tier, whatever the upscaler — it is
ported into Ackee's shaders like the upscaler is.

**What it does.** The HUD-less frame goes to the generator and the UI is laid over the result
afterwards, so text is never smeared along the scene's motion. Every rendered frame is shown
after the generated one before it, which is **one frame of latency** — every interpolating
generator works that way. [NVIDIA Reflex](low-latency.md), on an NVIDIA GPU, runs with either
generator but wins none of it back: what it shortens is a queue in front of the GPU, which a
generating frame does not have.

**What it helps, and what it doesn't.** It helps a frame that is limited by the GPU: the villa
in a 3840×2160 window with DLAA goes from 65 to 100 frames a second presented, and with DLSS
Quality from 112 to 147. It helps a frame limited by the CPU little or not at all — the villa at
1080p with FSR Quality goes from 321 down to 298 — because the generator is more GPU work and the
pacing waits on the main thread. Either way the game renders, simulates and answers input at
half the presented rate, which is below what it did without frame generation. FSR 3's generator
costs about 5 ms at 4K against DLSS's 3.2 ms, so at that size it is worth much less. Without vsync
the player holds each real frame for half of what a frame takes to make, at most 25 ms, so the
two land evenly; with vsync the display spaces them, and a frame that already makes the display's
refresh gains nothing. A `frame_rate_limit` counts rendered frames, so a limit of 60 presents 120;
under one, the real frame is held half the limit's interval after the generated one, inside the
time the limiter would have waited anyway, and the two are evenly spaced at the full rate. The numbers are in [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md).

**Where it never happens.** Only a window generates frames. Headless runs, replays run for a
screenshot, `ackee render`, the editor's viewport and `ackee parity` keep the setting and ignore
it, so no screenshot or report ever holds a generated frame, and a replay's report is the same
with it on as off.

## Dynamic resolution

Dynamic resolution moves the render scale between two bounds to hold a GPU frame budget, while
the window's size stays where it is: an upscaler reconstructs the frame from whatever size it
was drawn at, and without one the composite stretches it. It is set per project, and it is off
by default:

```toml
[window]
# `true` takes the numbers shown; `false`, or leaving it out, keeps the scale fixed.
dynamic_resolution = { budget_ms = 16.6, min = 0.5, max = 1.0 }
```

The budget is the GPU time a frame may take, in milliseconds, and the bounds are render scales
from 0.25 to 2 with `min` no higher than `max`; the window starts at `max`. A table turns it on
unless it says `enabled = false`, which keeps the numbers for when it is turned on again. For
one run, `ackee_player --dynamic-resolution 16.6` or `--dynamic-resolution 8.3,0.6,1` (budget,
minimum, maximum) and `--no-dynamic-resolution`. `ackee run` passes the project's setting to the
player, `ackee package` carries it into `game.toml`, and the editor's **Project Settings** has
the switch with the budget and bounds beneath it. From gameplay, the names in the table above;
`dynamic_resolution_scale` says where the scale is now.

**How it decides.** The GPU times each frame with two timestamps of its own, from the frame's
first command to the end of its graph, whether or not the profiler is recording. With frame
generation on the clock stops before the generated frame is drawn, so the budget is the real
frame's. A measurement arrives a frame or two late, tagged with the scale it was drawn at, and
any drawn before the last change are thrown away. The controller smooths them and leaves the
scale alone while the smoothed time is between 0.85 and 1 times the budget. Outside that band it
steps towards 0.9 of the budget, taking the frame's cost as proportional to the pixels drawn, by
at most 0.2 and in multiples of 0.05, and then waits for four measurements at the new scale
before it acts again. So the render size changes a handful of times under a new load, not every
frame.

It is also careful in three ways. It steps up only where the prediction stays under 0.95 of the
budget. A single measurement counts as at most three budgets, so one hitch — a pipeline built, a
texture uploaded — does not throw the scale to the floor. And a scale it had to leave within
thirty measurements of reaching it is not tried again for 180 measurements (360, 720 and 1440 if
the same scale fails again), unless the load has plainly dropped, which is what stops a scale on
the edge of the budget from flickering. In the renderer's test a real 4 ms load against a
2.66 ms budget settles at 0.75 within 120 frames, two seconds at 60 Hz, and the scale is back at
1 five frames after the load goes.

**Without GPU timestamps** — a device with no timestamps inside encoders — the CPU's frame
interval stands in, which is the GPU's time only when the GPU is what the frame waits for. With
vsync that interval never falls below the display's refresh, so a budget at or below the refresh
period never sees headroom and the scale only goes down: set the budget a little above it (17 ms
on a 60 Hz display), or turn vsync off. The log says so once, and the editor's Upscaling card
says which of the two this GPU would use.

**With an upscaler** only the render size moves. The upscaler's colour, depth and motion are
copied into textures sized for the upper bound, with the frame in their corner, so FSR 3 and DLSS
see the same textures every frame and keep their history across a change: the first frame after
a step down scores SSIM 0.9998 against the frame before it, where a history started over scores
0.9955. While an upscaler is chosen the upper bound is at most 1, and while DLSS draws both
bounds stay inside the range of render sizes NGX evaluates the quality mode at, so its feature is
not made again.

**What still starts over.** Under DLSS a scale of exactly 1 is DLAA, which is another NVIDIA
feature, so stepping onto or off it starts DLSS's history over. Ray Reconstruction is made again
at every new render size. And TAA draws at the render size with nothing pooled, so its history
starts over at every change; FXAA and no anti-aliasing have no history to lose, but are
stretched to the window with a linear filter. Dynamic resolution is at its best with FSR, or
with DLSS below 1.

**`render_scale`** reads the scale the controller chose while it runs. A scale written by name is
kept, and takes over again when dynamic resolution stops.

**On a warm device.** On macOS and iOS the upper bound comes down as the device heats up, and goes
back when it cools ([Presets, heat and battery](mobile.md#presets-heat-and-battery)).

**Where it never happens.** Only a window moves the scale, and not while it is replaying a
recording: a replay runs on a fixed step and draws at the fixed scale. Headless runs,
screenshots, `ackee render`, the editor's viewport and `ackee parity` keep the setting, read it
back by name and draw at the scale they draw at without it, so no report or screenshot depends on
how fast the GPU was. Nothing records the scales a run chose to play them back; a reproducible
run is simply drawn at the fixed scale.

A windowed run with `--frames` ends by printing where the scale was left, the render and output
sizes, how many times it changed, the budget and the last measurement, and whether the GPU's
timestamps or the CPU's interval took it.

## What parity covers

`ackee parity` compares the portable FSR like everything else, byte for byte between C++ and
Rust, loose and packaged: `villa_fsr` and `seasons_fsr` in `samples/parity.toml` are the villa
and the seasons island drawn with `anti_aliasing = 3` at Quality ([Checking that C++ and Rust
agree](samples.md#checking-that-c-and-rust-agree)). The seasons row compares frame 300 rather
than the storm's arrival at 405, which does not yet repeat from run to run at FSR Quality.

DLSS is not in parity and never will be: its output belongs to NVIDIA's driver and model, so the
renderer's tests hold it to reference images within a tolerance instead. Frame generation is not
in parity because parity never sees a generated frame.

## Further reading

- [ADR 0047](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0047-temporal-upscalers.md)
  — why FSR is a port rather than AMD's libraries, why DLSS goes through a shim, and why only
  the windowed player asks for it.
- [ADR 0048](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0048-frame-generation-and-presentation.md)
  — why frame generation writes a texture rather than replacing the swapchain, and how the
  frames are paced.
- [ADR 0126](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0126-nvidia-reflex.md)
  — NVIDIA Reflex through the driver's own interfaces, and how it sits with frame generation.
- [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md)
  — what each upscaler costs.

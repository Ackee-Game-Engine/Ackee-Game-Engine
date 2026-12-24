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
| `dlss_model` | 0 Auto (NVIDIA's choice for the mode and the card, the default), 1 Transformer, 2 CNN, 3 Transformer 2 ([below](#the-dlss-model)) |
| `frame_generation` | 0 off, 1 one generated frame between every two (2X); with DLSS on a card that can, 3 to 6 for 3X to 6X and 7 for dynamic ([below](#frame-generation)) |
| `frame_generation_target` | The rate the dynamic mode aims at, 24 to 1000 frames a second; 0, the default, is the display's |
| `frame_generation_paused` | 1 while the game shows a menu over the whole screen; the engine does the same itself while the game is paused or loading |
| `dynamic_resolution` | 0 or 1, off by default ([below](#dynamic-resolution)) |
| `dynamic_resolution_budget` | The GPU time a frame may take, in milliseconds: 1 to 1000, 16.6 by default |
| `dynamic_resolution_min` | The lowest render scale it goes to, 0.25 to 2, 0.5 by default; set above the maximum, it moves the maximum up with it |
| `dynamic_resolution_max` | The highest, 0.25 to 2, 1 by default, where it starts; set below the minimum, it moves the minimum down with it |
| `render_scale` | While FSR or DLSS is chosen, the scale it draws at; setting it overrides the quality mode's, up to 1. While dynamic resolution runs, the scale it chose |
| `upscaler_available_fsr` | Read-only: always 1 |
| `upscaler_available_dlss` | Read-only: 1 where DLSS runs as itself here, 0 where asking for it gives FSR |
| `upscaler_available_ray_reconstruction` | Read-only: 1 where Ray Reconstruction can run |
| `dlss_model_active` | Read-only: the model DLSS Super Resolution runs, by the same numbers; 0 while DLSS does not draw. Another than was asked for means that NVIDIA's library did not take it |
| `ray_reconstruction_model_active` | Read-only: 1 (Transformer) while Ray Reconstruction draws, 0 otherwise |
| `frame_generation_available` | Read-only: 1 in a window on the Full tier |
| `frame_generation_max` | Read-only: the most frames this machine shows for each rendered one, 2 to 6; 0 where it generates none. More than that is given as that |
| `frame_generation_multiplier` | Read-only: how many it showed for the last one, 1 while none are generated |
| `dynamic_resolution_scale` | Read-only: the render scale in use, which is the fixed one wherever dynamic resolution does not run |
| `frame_rate_limit` | Rendered frames a second (0 for none). With frame generation on, two to six times as many are presented; see [V-Sync and the frame rate limit](gameplay-api.md#v-sync-and-the-frame-rate-limit) |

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

Ackee uses it through [NVIDIA Streamline](https://github.com/NVIDIA-RTX/Streamline), which carries
DLSS and [Reflex](low-latency.md) together. Its files are not in the repository and are not
downloaded by the build. You need a release of the Streamline SDK on disk
(`streamline-sdk-v*.zip`, from [its releases](https://github.com/NVIDIA-RTX/Streamline/releases),
unpacked; a git checkout has no libraries in it) and two steps. Ackee is built against
**2.14.16**, which brings DLSS 310.9.16, the DLSS 4.5 models among them.

**`ackee doctor` finds what you already have.** It says whether DLSS is set up, and when it is not
it looks for the SDK on your computer, whether or not `STREAMLINE_SDK` is set, and prints step 1
with your folders filled in:

```
warning  NVIDIA DLSS        NVIDIA's Streamline SDK is at D:\sdks\streamline, not set up for Ackee yet: games upscale with FSR, which every GPU runs
                            fix: in PowerShell, in the engine's checkout: pwsh scripts/fetch-dlss.ps1 -Sdk 'D:\sdks\streamline' -Destination 'D:\ackee\target\debug'
```

It looks in folders with "streamline" or "dlss" in their name: beside and above the engine, in your
Downloads, Documents, Desktop and home folders, in Program Files and at the top of each fixed
drive, and one level inside folders there that are named for SDKs or code (`sdks`, `dev`, `repos`
and the like). Anywhere else, set `STREAMLINE_SDK`. The editor's Upscaling card says the same under
*This machine*. Only these tools look: a game never searches a player's computer, and DLSS is still
loaded only from beside the executable or `ACKEE_DLSS_DIR`, never from a folder the search found.

**1. Copy NVIDIA's files beside the player.**

```powershell
pwsh scripts/fetch-dlss.ps1 -Sdk D:\sdks\streamline -Destination target/release
```

This copies the production libraries — never the SDK's `development` builds, which draw a
watermark — with their licences and notices:

| File | What it is | |
|---|---|---|
| `sl.interposer.dll`, `sl.common.dll` | Streamline itself | Required |
| `sl.dlss.dll`, `nvngx_dlss.dll` | Super Resolution and DLAA | Required |
| `sl.dlss_d.dll`, `nvngx_dlssd.dll` | Ray Reconstruction | Both or neither |
| `sl.dlss_g.dll`, `nvngx_dlssg.dll` | Frame Generation, which needs Reflex too | Both or neither |
| `sl.reflex.dll`, `sl.pcl.dll`, `NvLowLatencyVk.dll` | Reflex and its latency markers | Together |
| `STREAMLINE-LICENSE.txt`, `DLSS-LICENSE.txt`, `REFLEX-LICENSE.txt` | The licences of each | Always |
| `DLSS-NOTICES.txt` | NVIDIA's notices and the licences of the third-party code inside `nvngx_dlss.dll` | Always |

`nvngx_dlss.dll` has third-party code built into it (curl, stb, a bitmap font, parts of
Microsoft's and Khronos's headers), and NVIDIA's programming guide (section 4.2.3) asks every game
that ships it to include the notices of the guide's section 9.5, which run on through 9.6, in the
game's public documentation. They exist only in the guide's PDF, so the script extracts sections
9.5 and 9.6 from the SDK on your machine with poppler's `pdftotext`, which Git for Windows ships
in `mingw64\bin` (pass `-Pdftotext <path>` to use another).

**2. Give your game its own project id.** NVIDIA's driver keeps its per-application DLSS
settings under an id the game gives it when DLSS starts (the guide's section 5.2.1), so each game
has its own, in `ackee.toml`:

```toml
[project]
name = "my_game"
language = "rust"
dlss_project_id = "3b1f9a52-7c4e-4d0b-9e8a-5f2c6d1e0a47"
```

`ackee new` writes a fresh one; for an older project, `ackee package` prints one to paste in when
it packages DLSS for a project without one. It must be 8-4-4-4-12 hexadecimal digits. Keep it for
the game's life, and don't copy it between projects: a game without one uses Ackee's own, which
every such game shares, so to the driver they are all one application.

**When it starts.** Streamline has to be there before the graphics device is, so the player decides
once, as it starts: an NVIDIA GPU, the files in `ACKEE_DLSS_DIR` or beside the player, and NVIDIA's
two signatures on them. So files added while a game runs are found at its next start, and
`r.streamline` (`ACKEE_STREAMLINE=off`), which does without Streamline altogether, is read then
too; an options screen that offers it should say that it takes a restart. Which upscaler, model and
multiplier run can change at any time. The log says what was found:

```
INFO ackee_streamline::session: NVIDIA Streamline started api=Vulkan directory=... features=[SuperResolution, ...]
```

or `NVIDIA Streamline is not used`, with the reason, and then `DLSS is off; asking for it draws with
the portable FSR`. `DLSS draws the frames` is DLSS starting when a scene first asks for it.

**What it costs to have it there.** Finding out what the GPU can do takes NVIDIA's libraries about
three seconds as the game starts. After that a frame costs nothing more on Direct3D 12, and about
0.4 ms more on Vulkan whether or not a feature runs
([`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md),
*NVIDIA Streamline*). A game that wants neither DLSS nor Reflex's part in it can leave it out with
`r.streamline = "off"` under `[cvars]` in `ackee.toml`; Reflex then goes through the driver.

**What it does on a player's machine.** The engine never asks Streamline to update itself. NVIDIA's
display driver has an updater of its own (`nvngx_update.exe`) that it starts when any program starts
DLSS, and the NVIDIA app can replace the DLSS version and model a game runs; neither is the game's
to stop.

`ACKEE_DLSS=off` runs a session as though the machine had no DLSS, and `ACKEE_DLSS=on` lets a
process other than the windowed player ask for it (a test, say).

**Packaging.** `ackee package` copies NVIDIA's files, their licences and `DLSS-NOTICES.txt` into a
Windows game when Streamline and Super Resolution's files are beside the `ackee` you package with,
and says which features it carried:

```
run it:  dist/my_game/my_game.exe
  with DLSS (Super Resolution, Ray Reconstruction, Frame Generation, Reflex; STREAMLINE-LICENSE.txt, DLSS-LICENSE.txt, REFLEX-LICENSE.txt, DLSS-NOTICES.txt)
```

It writes the project's `dlss_project_id` into the game's `game.toml`, adds a note when the project
has none or when `DLSS-NOTICES.txt` is missing, and refuses one of NVIDIA's development builds.

Without the files the game is packaged without them and upscales with FSR. Know this before
shipping one that carries them:

- **The Visual C++ Redistributable.** Streamline's libraries need Microsoft's C++ runtime
  (`msvcp140.dll`), which a Rust game alone does not. On a machine without it DLSS does not load
  and the game falls back to FSR. Ship the redistributable with your installer, or say it is needed.
- **NVIDIA's licences.** Streamline is MIT-licensed. The DLSS libraries come under the "NVIDIA RTX
  SDKs LICENSE", which lets them ship as part of an application of your own on terms at least as
  protective as NVIDIA's, and asks you to notify NVIDIA before an application that uses DLSS is
  released commercially. Read `DLSS-LICENSE.txt` and `REFLEX-LICENSE.txt` before you ship.
- **The notices.** `DLSS-NOTICES.txt` travels in the game's folder; put its text in the game's
  public documentation too (its credits, manual or website), which is where the programming
  guide asks for it.
- **NVIDIA's trademarks.** Name the settings as NVIDIA does where players choose them: "DLSS Super
  Resolution" (Quality, Balanced, Performance, Ultra Performance, DLAA), "DLSS Frame Generation"
  (Off, 2X to 6X, Dynamic), "DLSS Ray Reconstruction" and "NVIDIA Reflex Low Latency" (Off, On, On +
  Boost). Show them only where the machine runs them. Credit the trademarks where players can read
  them ("NVIDIA, DLSS and RTX are trademarks of NVIDIA Corporation"; Breachline's Game options tab
  has the line), and check NVIDIA's own guidelines for the version you ship: the SDK has them (`RTX
  UI Developer Guidelines.pdf`), and the marks need NVIDIA's approval before a game ships them.

FSR needs none of this: the FidelityFX code is MIT-licensed, ported into Ackee's shaders, and its
notice travels in them and in every package's `THIRD-PARTY-NOTICES.txt`.

## The DLSS model

NVIDIA ships three networks for DLSS Super Resolution, and a game can offer the choice as **DLSS
model** (`dlss_model`):

- **Transformer 2** (3), DLSS 4.5's second generation: the sharpest and steadiest, and the dearest.
- **Transformer** (1), DLSS 4's: sharper and with less ghosting than the CNN.
- **CNN** (2), the one before it, which NVIDIA has deprecated: softer, and the cheapest.

**Auto** (0, the default) follows NVIDIA's guidance by the quality mode and the card. The second
generation runs at its best on RTX 40 series cards and newer; on the older ones NVIDIA's own
timings have it at twice the first's cost or more, so there Auto keeps the first in every mode.

| `dlss_model` | DLAA, Quality, Balanced | Performance | Ultra Performance |
|---|---|---|---|
| 0 Auto, RTX 40 and newer | Transformer (K) | Transformer 2 (M) | Transformer 2 (L) |
| 0 Auto, RTX 20 and 30 | Transformer (K) | Transformer (K) | Transformer (K) |
| 1 Transformer | K | K | K |
| 2 CNN | E; F for DLAA | E | F |
| 3 Transformer 2 | M | M | L |

The letters are NVIDIA's *render presets*, which is how an application picks a network. On the
newer cards Auto asks for NVIDIA's default, which a newer DLSS library can change; a model asked
for by name is held.

Changing the model makes the DLSS feature again, as a new quality mode does: the next frame takes
longer and starts DLSS's history over.

**Whether the model asked for runs.** DLSS takes the preset as a hint and has no way to be asked
which it used. A library without that model falls back to its default, and so does an override in
the driver: the NVIDIA app's *DLSS Override — Model Presets* replaces whatever a game asks for. The
networks take different amounts of video memory, so the first time a model other than the mode's
default is asked for at a size and mode, a frame runs the default and is measured, then the model.
What came of it is `dlss_model_active`, so a menu can say that a model isn't available rather than
pretend, and the log says when it was not taken.

**Ray Reconstruction has models of its own**, all Transformers. It runs NVIDIA's default, DLSS
4.5's, on every RTX card, as NVIDIA recommends; while it draws, `dlss_model` applies to nothing and
`ray_reconstruction_model_active` reads 1.

**What it costs.** NVIDIA's programming guide times the pass on its own at 4K Performance: on an RTX
4070 Ti the CNN at 1.02 ms, K at 1.97 ms and M at 2.74 ms; on an RTX 3060 2.08 ms, 5.05 ms and
11.10 ms. What the renderer measures on an RTX 4070 is in
[`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md),
*The DLSS models*.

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

It needs `sl.dlss_d.dll` and `nvngx_dlssd.dll` beside the player. `ACKEE_RAY_RECONSTRUCTION=off` keeps DLSS with the
engine's own denoiser. Virtual geometry, terrain, foliage and hair give it a neutral grey albedo
rather than their own, which it tolerates; everything else gives it the real one.

## Frame generation

Frame generation shows generated frames between the ones the renderer draws, so a window shows two
or more times as many. It is set per project, and it is off by default:

```toml
[window]
frame_generation = "2x"   # "off", "2x" to "6x", or "dynamic"; true is "2x"
```

or for one run, `ackee_player --frame-generation-mode 2x` (`--frame-generation` is the same, and
`--no-frame-generation` is off). The editor's **Project Settings** has the choice; `ackee package`
carries it into `game.toml`. From gameplay, `frame_generation` by name sets it, and
`frame_generation_available` and `frame_generation_max` say what this window can do.

**Which generator.** **DLSS Frame Generation** where DLSS is drawing the frame, on an RTX 40 series
GPU or later, with Frame Generation's and Reflex's files beside the player and
**hardware-accelerated GPU scheduling** turned on in Windows' graphics settings, which NVIDIA
requires; the log says so when it is off. FSR 3's generator everywhere else on the Full tier,
whatever the upscaler — it is ported into Ackee's shaders like the upscaler is — and always 2X.

**More than one frame (DLSS Multi Frame Generation).** `3x` to `6x` and `dynamic` need an RTX 50
series card. On another, and with FSR 3, the most the machine does is what it gets, and the log
says so. With V-Sync on, a multiplier that would make more frames than the display can show is
brought down to what NVIDIA's guide allows for its refresh rate, because the extra frames would only
queue. `dynamic` picks the multiplier as the game runs, to reach the display's rate or
`frame_generation_target`. On Direct3D 12 that is NVIDIA's DLSS Dynamic Multi Frame Generation
(driver 595.41 or newer; an older one gets the highest fixed multiplier). On Vulkan, where NVIDIA has
none, it is the engine's own, so a menu there should not call it by NVIDIA's name.

> **Not yet seen on hardware.** `3x` to `6x` and both dynamic modes are built and tested up to where
> an RTX 50 card is needed, and nobody has run them on one yet. 2X runs on the RTX 4070 the engine
> is developed on.

**What DLSS Frame Generation brings with it.** NVIDIA's plugin owns the window's swapchain while it
generates, so:

- **Reflex is on**, whatever `low_latency` says: it does not run without. The setting is kept and
  comes back when generation is turned off.
- **V-Sync on Vulkan is off** meanwhile; Direct3D 12 keeps it.
- **Only the window in front generates.** NVIDIA stops for a window without the keyboard focus.
- **An scRGB (16-bit float) window** gets FSR 3's generator; SDR and HDR10 windows get NVIDIA's.
- **Turning it on or off** makes the swapchain again, which can show as a flicker, so do it from an
  options menu and not from the middle of play.

**When it stops by itself.** Nothing is generated while the game is paused or loading, which NVIDIA
asks for and which would only blur a still picture. Set `frame_generation_paused` while a menu of
your own covers the screen. Motion blur is halved while frames are generated, because each frame is
on screen for half the time.

**What it does.** The HUD-less frame goes to the generator and the UI is laid over the result
afterwards, so text is never smeared along the scene's motion. Every rendered frame is shown
after the generated one before it, which is **one frame of latency** — every interpolating
generator works that way. The rest of what a generating game waits for can be taken out, with
[NVIDIA Reflex](low-latency.md#with-frame-generation) on.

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
bounds stay inside the range of render sizes DLSS takes in the quality mode, so its feature is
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

## Streamline and your tools

Streamline is an *interposer*: a library between the engine and the graphics API. While it is in the
process, tools that sit in the same place see it:

- **GPU captures.** Capture with `ACKEE_STREAMLINE=off` in RenderDoc or PIX: the process is then as
  it is on a machine without NVIDIA's files, and DLSS's frames are drawn with FSR. To look at DLSS's
  own work use NVIDIA Nsight Graphics, which knows its markers.
- **Overlays** (Steam, Discord, frame counters) hook the swapchain, which is Streamline's while DLSS
  generates frames, with presents of its own on other queues. NVIDIA asks overlays not to assume
  one queue and one present a frame; one that does may count the frames rendered, or not show.
  The engine's own overlay (F10) shows the frames rendered and the frames shown.
- **The Direct3D 12 debug layer** sees Streamline's calls beside the engine's. To tell whose a
  message is, run again with `ACKEE_STREAMLINE=off`.
- **Crash reports.** The GPU's breadcrumbs name the engine's passes; NVIDIA's work has no markers of
  the engine's, so a hang in it is one in the pass it was recorded in (`upscale`). A crash in
  Streamline's own code is written by NVIDIA to `C:\ProgramData\NVIDIA\Streamline\`, in a folder
  named after the game's executable, and not by Ackee.
- **The editor never loads it**, so its viewport, thumbnails and captures are as they were.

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
  — why FSR is a port rather than AMD's libraries, and why only the windowed player asks for DLSS.
- [ADR 0149](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0149-nvidia-streamline.md)
  — why DLSS and Reflex go through NVIDIA Streamline, and what it does in the process.
- [ADR 0048](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0048-frame-generation-and-presentation.md)
  — why FSR 3's frame generation writes a texture rather than replacing the swapchain, and how its
  frames are paced.
- [ADR 0126](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0126-nvidia-reflex.md)
  — NVIDIA Reflex through the driver's own interfaces, and how it sits with frame generation.
- [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md)
  — what each upscaler costs.

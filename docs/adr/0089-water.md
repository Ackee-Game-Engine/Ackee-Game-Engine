# ADR 0089: Water is computed on the CPU in closed form, and drawn from the same constants

- **Status:** Accepted (Phase 52, in part)
- **Date:** 2026-10-09

## Context

Phase 52 asked for oceans, lakes, rivers and pools that carve the terrain, waves set by the
wind, rendering with refraction, depth colour, foam, caustics and an underwater view, buoyancy
and swimming that replicate, gameplay queries in both languages, tools, and a harbour sample.
The engine's rule for weather already settled the hard question: anything gameplay can observe
must be a deterministic function of position, tick and seed, so a replay, a server and every
client agree without sending it.

## Decision

### Gerstner waves from a spectrum, evaluated in closed form

A body's surface is a sum of up to 32 Gerstner waves drawn from a JONSWAP spectrum (wind speed,
fetch, direction, spread, choppiness, seed). Each is closed form, so the height at a point and a
time is an evaluation, not a simulation: no state, nothing to replicate, and the same answer in
the physics step, a gameplay query and a test. Transcendentals use `libm`, so the CPU surface is
the same bits on every platform. A height query inverts the waves' horizontal displacement by
four fixed-point steps; the GPU takes the same four.

Each wave's phase at the frame's time is reduced to one turn on the CPU in f64 before it is
uploaded, so the GPU's f32 carries only the position's share and a session hours long keeps its
precision. The renderer's test holds the GPU surface to the CPU's within a centimetre.

Steepness is shared so the sum of `Q·k·a` is the choppiness: crests sharpen but never loop.

### The weather scales the waves; it does not regenerate them

`follow_weather` scales every wave's amplitude by `(wind / wind_speed)²`, capped at four, and
divides steepness by the factor above one. Regenerating the spectrum from the live wind would
give a smoother physical answer but would replace the sea under a floating boat whenever the
wind changed, and change every phase; scaling keeps wavelengths, directions and phases, so the
sea swells in place. The wind is quantised to 0.1 m/s so a transition rebuilds the waves every
so often rather than every tick. The gust is ignored: a sea answers the wind over minutes.

### Buoyancy and swimming live in the physics step

Floating bodies are pushed on four pontoons from the CPU surface inside `step_fixed`, before
the solver, and the water's clock is in the physics snapshot, so rollback and prediction need
nothing new. Swimming replaces a character's vertical move in deep water before the move is
shaped, and leaves it alone elsewhere. Without water bodies nothing runs, and the determinism
hash is unchanged.

### Drawing: the same constants, and visual detail that is never queried

The vertex stage lifts a body's rest mesh by the same waves. Everything added on top — three
bands of short ripples, their advection along a river's flow, rain rings, caustics, light
through crests, shore and fold foam — changes only the normal or the colour, so it can never
disagree with a query. The water pass binds its own group (the Downlevel forward pass has no
texture slots left), refracts a copy of the scene taken after the opaque pass on Full, and is
blended on Downlevel.

The roadmap's FFT cascades are replaced for now by the fixed ripple bands: the same role
(choppiness and normal detail the queries never see) at a fraction of the work, with no FFT
pass to schedule. Wakes come from a camera-local ripple field on the GPU (a height and a
velocity per cell, stepped by the wave equation and kicked under every floating body and
swimmer the engine reports), which nothing on the CPU reads.

### Shores, snow and navigation read the same field

The surface state's ground probe asks the physics' water field what water a cell is in: under a
body it stays soaked and holds no snow; on a shore it is wetted as high as half the waves'
significant height. A scene with a `water` nav area gets it painted under every body, in runs of
one-metre boxes from the bed to half a metre under the surface.

### Overlapping bodies

Where bodies overlap, the highest surface wins. A harbour is the sea inside a breakwater, not a
second body, so there is one set of waves; a river laid into the sea runs above it.

## Consequences

- A body's water is a file, edited as one undo step, with the world following it.
- Gameplay reads the water at ABI 1.35 in both languages; the physics and the queries cannot
  disagree because they read the same field at the same time.
- A sea that follows the weather is bounded at four times its designed height, so a storm on a
  calm lake stays a lake.
- The island, buggy and seasons samples' seas are ocean bodies; the seasons sea follows its
  weather.
- What is not built (FFT cascades, viewport spline handles, sensor events)
  is listed in the roadmap's as-built notes.

# ADR 0089: Water is computed on the CPU in closed form, and drawn from the same constants

- **Status:** Accepted (Phase 52; the FFT ocean, painted flow and viewport handles added in
  68g, 2026-10-26)
- **Date:** 2026-10-09, amended 2026-10-26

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

The vertex stage lifts a body's rest mesh by the same waves. Everything added on top — the FFT
ocean's short waves, three bands of short ripples on other bodies, their advection along a
river's flow, rain rings, caustics, light through crests, shore and fold foam — is visual and
never queried. Most of it changes only the normal or the colour; the two things that move the
surface (the FFT ocean near the camera and the wake field) move it by centimetres. The water
pass binds its own group (the Downlevel forward pass has no texture slots left), refracts a
copy of the scene taken after the opaque pass on Full, and is blended on Downlevel.

### The FFT ocean carries the spectrum's tail, above the Gerstner band (68g)

The Gerstner waves hold the JONSWAP spectrum from half its peak frequency to four times it.
On Full an ocean adds the rest of the spectrum, above that band, by Tessendorf's FFT method in
three cascades of 128² points. The first tile is twelve of the band's longest waves across, so
the band starts on its twelfth grid point, not its first few where directions are coarse. Each
next tile is 4.7 times smaller, a ratio that is not a whole number so the tiles never repeat
in step. Each cascade holds only its own band of wavenumbers, so nothing is counted twice and
the sum is the spectrum.

Splitting the spectrum this way, rather than drawing the whole spectrum by FFT and the
Gerstner waves only for the CPU, keeps the drawn sea and the floated sea the same sea. They
differ by the tail alone, centimetres (a significant height of about 14 cm at 12 m/s), so a
boat sits on the water it is drawn on. The FFT is never read back, never in a report, and not on
Downlevel.

`h0(k)` is drawn on the CPU from the body's seed (Box–Muller over the waves' hash), with a
cos^p spreading round the waves' direction (p from the spread). Each frequency is rounded down
to a multiple of 2π / 256 s, so the sea repeats every 256 s exactly and the GPU's f32 time
stays below 256 however long a session runs. The time is reduced in f64 on the CPU, as the
Gerstner phases are. The GPU evolves the spectrum, packs eight real fields into four complex
ones, transforms rows and then columns a workgroup per line in shared memory, and writes two
`Rgba16Float` array textures: displacement with dDx/dz, and slopes with dDx/dx and dDz/dz.
The surface samples them through a repeating sampler. It takes:

- displacement from the first cascade within 60 m, where the mesh is fine enough;
- slopes from every cascade, each fading out between 20 and 40 tiles away instead of mipmaps;
- the derivatives into the Jacobian with the swell's, for foam.

The weather scales the FFT ocean by the same factor as the swell, and its choppiness falls by
the same division above one. One ocean in a scene wears it (the first with waves). Lakes,
rivers and pools keep the fixed ripple bands, which a river advects along its flow. The FFT
runs in its own render-graph pass, `water spectrum`, so the profile shows its cost.

### Painted flow is gameplay's flow too (68g)

A body may carry a `flow_map`: the painted cells of a grid in its space, each a flow and a
weight blending it over the spline's flow, bilinearly between cell centres. It is authored data
in the body's file, deterministic and on the CPU. So it is the body's flow everywhere: what
buoyancy pushes with, what a swimmer drifts with, what the surface advects its ripples along.
Making it visual only would have the water's ripples run one way while a boat drifts another.
A body without a map gives the same flow, bit for bit, as before, and its file is unchanged.
The cook parses `*.water.ron` files, so a broken map fails the cook, not the game.

Wakes come from a camera-local ripple field on the GPU (a height and a velocity per cell,
stepped by the wave equation and kicked under every floating body and swimmer the engine
reports), which nothing on the CPU reads.

### Shores, snow and navigation read the same field

The surface state's ground probe asks the physics' water field what water a cell is in: under a
body it stays soaked and holds no snow; on a shore it is wetted as high as half the waves'
significant height. A scene with a `water` nav area gets it painted under every body, in runs of
one-metre boxes from the bed to half a metre under the surface.

### Overlapping bodies

Where bodies overlap, the highest surface wins. A harbour is the sea inside a breakwater, not a
second body, so there is one set of waves; a river laid into the sea runs above it.

## Consequences

- A body's water is a file, edited as one undo step, with the world following it: in the
  inspector, by dragging the outline's handles in the viewport, or by painting its flow.
- Gameplay reads the water at ABI 1.35 in both languages; the physics and the queries cannot
  disagree because they read the same field at the same time.
- A sea that follows the weather is bounded at four times its designed height, so a storm on a
  calm lake stays a lake.
- The island, buggy and seasons samples' seas are ocean bodies; the seasons sea follows its
  weather.
- The FFT ocean adds a compute pass on Full when an ocean is drawn (its cost is in
  `docs/perf.md`), and changes the Full tier's frames of every scene with an ocean in view
  (the harbour, the island, the buggy and the seasons samples). Downlevel and scenes without
  an ocean draw as before.
- What is not built (the FFT on lakes and rivers or on a second ocean, mipmapped tiles, adding
  outline points in the viewport, sensor events) is listed in the roadmap's as-built notes.

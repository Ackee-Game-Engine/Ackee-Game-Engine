# ADR 0090: The weather is the base of a field, sampled where it is needed

- **Status:** Accepted (Phase 53; completed in 68g, 2026-10-26)
- **Date:** 2026-10-09

## Context

Phase 53 asked for weather that varies over an open world — regions, fronts and storms that
move, a wind field, temperature and humidity, more kinds of precipitation, seasons, surfaces
that change and richer skies — without breaking ADR 0045's rules (the CPU, the fixed step,
seeded draws, hashed and replicated state) and without changing any existing sample's weather
or surface hash.

## Decision

### A field evaluated, not a grid stored

The global [`Weather`] stays exactly what it was and becomes the field's base. Over it, a
[`WeatherMap`] holds volumes (gathered from entities each tick), storm cells (moving state),
a forecast (progress) and a climate (constants). `weather_at` is a pure function of those and a
point. Nothing is rasterised: a grid adds memory and a resolution without making anything the
game asks more right, and tools sample the field at whatever resolution they draw.

### The camera's sample replaces the accessors only when the field varies

Every tick the map samples the field at the camera and hands it to `Weather::set_local`, which
the accessors (`cloud_cover`, `precipitation_intensity`, `wind_speed`, `temperature`…) read.
The base fields are still what presets set, saves write and the wire carries. When the map has
no volume, storm or climate it never sets a local sample, so a scene of presets alone reads and
hashes exactly as before; the local sample is in the hash only when present.

### The ground has the weather where it lies

The camera's sample alone could not make a hill snow while the shore below it rains: the
surface grid stepped every cell with it (amended 2026-10-10, after the audit). Where the field
varies, each cell of the grid now has its own weather, sampled at the ground's height under it
(the camera's where there is no terrain) through `WeatherMap::sampler`, which works out the
base weather and the climate's clock and season once a tick so each point costs its height, the
volumes and the storms. A cell is sampled when the window takes it in and again with its band of
rows, the same sixteen-band sweep that re-reads the ground, so a tick samples a sixteenth of the
window and the ground follows the field a quarter of a second behind. A scene whose field does
not vary steps the grid with the camera's weather exactly as before, and the grid's hash is
unchanged for it. The precipitation drawn round the camera is the camera's region's kind (its
falling kind at its temperature), so walking up into a cold volume turns the rain to snow
around the player.

### Storms are the replicated state

A storm is born (from an entity, a forecast or gameplay), drifts with the field's wind at its
centre, and ages through grow, hold and decay. The server sends the storms and the humidity in
its weather message; volumes are scene content every machine already has, and the climate is
constant. Forecast draws are keyed by `[seed, "FCST", slot]`.

### Kinds by temperature, opt-in

`PrecipitationKind` gains `Auto`, `Sleet`, `Hail`, `Dust` and `Ash`; rain and snow keep their
hash and wire numbers. Only `Auto` derives the kind from the temperature, so presets that name
rain or snow behave as they did. What each kind does to the ground is one table
(`wet_and_settle`).

### Wind: zones, then motors, with fronts under a climate

The wind field's base becomes the map's wind where the map varies; zones blend over it as
before; motors add after. Gust fronts read the weather's gust stream at a delay proportional to
the distance downwind, which is the same value noise as before at the camera and a moving front
elsewhere. The GPU 3D wind texture for Full is deferred: every consumer still samples the field
per object on the CPU.

### Seasons through material parameters

A seasonal tint is a material parameter the engine sets each frame; terrain layers, materials and
foliage opt in by naming it. This needed no renderer change and composes with every other user of
the parameter table.

### Sky events in a pass of their own

Rainbows, cirrus, a horizon band and lens drops are one full-screen pass over the sky pixels and
one over the frame, fed by a world resource. They do not touch the shared frame uniform or the
cloud march, so every existing cloud screenshot is unchanged with the new section left out.
Lens drops are a camera effect a game switches off at run time (`LensDrops`, a world resource
outside every hash, save and message); the gameplay call for it is ABI 1.49's.

## Consequences

- A scene opts into each part by naming it; one that names none is unchanged.
- The seasons sample gains a cold hilltop and a squall line; its weather hash changes by design.
  The hilltop's volume first started thirty metres up, above a hill that tops out a little over
  twenty, so it never covered the ground; it now starts at eighteen. The squall first sat 1.6 km
  out to sea in the west with the run's winds blowing west, so it never came near; it is now
  born to the north-east and the storm's wind carries it across the island and off it within
  the run. Both changed the seasons parity report (2026-10-10).
- Built in 68g (2026-10-26, addendum below): the forecast's progress on the wire, particles,
  sounds and a bounce for sleet, hail, dust and ash, surfaces that change, the forecast
  timeline and the map over the viewport, and the Full tier's wind volume.

## Addendum: the lens drops from gameplay (ABI 1.49, 2026-10-11)

`weather_lens_drops_set(enabled)` and `weather_lens_drops_get()` reach `LensDrops` through the
weather bridge. They are the camera's, not the simulation's, so any machine may switch them, and
they stay outside every hash, save and message.

## Addendum: finishing Phase 53 (68g, 2026-10-26)

### The forecast is replicated as progress, and only the server acts on it

A client loads the same `*.forecast.ron` and keeps its clock, but takes no preset and spawns no
storm from it: both arrive in the weather message, which now carries the forecast's progress
(hours, entries and storms fired, cycle, slot). Acting on both would spawn every forecast storm
twice under two ids. The client walks the server's storms on by half the round trip, as it does
the weather's transitions.

### Each kind of precipitation is its own field

Sleet, hail, dust and ash are their own lattices, with the closed form unchanged: a drop's
place is still a function of its index, the seed and the tick. Hail's bounce is closed-form too
(how far a stone has fallen past what it struck is how far into its arc it is), so the same
tick still draws the same frame. Their beds are the engine synth's renders of graphs in
`content/weather/sounds`, so the sound is made in the repository and checked byte for byte.

### Surfaces that change stay on the CPU, in passes of their own

ADR 0046 holds: mud, open-sky snow, the top of the world, the lee and the deep snow are planes
of the CPU grid (and a finer deep-snow grid), advanced on the fixed step and hashed; only a
picture of them is uploaded, as two more layers of the surface image. They are off without a
`surfaces` section and are passes after the grid's own loop, so a scene without them keeps its
hash and its cost. The top of the world is a physics cast rather than the rain-occlusion map,
because the map is a render target and not in the deterministic state; the cast skips
characters and moving bodies, is made for every cell once and then for new cells and a row a
tick.

### The Full tier gets a wind volume; the CPU keeps the field

The engine samples `WindField` on a 32 × 8 × 32 lattice four metres apart round the camera once
a fixed tick (filling it without sampling where the field is one wind, and otherwise sampling the
map's part on a coarse grid of columns 32 m apart and blending it, which is 0.16 ms in the storm) and the renderer uploads
it as an `Rgba16Float` 3D texture. Grass and trees, GPU particles, precipitation, cloth and
hair read it with `textureLoad` and a blend by hand (no sampler), each through its own bind
group, at a window that is zero where there is no volume -- which is every Downlevel frame.
Nothing the simulation hashes reads it: the CPU's users still sample the field.

A world where nothing has set a wind (no `Wind` resource: no weather, no script, nothing in the
scene's environment) and that has no zones or motors is given no volume either
(`WindVolume::wanted`). The renderer draws such a world in `WindFrame::default`, the wind every
scene swayed in before there was weather, and the field does not know that wind: its lattice
would be still air, which foliage reads as a share of nothing. As first built the lattice was
fed all the same, and the grass and trees of every scene that never mentions the weather stood
still on the Full tier; the `highlands` sample's regress frame is what showed it.

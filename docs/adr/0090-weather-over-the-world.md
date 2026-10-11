# ADR 0090: The weather is the base of a field, sampled where it is needed

- **Status:** Accepted (Phase 53, in part)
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
- Not built: the Full-tier wind texture, mud tracks, snow on meshes and drifts, a ploughable
  snow heightfield, the forecast timeline and the map drawn over the viewport.

## Addendum: the lens drops from gameplay (ABI 1.49, 2026-10-11)

`weather_lens_drops_set(enabled)` and `weather_lens_drops_get()` reach `LensDrops` through the
weather bridge. They are the camera's, not the simulation's, so any machine may switch them, and
they stay outside every hash, save and message.

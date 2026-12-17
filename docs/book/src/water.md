# Water

Oceans, lakes, rivers and pools (Phase 52): bodies of water that carve the ground, carry waves,
float boats, let characters swim and are drawn with refraction, absorption, reflections and foam.

The rule the whole feature follows is the one rain follows: **gameplay's water is computed on
the CPU in closed form**. A body's surface is a function of position, time and seed, so a boat
in waves replays to the same physics hash on every machine, and a query from gameplay reads the
same water the physics floats things on. Everything the GPU adds on top (the FFT ocean's short
waves, ripples, rain rings, caustics, crest light) is visual only and never queried.

## A body of water

A body is a `*.water.ron` file placed by an entity's `water_body` section:

```ron
(
    name: Some("Sea"),
    water_body: Some((asset: "water/sea.water.ron")),
)
```

```ron
// water/sea.water.ron
(
    shape: Ocean,
    level: 0.0,
    depth: 7.0,
    waves: Some((wind_speed: 9.0, fetch: 20000.0, direction: 70.0, choppiness: 0.6, seed: 52)),
    absorption: (0.45, 0.1, 0.07),
    scattering: (0.02, 0.07, 0.08),
)
```

| Field | Meaning |
|---|---|
| `shape` | `Ocean` (everywhere, to the horizon), `Lake(shore: [(x, z), ...])` (a closed outline at `level`), `River(points: [(x, y, z), ...], width)` (a centre line whose points carry the level, falling as it goes) or `Custom(min: (x, z), max: (x, z))` (a pool or a canal) |
| `level` | The rest level of an ocean, lake or pool, metres above the entity |
| `depth` | How deep it carves the ground below its level |
| `shore` | Metres over which the carved bed rises to the shore, and the bank beyond it to the ground |
| `flow_speed` | A river's flow at its centre, m/s |
| `waves` | The waves on it (below), or none for still water |
| `ambience` | A loop played on the ambience bus near it: surf for a shore, a babble for a river |
| `absorption`, `scattering` | Per-metre absorption and scattering of red, green and blue light: the water's colour, clarity and depth |
| `shore_foam` | How deep the water is where the foam along its edge ends, metres (0.6). Narrower is broken up by noise, the more the narrower: 0.1 to 0.2 for a calm river; 0 for none. The Full tier's, as the foam is |
| `flow_map` | Flow painted over the body (below), or none |

Points are in the entity's space. The editor's Water section (select the entity) edits all of
this, with a preset library — `calm_lake`, `harbour`, `open_ocean`, `mountain_stream` — and a
wave preview; MCP has `water.create` and `water.set`. In the viewport the outline's points are
handles: press on one and drag it, and it moves over the level it stands at (a river's point
keeps its level, a pool's two corners stay its least and greatest). Each drag is one undo step.

### Painted flow

A river flows along its spline, fastest in the middle. Where that is not what the water should
do — an eddy behind a rock, a current across a bend, a lake with a drift — paint it: in the Water
section pick **Paint flow** and drag over the water. Each stroke paints the way it goes, at the
brush's flow speed, into the body's flow map; Shift (or **Erase**) wipes it back toward the
spline's flow. A stroke is one undo step.

The map lives in the body's file, only the painted cells of a grid in the body's space:

```ron
flow_map: Some((
    cell: 1.0,
    cells: [
        (at: (49, 0), flow: (-1.0, 0.5), weight: 0.95),
        (at: (50, 0), flow: (-0.9, 0.6), weight: 0.80),
    ],
)),
```

Each cell's `weight` (0 to 1) is how much of the spline's flow its painted `flow` replaces, and
the cells blend between their centres, so a stroke has soft edges. The painted flow is the
body's flow everywhere: the surface carries its ripples along it, buoyancy pushes boats with it
and swimmers drift with it, on every machine alike. The cook checks the map with the body and
packs it with it.

A body carves the terrain through a `Water` layer in the terrain's [layer stack](terrain-generation.md):
the bed at `level − depth` under the water, rising over `shore` metres to meet the ground. A
lake's carve meets its level all round its shore.

## Waves

A body's waves are a sum of Gerstner waves drawn from a JONSWAP spectrum:

| Setting | Meaning |
|---|---|
| `wind_speed` | Wind ten metres up, m/s. Zero is flat |
| `fetch` | How far the wind has blown over water, metres: a short fetch makes a chop, a long one a swell |
| `direction` | Degrees from +X towards +Z the waves travel |
| `spread` | 0 (every wave the wind's way) to 1 (spread over a half circle) |
| `choppiness` | 0 (sine waves) to 1 (sharp crests, the most before they loop) |
| `count` | How many waves, up to 32 drawn |
| `seed` | Which sea of that spectrum |
| `follow_weather` | Whether the scene's weather drives them (below) |

The CPU and the GPU evaluate the same waves from the same constants; each wave's phase at the
frame's time is reduced on the CPU in f64, so a sea hours into a session is as sharp as at its
start. `ackee_render`'s tests hold the GPU surface to the CPU's within a centimetre.

The waves hold the spectrum from half its peak frequency to four times it: the swell a boat
rides.

### The FFT ocean

Above that band the spectrum goes on: waves from a few metres down to centimetres, centimetres
high, that give an ocean its texture, its glitter and its foam. On the **Full** tier an ocean
draws them by Tessendorf's method on the GPU, in three tiles (cascades) of 128 × 128 points.
The first tile is twelve of the band's longest waves across and each next one 4.7 times
smaller; each tile holds its own band of wavenumbers, so no wave is counted twice. The
spectrum's starting amplitudes are drawn on the CPU from the body's seed. Each frame the GPU
moves them to the frame's time, transforms them, and writes each tile's displacement, slopes
and folding, which the surface samples, the tiles repeating without a seam:

- near the camera (60 m), where the mesh is fine enough, the longest tile lifts and shifts the
  surface;
- every tile bends the normal, each fading out between twenty and forty of its tiles away,
  before its waves are finer than a pixel;
- their folding adds to the swell's, so foam gathers on the short crests too.

The FFT ocean follows the weather as the swell does: it scales by the same factor. It is visual
only. No query, no buoyancy and no report reads it, and the drawn surface stands off the
queried one by no more than the tail's height (about 14 cm significant height in a 12 m/s
wind). The first ocean with waves in a scene wears it; lakes, rivers and pools keep three bands
of fixed short ripples, which a river carries along its flow. **Downlevel** draws the Gerstner
surface alone.

### Waves that follow the weather

With `follow_weather: true` the waves' heights scale with the square of the weather's steady
wind over `wind_speed` — a fully developed sea's height goes as the wind's square — from flat in
a calm to four times as high in a gale. The waves keep their lengths, directions and phases, so
a rising wind swells the sea where it is rather than making a new one, and the physics, the
queries and the screen see the same swell. Rain draws rings on every body while it falls, and
snow does not settle on water: ground under a body stays soaked and bare, and the swash wets the
shore a little above the waterline, as high as the waves reach.

## Floating and swimming

A dynamic body with a `buoyancy` section floats:

```ron
rigid_body: Some((mass: Some(300.0))),
collider: Some((shape: Cuboid(half_extents: (1.2, 0.35, 0.6)))),
buoyancy: Some((density: 1000.0, linear_drag: 0.8, angular_drag: 0.8)),
```

It floats on four pontoons at the corners of its collider's box, each displacing a share of the
box's volume in proportion to how far under it is, dragged by the water moving past it and
carried by a river's flow. The forces are applied inside the physics step from the CPU surface,
so a networked boat predicts and rewinds like anything else.

A character with a `swimmer` section swims in water deeper than its `depth`: its fall is set
aside for a rise to `float_depth` under the surface, its moves slowed to `speed` of a walk and
carried by the flow. It walks out where the water is shallow again.

## From gameplay

ABI 1.35 (both SDKs):

| Rust | C++ | What |
|---|---|---|
| `water_height_at(at)` | `water_height_at(at)` | The surface over a point, waves included, or none where there is no water |
| `water_depth_at(at)` | `water_depth_at(at)` | How deep the water is there: the surface above the ground under it |
| `water_flow_at(at)` | `water_flow_at(at)` | The water's velocity at the surface: its flow and the waves' orbit |
| `set_buoyancy(entity, density, linear_drag, angular_drag)` | `set_buoyancy(...)` | Changes a floating body's buoyancy |
| `in_water(entity)` | `in_water(entity)` | A swimmer swimming, a floating body touching the water, or anything else with its origin under the surface |

## Drawing it

The surface is a mesh at rest — a polar grid around the camera to 20 km for an ocean, a grid
over a lake's outline or a pool, a strip along a river — that the vertex stage lifts by the
waves. On the **Full** tier the water pass refracts a copy of the lit scene through the surface,
dims what it sees through by Beer–Lambert absorption over the water it crosses and fills it in
with what the water scatters, lights the ground under the water with caustics, reflects the
surroundings by Fresnel, lets the sun shine through high crests, adds foam where crests fold and
along the shore, and lays the FFT ocean's short waves over an ocean, and three bands of ripples
over a lake, a pool or a river (carried along a river's flow).
Around the camera (64 m) on Full, a ripple field run on the GPU carries the wakes of floating
bodies and swimmers: the surface rises and falls with it and foams where it stands tall. It is
visual only, like the ripples over the waves.

On **Downlevel** the water is blended over the scene, as opaque as its depth makes it, with the
same reflections, glint and foam.

Under the surface the frame is fogged by the water exactly where the near plane is under it, so
a camera half in shows a clean waterline, and light shafts brighten toward the sun. The project's
`underwater` audio snapshot, if it has one, blends in as the listener goes under.

A scene whose navigation has a `water` area type gets it painted under every body, from the bed
up to half a metre under the surface: wading depth stays ground.

## What is not here yet

- The FFT ocean on lakes and rivers, and on more than one ocean a scene: they keep the fixed
  ripple bands.
- Mipmapped FFT tiles: the tiles fade out with distance instead.
- Points added to or taken from the outline in the viewport: the inspector adds and removes
  them, and the viewport moves them.
- Physics sensor events on entering and leaving water: `in_water` answers the question instead.

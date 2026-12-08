# Weather over the world

The [weather](weather.md) is one state that eases between presets: right for a level, too
small for an open world. Phase 53 makes that state the **base of a field over the world** and
lays over it the things that make one place's weather differ from another's. Every one of them
is optional, so a scene with presets alone has the weather, and the weather hash, it always had.

## The field

`weather_at(position)` answers for any point: the global weather, then the climate, the
volumes and the storms there. The weather the engine itself reads — the sky, the rain falling
round the camera, the wind every groom and grass blade feels, the ambience — is the field at
the camera; the ground is the exception, and each cell of the surface grid has the field's
weather where it lies (below). Gameplay, AI and audio can ask anywhere:

| Rust | C++ |
|---|---|
| `ctx.weather_at(at)` → `Option<WeatherSample>` | `weather_at(at)` → `std::optional<WeatherSample>` |

A sample holds the cloud cover and type (stratus, cumulus, cumulonimbus), how hard it falls and
what falls (rain, snow, sleet, hail, dust or ash), the temperature, the humidity, the wind, the
fog and the lightning rate, and how far one can see (Koschmieder's 3.912 over the fog's
extinction).

## Volumes

A `weather_volume` section makes the weather different inside a box or a sphere:

```ron
(
    name: Some("Hilltop"),
    transform: (translation: (0.0, 78.0, 0.0)),
    weather_volume: Some((
        shape: Box(half_extents: (2400.0, 60.0, 2400.0)),
        falloff: 2.0,
        priority: 1,
        weather: (temperature: Some(-3.0), kind: Some(Auto)),
    )),
)
```

Each field it names overrides the weather inside, fading to nothing over `falloff` metres
outside; the fields it leaves out are the weather outside. Higher priorities are laid over lower
ones. A desert that stays dry is a volume with `precipitation: Some(0.0)`; a summit that snows is
the one above, which in the seasons sample is everything eighteen metres up and more: the hill
in the island's middle gathers snow while the beach under the camera is rained on.

A volume can be felt by some and not others: `affects` is a
[gameplay tag](gameplay-frameworks.md#gameplay-tags) query. `affects: "Faction.Undead"` is a
grave chill only the undead feel; `affects: "!Status.Sheltered"` is felt by everyone but the
sheltered. `weather_for(world, entity)` answers with the volumes an entity's tags match, where
it stands. A place has no tags, so `weather_at`, the camera's weather, the ground and the wind
leave out a volume that asks for a tag and keep one that only excludes. From gameplay it is
`ctx.weather_for(entity)` (`Option<WeatherSample>`; C++ `std::optional<WeatherSample>`, ABI
1.51), and the pure node **Weather For** under Weather|Map, with `weather_at`'s outputs.

## Storms

A `storm_cell` section, or a storm a forecast or gameplay spawns, is a moving disc of cloud,
rain, wind, lightning and a chill, strongest at its heart. It drifts with the wind where it is,
builds over `grow` seconds, holds for `hold` and dies away over `decay`. A storm can be seen
coming, and passes. The server sends its clients the storms (never a grid), so a client joining
mid-storm is under it on its first message.

```rust
let id = ctx.spawn_storm(Vec3::new(-2000.0, 0.0, 0.0), StormCell { radius: 900.0, ..Default::default() });
for storm in ctx.storms() { /* where it is, how built */ }
```

## Forecasts

A `*.forecast.ron`, named by the weather section's `forecast` or set from gameplay with
`set_forecast`, sequences the weather over days: presets at given days and hours, storms where and
when it says, and a seeded draw every so many hours of a preset by its odds (with per-season
odds) and of a storm upwind. `repeat_days` plays the written part again.

```ron
(
    entries: [(hour: 6.0, preset: "clear"), (day: 1, hour: 14.0, preset: "storm")],
    storms: [(hour: 15.0, at: (-2000.0, 0.0), cell: (radius: 800.0))],
    random: Some((every_hours: 6.0, presets: [("clear", 3.0), ("overcast", 1.0)], storm_chance: 0.2)),
)
```

## Climate and what falls

With `climate` in the weather section the temperature follows the clock (warmest at three in
the afternoon), the season and the height (`lapse_rate` degrees a kilometre), and the humidity
follows the rain. A preset or volume whose precipitation kind is `Auto` falls as rain above 2 °C,
sleet to 0 °C and snow below; a storm tower raining hard above freezing hails. Sleet wets and
settles a little; hail settles and melts; dust and ash settle nothing and the fog says how far
one sees.

Each kind falls as itself on both tiers: sleet in short icy streaks, hail as stones that bounce
off what they hit, dust and ash as motes and flakes the wind carries. Each has an ambience bed
of its own (`AmbienceLayer::Sleet`, `Hail`, `Dust`, `Ash`); `AmbienceLoops::with_weather_beds`
points them at the engine's, which are made with the engine's synth from the graphs in
`content/weather/sounds` and are free to ship.

## The wind field

The wind is the field's wind at each point, then the scene's wind zones, then **motors**
(`wind_motor`): directional like a fan, omni like a blast, or a vortex round the entity's up
axis with a pull towards it. Under a climate, gusts travel downwind as fronts at the wind's
speed instead of gusting everywhere at once. A scene without any of these has exactly the wind
it had.

On the Full tier the field is also baked, once a tick, into a **wind volume** round the camera
(128 m across, 32 m tall, four metres a cell), which grass and trees, GPU particles,
precipitation, cloth and hair read where each of them is: grass bends round a vortex, smoke
turns in a gust front after it has left the chimney, and rain leans in the draught of a fan. The
Downlevel tier keeps one wind per object. Gameplay and the CPU simulations still sample the
field itself (`wind::wind_at`).

## Seasons

A `seasons` section turns the year: the season comes from the date and the latitude (or is
pinned), and each of its `tints` sets a material parameter to the season's colour, blended
between seasons. Terrain layers (`albedo_parameter`), materials (`base_color_parameter`) and
foliage layers (`tint_parameter`) that name it follow. Named particle emitters' rates follow the
season too (falling leaves in autumn), and a climate's `season_range` moves the snow line.

## Surfaces

Where the field varies, every two-metre cell of the [surface grid](weather.md) has its own
weather: the field sampled at the ground's height under the cell (at the camera's height where
there is no terrain), with the bolt's pulse of rain everywhere. So a cold volume over a hill
settles snow on the hill and not on the shore below, and a storm wets the ground it crosses and
not the ground it has not reached. A cell's weather is sampled when the window takes it in and
again with its band of rows, sixteen ticks round, so it follows the field a quarter of a second
behind. A scene whose weather is the same everywhere steps the grid with the camera's weather,
exactly as before.

Under a climate, puddles fill from the rain to the edge of their hollow and evaporate with the
warmth, the wind and the sun, rather than following the wetness.

A `surfaces` section in the weather section turns on surfaces that change:

```ron
surfaces: Some((
    mud: true,                  // ruts in wet ground; rain smooths them, drying does not
    mud_smoothing_seconds: 120.0,
    mesh_snow: true,            // snow on the up-facing faces of the topmost static surface
    drifts: true,               // snow carried into the lee of walls by the wind
    drift_reach: 6.0,           // how far downwind, in heights of the wall
    deep_snow: Some((max_depth: 1.5, packed: 0.15, berm: 0.5, resistance: 0.6)),
)),
```

Footprints and wheels leave ruts in wet ground. Snow lies on roofs, wall tops and crates as it
does on the open ground, while the floor under a roof stays dry. Snow drifts deeper in the lee
of walls and thinner in front of them. Deep snow is a heightfield round the camera: characters
and bodies plough a trench with a berm beside it, the terrain is raised by what lies there, the
trench is kept in a save, and `SurfaceGrid::deep_snow_resistance_at` says how hard the snow
holds back whatever wades through it. A scene without the section has the surface state it had.

Gameplay asks the grid at a point (ABI 1.51): `ctx.deep_snow_resistance(position)` (0 to 1),
`ctx.deep_snow_at(position)` (the depth in metres) and `ctx.mud_at(position)`, with the same
names in C++ and the pure nodes **Deep Snow Resistance**, **Deep Snow At** and **Mud At** under
Weather|Surfaces. A character controller that should wade scales its speed by the resistance.

`tracks` in the weather section is a tag query for who presses footprints into snow:
`tracks: "!Trait.Weightless"` keeps a ghost's feet off it. Left out, every character and resting
body does.

## The sky

`sky_events` in the weather section adds rainbows (40.6–42.3° from the point opposite the sun,
with a fainter reversed secondary, where it rains with the sun low behind the viewer), a high
cirrus layer, a band of distant cloud along the horizon, rain drops on the camera's lens, and
thunder chosen by distance and the bolt's seed from near and far lists. The lens drops are a
camera effect a game can switch off at run time, for an options menu or a cutscene:
`weather_map::set_lens_drops(world, false)` in the engine, `ctx.set_lens_drops(false)` from
gameplay. Where the field sets a
cloud type the deck follows it: stratus a low smooth third, cumulonimbus towering to
`cumulonimbus_top`.

## Tools

The inspector edits volumes (with a picture of their reach), storm cells (with their life as a
curve) and motors, and the viewport draws them. **Show > Weather Map** paints the field over the
ground round the camera's focus -- what falls where and how hard -- with every volume, every
storm cell, the track each storm will drift along and its leading front. When the scene has a
forecast, Scene Settings has a **Forecast** card: the presets and storms of the hours ahead as a
timeline, which scrubs. Scrubbing puts the viewport's weather where the forecast would have it
at that hour without changing the scene, and *Back to now* puts it back. MCP has `weather.map`
(the field sampled over a square), `weather.volume` and `weather.storm`.

## From gameplay (ABI 1.36)

`weather_at`, `spawn_storm`, `storms`, `set_forecast` and `season` in both SDKs, and the
`ACKEE_PRECIPITATION_*` kinds sleet, hail, dust and ash beside rain and snow.

The drops on the camera's lens are switched with `set_lens_drops` and read with `lens_drops`
(ABI 1.49). They are the camera's, not the simulation's, so any machine may switch them.

ABI 1.51 added `deep_snow_resistance`, `deep_snow_at`, `mud_at` and `weather_for` (see
above); `has_weather_surfaces()` says whether the host has them.

## What is not here yet

- Clouds and swaying materials read the frame's one wind, not the wind volume.
- What falls round the camera is the camera's own region's kind.
- Volumes and storm cells are placed with the ordinary move gizmo, not handles of their own.
- Characters are not slowed by deep snow on their own; gameplay reads the resistance.

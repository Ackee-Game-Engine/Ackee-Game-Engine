# Weather over the world

The [weather](weather.md) is one state that eases between presets: right for a level, too
small for an open world. Phase 53 makes that state the **base of a field over the world** and
lays over it the things that make one place's weather differ from another's. Every one of them
is optional, so a scene with presets alone has the weather, and the weather hash, it always had.

## The field

`weather_at(position)` answers for any point: the global weather, then the climate, the
volumes and the storms there. The weather the engine itself reads — the sky, the rain, the
wind every groom and grass blade feels, the surfaces, the ambience — is the field at the
camera. Gameplay, AI and audio can ask anywhere:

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
    transform: (translation: (0.0, 90.0, 0.0)),
    weather_volume: Some((
        shape: Box(half_extents: (2400.0, 60.0, 2400.0)),
        falloff: 8.0,
        priority: 1,
        weather: (temperature: Some(-3.0), kind: Some(Auto)),
    )),
)
```

Each field it names overrides the weather inside, fading to nothing over `falloff` metres
outside; the fields it leaves out are the weather outside. Higher priorities are laid over lower
ones. A desert that stays dry is a volume with `precipitation: Some(0.0)`; a summit that snows is
the one above.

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

## The wind field

The wind is the field's wind at each point, then the scene's wind zones, then **motors**
(`wind_motor`): directional like a fan, omni like a blast, or a vortex round the entity's up
axis with a pull towards it. Under a climate, gusts travel downwind as fronts at the wind's
speed instead of gusting everywhere at once. A scene without any of these has exactly the wind
it had.

## Seasons

A `seasons` section turns the year: the season comes from the date and the latitude (or is
pinned), and each of its `tints` sets a material parameter to the season's colour, blended
between seasons. Terrain layers (`albedo_parameter`), materials (`base_color_parameter`) and
foliage layers (`tint_parameter`) that name it follow. Named particle emitters' rates follow the
season too (falling leaves in autumn), and a climate's `season_range` moves the snow line.

## Surfaces

Under a climate, puddles fill from the rain to the edge of their hollow and evaporate with the
warmth, the wind and the sun, rather than following the wetness.

## The sky

`sky_events` in the weather section adds rainbows (40.6–42.3° from the point opposite the sun,
with a fainter reversed secondary, where it rains with the sun low behind the viewer), a high
cirrus layer, a band of distant cloud along the horizon, rain drops on the camera's lens, and
thunder chosen by distance and the bolt's seed from near and far lists. Where the field sets a
cloud type the deck follows it: stratus a low smooth third, cumulonimbus towering to
`cumulonimbus_top`.

## Tools

The inspector edits volumes (with a picture of their reach), storm cells (with their life as a
curve) and motors, and the viewport draws them. MCP has `weather.map` (the field sampled over a
square), `weather.volume` and `weather.storm`.

## From gameplay (ABI 1.36)

`weather_at`, `spawn_storm`, `storms`, `set_forecast` and `season` in both SDKs, and the
`ACKEE_PRECIPITATION_*` kinds sleet, hail, dust and ash beside rain and snow.

## What is not here yet

- The wind is sampled on the CPU per object on both tiers; the camera-centred 3D wind texture
  for the Full tier is not built.
- Mud tracks, snow settling on meshes, drifts in the lee of walls and a ploughable deep-snow
  heightfield.
- A forecast timeline that scrubs in the editor, and the weather map drawn over the viewport.

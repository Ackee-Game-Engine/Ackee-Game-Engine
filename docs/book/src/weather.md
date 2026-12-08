# Weather and time of day

A scene with a `weather` section has a clock, a sky that moves with it, wind that everything soft
in the frame feels, rain or snow in the air and on the ground, and storms. It is **one state**: ten
numbers that move, a clock, and a place. Everything else — the sun's angle, the fog, the exposure,
the grass, a cape, the wet on the pavement, the friction under a rolling barrel, two ambience beds
— reads that one state rather than keeping a copy.

It is also deterministic and replicated. Two runs of the same scene strike the same lightning at
the same ticks in the same places, a save writes the storm down mid-transition and loads it still
arriving, and in a networked game the server owns it and every client converges within a second.

A scene **without** a `weather` section is unchanged by all of this: no clock, no grid, no passes,
and a report that compares byte for byte with one written before any of it existed.

[Rendering](rendering.md#precipitation) is where the drops, the surface-state texture and the
shading are described; [Terrain](terrain.md#surface-state) is where the sky-exposure map and the
surface grid are. This chapter is the authoring and the gameplay side; regions, storms that travel,
forecasts, climates and seasons are in [Weather over the world](weather-map.md).

## The `weather` section

It goes in the scene's `environment`:

```ron
environment: (
    seed: 21,                       // the gusts and the bolts are drawn from this
    weather: Some((
        // The clock and the place.
        time_of_day: 6.0,           // local solar hours, 0 to 24
        day_length: 24.0,           // real seconds a game day takes; 0 freezes the clock
        advance_time: true,
        latitude: 18.0,             // degrees north; negative is south
        date: 172,                  // day of the year, 1 to 366 (80 is the March equinox)

        // The ten fields that move.
        cloud_cover: 0.05,
        precipitation: (kind: Rain, intensity: 0.0),
        wetness: 0.0,
        snow_cover: 0.0,
        fog_density: 0.0,
        wind: (direction: 215.0, speed: 3.0, gustiness: 0.15),
        storm: (lightning_rate: 0.0),
        temperature: 18.0,

        // The storm's look and sound, which are scene settings rather than preset targets.
        cloud_base: 900.0,          // metres a bolt comes down from
        bolt_frames: 6,             // fixed ticks a bolt's mesh is drawn for
        flash_frames: 3,            // fixed ticks the flash lasts; 0 is a bolt with no flash
        thunder: Some("sounds/thunder.wav"),

        // A preset applied at load.
        preset: Some("clear"),
    )),
),
```

Everything in it has a default, and the defaults are **noon on the March equinox at 45° north,
clear, still and frozen** — a sky that looks like the static one a scene had before there was
weather, so adding the section and changing nothing else changes nothing else.

| Field | Default | |
| --- | --- | --- |
| `time_of_day` | 12.0 | Local solar hours. There are no time zones: noon is when the sun is highest. |
| `day_length` | 0.0 | Real seconds a game day takes. Zero freezes the clock, which is what a scene lit for one hour wants. |
| `advance_time` | false | Off with a day length set is a clock that is paused rather than one that was never wound. |
| `latitude` | 45.0 | Decides how high the sun climbs and how long the day is. |
| `date` | 80 | The March equinox in the engine's model. |
| `cloud_cover` | 0.0 | 0 to 1. |
| `precipitation` | `(kind: Rain, intensity: 0.0)` | The kind is a switch, the intensity is a dial. |
| `wetness` | 0.0 | A scene can start in the puddles an hour of rain left. |
| `snow_cover` | 0.0 | |
| `fog_density` | 0.0 | Added over whatever the `fog` section, the volumes and the preset's look already say. See [Fog](#fog). |
| `wind` | `(direction: 0, speed: 0, gustiness: 0)` | A bearing clockwise from north of where it blows *towards*; metres a second; how much the gusts add on top, at most. |
| `storm.lightning_rate` | 0.0 | Strikes a minute, around the camera. |
| `temperature` | 15.0 | °C. Snow settles below zero and melts above it. |
| `cloud_base` | 1500.0 | |
| `bolt_frames` | 3 | |
| `flash_frames` | 2 | |
| `thunder` | none | A silent storm. |
| `preset` | none | |
| `climate`, `forecast`, `seasons`, `sky_events`, `surfaces`, `tracks` | none | Weather that varies over the world and the year: see [Weather over the world](weather-map.md). |

## Presets

A `*.weather.ron` is a named weather: where the fields should go, how long that should take, and
what the frame should look like while it holds.

```ron
// content/weather/storm.weather.ron
(
    transition: 90.0,                       // seconds, when the caller has no opinion
    cloud_cover: Some(1.0),
    precipitation: Some((kind: Rain, intensity: 0.9)),
    wetness: Some(1.0),
    fog_density: Some(0.02),
    wind: Some((direction: 215.0, speed: 22.0, gustiness: 0.85)),
    storm: Some((lightning_rate: 6.0)),
    temperature: Some(11.0),
    profile: (
        sky_intensity: Some(0.3),
        exposure: Some(0.7),
        bloom_intensity: Some(0.5),
        fog: Some((density: 0.005, height: 12.0, falloff: 0.12, albedo: (0.42, 0.45, 0.5), anisotropy: 0.45)),
    ),
)
```

**Every target is optional, and a missing one is a silence.** A `fog` preset that says nothing
about the wind leaves the wind alone. That also means a preset that turns things *off* has to say
so: `clear` sets its exposure and its fog explicitly, because a scene clearing after a storm has
to be told to stop being dark.

**`profile` is a [render profile](rendering.md#volumes-and-profiles)** — the same override type a
`*.volume.ron` carries — blended in **after** the scene's and the camera's volumes, by how far the
transition has come. So a preset is a volume that follows the weather instead of the camera, and
the exposure darkens as the storm arrives rather than when it is named. Setting an `exposure`
override turns a physical camera's metering off for as long as it holds.

The engine ships six in `content/weather`: `clear`, `overcast`, `drizzle`, `storm`, `blizzard`,
`fog`.

**How a name is found.** A bare name (`storm`) is looked for in `content/weather` beside the asset
directory, then in `content/weather` in each directory above it — so a sample inside the repository
finds the engine's presets and a project copied out of it finds only its own. A name with a `/` or
the `.weather.ron` suffix is a path relative to the asset directory, taken literally.

> **Shipping.** The cook packs the asset directory only, and the search above goes *outside* it.
> A game that ships presets needs a `content/weather` of its own **inside** its assets.

## Fog

The fog a frame is drawn with is built in layers, and the weather's `fog_density` is the last of
them: the scene's `fog` section, then the render volumes around the camera, then the preset's
`profile.fog`, and then the weather's `fog_density` **added** to the density that came out. Only
gameplay's graphics overrides come after it. So gameplay raising `fog_density` with `set_weather`,
`scene.weather_set` over MCP, or the slider in the editor thickens whatever fog is already there —
the scene's haze, an interior volume's smoke, a storm's look — rather than replacing it, and on
both tiers: the froxels on Full, the analytic height fog on Downlevel.

It is a density and nothing else. The height, falloff, colour and anisotropy are the fog's it
is added to: the scene's `fog` section, or that section's defaults (`height: 0.0`,
`falloff: 0.1`, white, `anisotropy: 0.3`) where the scene has none, or a preset's `fog` once
its look has taken over. The defaults hang the fog from `y = 0`, so a scene whose ground is
well above that and wants weather fog should give it a `fog` section, even one with a density
of zero, to say how high the fog sits.

The field and the look do different jobs, and a preset uses both. A look's `fog` replaces the
fog whole and switches half-way through the transition, like every setting a volume blends as
one; the field **eases** from where it was, so a fog bank rolling in thickens the whole way
rather than jumping at the half-way mark. The engine's presets therefore carry their shape and
colour, and at most a little haze, in the look, and put the density that should roll in in
`fog_density`: `storm` above draws `0.005 + 0.02`. A `fog_density` of zero adds nothing, and
the frame is the one the scene drew before the field was read.

## The clock, the sun and the moon

`day_length` is real seconds per game day, so 24 is a whole day in twenty-four seconds — sixty
times — and 1440 is a minute per game hour. The clock rolls the date over at midnight.

Put `sun: true` on the directional light the clock should own, and `moon: true` on a second one if
the scene has a moon:

```ron
(
    name: Some("Sun"),
    directional_light: Some((color: (1.0, 0.95, 0.85), intensity: 1.2, sun: true)),
),
(
    name: Some("Moon"),
    directional_light: Some((color: (0.6, 0.7, 1.0), intensity: 0.05, shadows: false, moon: true)),
),
```

The weather rewrites those lights' **rotations** every frame and nothing else: what the sun *is* —
its colour, its brightness — stays the scene's, and where it is belongs to the clock. Below the
horizon the renderer fades a `sun` or `moon` light out over the last four degrees, because a
directional light is a direction and nothing else, and one pointing up is not "the sun has set" but
"the sun is shining from under the floor".

A sun is expected to be a root entity. One parented to something else is turned in its parent's
space, which is almost certainly not what was meant.

**A night lit by the moon.** A scene that never has day -- a wood held at midnight -- can leave the
`sun` out and give the `moon` light `shadows: true`. With no sun, the first light with shadows is
the main light, so the moon takes the cascades, shades as the key light and lights the clouds; the
sky still knows it is the moon, and draws the night around it: the stars out, the moon's own disc
(its `moon_angular_diameter`) and its scattering, rather than a day lit from the moon's direction.
Its brightness is the light's own `intensity`, which a game can turn with the moon's phase:

```ron
(
    name: Some("Moon"),
    directional_light: Some((color: (0.72, 0.80, 1.0), intensity: 0.6, shadows: true, moon: true)),
),
```

**The model** is the textbook declination and hour angle, and its simplifications are deliberate:
the orbit is a circle, there is no equation of time (solar noon is 12:00 every day), there are no
time zones and no longitude, and the March equinox is pinned to noon on day 80 — which makes the
solar elevation there exactly 90° minus the latitude, a number you can rely on when placing a
level. The error against an almanac is well under a degree, which is smaller than the sun is wide.

The moon is cruder and says so: opposite the sun, at the sun's declination negated, walked
backwards by the synodic lag over 29.53 days, so it rises about fifty minutes later each night and
its angle to the sun implies the right phase. It is a plausible moon in a plausible place, not an
ephemeris.

## Wind

The weather's wind is one vector, written into `simulation::Wind` every fixed tick, over which
[volumes, storms and motors](weather-map.md#the-wind-field) lay their own. Everything soft reads it: foliage, hair, cloth, particles with a `wind` factor, and materials with
`sway`. See [Hair and cloth](hair-and-cloth.md), [Particles](particles.md) and the
[rendering chapter](rendering.md#swaying-in-the-wind).

A bearing rather than a vector, because that is how wind is talked about and because an angle is
one number to move smoothly where a vector is three that have to stay normalized while they move.
`direction` is degrees clockwise from north of where the wind blows *towards*; north is −Z and east
is +X.

`gustiness` is how much of the speed a gust adds on top, at most: 0 is a steady wind and 1 doubles
it at the peak. The gust is value noise redrawn every half second and eased between draws, seeded
by the scene's seed and the tick, so it repeats.

A material with `sway: true` leans along the wind, further the higher a vertex is above its
entity's own origin — flags, banners, bunting, a sapling. A mesh meant to sway is one whose origin
sits where it is anchored. Skinned and morphing meshes do not sway: a cloak is already being moved
by cloth and a skeleton.

### Wind zones

A world is not one wind. A `wind_zone` section puts local wind on an entity — a fan, a vent, an
alley, the lee of a wall:

```ron
(
    name: Some("Lee"),
    transform: (translation: (-2.6, 8.0, 162.0)),
    wind_zone: Some((
        shape: Box,             // or Sphere
        size: (3.2, 2.4, 2.4),  // half-extents, metres, local
        radius: 5.0,            // a Sphere's; a Box ignores it
        wind: (0.0, 0.0, 0.0),  // metres a second, in the entity's own frame
        falloff: 2.0,           // metres of blend at the edge
        additive: false,        // replaces the weather's wind here
    )),
),
```

The wind and the extents are in the entity's **local** frame, so a vent that blows along its own −Z
goes on doing that however the level is laid out, and moving the fan moves its draught. An entity's
scale scales its zone.

**Replacing or additive.** A vent in a gale *adds*; the shelter of a barn *replaces*. Where two
replacing zones overlap the strongest weight wins rather than the two summing — two shelters are
still one shelter. Every additive zone then adds its own on top.

A zone's weight is 1 well inside it and falls to 0 across `falloff` metres of its edge. Zero is a
hard edge, which nothing outdoors wants.

Grooms, garments and particle emitters sample the field at their own position, so a character
walking into the lee behind a hut has her hair and her skirt drop while she is in it. On Downlevel
that is **once each**, and an emitter's wind is read when a particle is born and carried as a
constant; on Full they also read the [wind volume](weather-map.md#the-wind-field) round the camera,
so a particle answers the wind where it now is.

## Precipitation

`precipitation: (kind: Rain, intensity: 0..1)`, where the kind is `Rain`, `Snow`, `Sleet`, `Hail`,
`Dust`, `Ash`, or `Auto` for what the temperature makes of it (see
[What falls](weather-map.md#climate-and-what-falls)). The kind is a switch, not a dial — there is
nothing between rain and snow to walk through, and half of each is neither — so it snaps while the
intensity transitions.

What it costs, at 1080p on an RTX 4070: about **0.1 ms** for 100,000 drops, everything included.
Zero intensity is the feature switched off entirely — no occlusion map, no compute pass, no draw —
and the frame is byte for byte the one the same scene drew before precipitation existed.

A drop is drawn as a streak along its own velocity, and since 21h the streak is *bounded*: never
longer than a third of a metre or forty pixels, fading out over the far half of its box, and
fainter the faster it is going. Before that, a settled storm at twenty-two metres a second drew
streaks long enough to close over the frame as a grey sheet.

Drops do not fall under a roof. A top-down **rain occlusion map** of the static geometry around the
camera (64 m, redrawn every eight frames) gives the height of the topmost static surface under any
point, which is the ground *and* the roof in one fetch; the terrain is in it too. Anything that
moves is handled by the scene depth instead, which only covers what the camera can see — so a door
that opens lets the rain in on the map's next render, within eight frames.

The `RainOcclusion` debug view draws the map, north up and east right.

## Clouds

`cloud_cover` is a number the presets walk between, and what turns it into a sky is a
`volumetric_clouds` section in the scene's `environment`:

```ron
environment: (
    volumetric_clouds: Some((bottom: 1500.0, top: 4000.0, density: 0.012)),
    weather: Some((time_of_day: 7.0, day_length: 60.0, preset: Some("clear"))),
),
```

That section says what the deck is *made of* — how high it is, how dense, how fine its billows,
how much of the weather's wind carries it and whether it throws a shadow — and the weather says
how many clouds there are today. So a `storm` preset rolling in raises the coverage, and the
same deck thickens, darkens, closes over the sun and puts its shadow across the valley without
anything here changing. `cloud_cover` at zero is no cloud at all and the frame the scene drew
before there were any, byte for byte.

It needs a [`sky_atmosphere`](rendering.md#a-computed-one) in the scene: the deck hangs in the
atmosphere and takes the light on it from the sky-view table, so a cube-map sky draws no clouds
whatever the weather says.

Three things follow from the deck by themselves:

- **The sun goes behind it.** The disc is added to the sky and the deck composited over it, so
  an overcast noon has no sun in the sky and no sun on the ground.
- **The ground goes into shadow.** A 512² map over four kilometres around the camera dims the
  sun in the shading, the terrain, the lit particles *and* the fog's froxels — so a shaft of
  light under a cloud is a shaft of light under a cloud. `DebugView::CloudShadow` draws it.
- **The light in the scene follows.** The sky-view table marches a cheap term of the deck, and
  the table's mips are the ambient light and the rough reflections, so an overcast scene goes
  flat and grey without anything being told to.

And one more, which is why a storm has a sky worth watching: a **lightning flash lights the deck
from inside**, as a point of light in the march rather than as another directional term, so the
bolt is preceded and followed by the cloud it came out of lighting up.

At 1080p on an RTX 4070 the deck costs about **1.5 ms** in all. The tiers draw it differently and
the table at the end of this chapter says how; [Rendering](rendering.md#clouds) has the
arithmetic.

## Wet surfaces, puddles, snow and tracks

Rain does not stop at the drops. The **surface state** is the live wetness, snow depth and track
depression of the ground around the camera, decided on the CPU one fixed tick at a time and read by
the forward and terrain shaders as one picture. [Terrain](terrain.md#surface-state) has the grid,
its rates and the queries; [Rendering](rendering.md#surface-state) has the shading. What a game
author has to do is two things.

**Cook a sky-exposure map.** `ackee cook` bakes `<terrain>.expo` for every terrain the startup
scene places: how much sky each square metre can see (so rain never wets the barn floor and snow
never settles there), and where water would stand. It is cached by content hash, written into the
pack *and* beside the manifest so loose and packaged runs read the same bytes, and a terrain
without one is simply out in the open everywhere — nothing fails, the barn floor just gets wet.

```console
ackee cook my_game
```

**Say which materials the weather touches.** Every `Lit` material takes the weather by default,
because most of a scene is outdoors:

```ron
// An interior floor the exposure cook could not see over.
(base_color: (0.5, 0.48, 0.45, 1.0), weather: false),

// Polished stone: it goes glossy in the rain without going darker.
(base_color: (0.6, 0.6, 0.62, 1.0), porosity: 0.0),
```

- `weather: false` — this surface is never wet, never puddled and never snowy. Interiors, props in
  a cellar. Every template but `Lit` behaves this way whatever it says: skin, an eye, teeth and
  hair are shaded as what they are and not as a wet pavement.
- `porosity` (0 to 1, half by default) — how much darker the surface goes when wet. Half is stone,
  brick, concrete, soil and cloth; zero is glass, polished stone and painted metal, which take the
  gloss without the darkening because the water has nowhere to go.

**Tracks** are pressed automatically: a grounded character controller presses at its capsule
radius, and a dynamic body that has come to rest presses at its footprint radius and a depth from
its mass. A track is a depression *in snow*, so nothing at all is written on bare ground. Anything
else that should leave a mark — a dragged crate, a landing ship — calls `SurfaceGrid::stamp_track`.

**Friction** follows the wet: a terrain tile's grip is its dry friction times `1 − 0.5 × wetness`,
and `Physics::set_friction(entity, friction)` sets an entity's own colliders (see
[Physics](physics.md)). It reaches physics through the collider's material and never through tile
data, which is what keeps a terrain's hash — and so a networked game's join handshake — stable
through a storm.

The `Wetness` and `SkyExposure` debug views draw the grid and the cook's answer.

## Storms and lightning

Set `storm.lightning_rate` (strikes a minute) and the weather schedules bolts around the camera
from its seeded stream. The `storm` preset ties the cloud, the rain, the wind and the rate
together.

A strike is a **tick, a position and a seed**. Everything else grows out of the seed: a forked
random-walk channel from `cloud_base` down to where it lands, drawn as an emissive tube for
`bolt_frames` ticks, and a flash for `flash_frames` ticks in which the `sun`-flagged light is
slewed towards the bolt, brightened and turned blue-white, the sky is brightened with it, and
the [cloud deck is lit from inside](#clouds) at the point the bolt came out of. What the sun was
is put back bit for bit on the first frame after.

The bolt's own material is `Unlit` with `cast_shadows: false`. It used to be `Transparent`,
because that was the one template the renderer left out of the shadow cascades and a light
source casting a kilometre-long black line across the terrain is worse than any blending cost;
since 21h a material can say so directly, which puts the bolt back in the depth buffer where it
belongs.

Each strike also leaves a **downdraught of 6 m/s** and a fifth more rain, decaying over two and
three seconds, on top of whatever the state says — which is the difference between weather that is
windy and weather that is doing something.

**Thunder** is `environment.weather.thunder`, a one-shot delayed by the distance at 343 m/s and
attenuated by `1 / (1 + d / 500)`. A bolt a kilometre off is heard 2.9 seconds later. It is one
file at one pitch; for thunder that varies, `sky_events` picks from near and far lists by the
bolt's seed (see [Weather over the world](weather-map.md#the-sky)).

The whole path is deterministic, so two runs with one seed strike at the same ticks in the same
places, and a client draws the server's bolt from the server's seed without a byte of geometry
crossing the link.

## Baked light probes across the day

A [baked probe volume](rendering.md#baked-lighting) is the scene's indirect light frozen at one
sun position, which is exactly wrong when the sun moves: the bounce in a courtyard at six in the
morning comes off the west wall and at six in the evening off the east one. Give the volume the
hours to bake at:

```ron
light_probes: Some((
    size: (12.0, 6.0, 22.0),
    spacing: 3.0,
    samples: 128,
    bounces: 2,
    times: [0.0, 6.0, 12.0, 18.0],
    file: "lighting/island.probes",
)),
```

`ackee bake` then writes one file per keyframe with the hour in its name —
`lighting/island.00.00.probes`, `.06.00.`, `.12.00.`, `.18.00.` — each traced with the sun and the
moon where the clock, the latitude and the date put them, and the sky re-gathered for that hour.
Hours are quantized to a hundredth (36 seconds), sorted and deduplicated, because the hour is part
of a file name.

All of them load at spawn — a keyframe is fourteen floats a probe, so a whole day of a courtyard's
volume is a few hundred kilobytes — and the runtime follows the clock through them, wrapping
through midnight. A scene with no weather has no clock, so a keyframed volume there is the keyframe
nearest noon, chosen once.

The runtime hands the renderer **both** keyframes and the weight between them
(`Renderer::set_light_probes_blend`), which mixes them per probe on the way into the one volume
the GPU holds — so a day of baked light is a fade rather than the series of cuts it was before
21j. A blend is a whole volume lerped and uploaded, so it happens when the weight has moved by a
sixty-fourth of a segment rather than once a frame: for a four-keyframe day that is a step every
five minutes of scene time, which is well under what a frame-to-frame difference can show.

The mix is on the CPU on the way in rather than two volumes bound and mixed in the shader, and
for a reason that is worth knowing: the WebGL2-class tier has no sampled texture left to bind a
second volume with. A keyframe is kilobytes, so lerping one costs less than a tenth of a
millisecond.

## From gameplay

The ABI reads and writes the whole weather as one value, because the weather moves together: a
storm is cloud, rain, wind and lightning arriving over the same two minutes, and a call per field
would be a transition per field. The idiom is **read it, change what you care about, set it back**
— every field you did not touch then asks for what it already has.

### Rust

```rust
use ackee::prelude::*;

#[derive(Component, Default)]
pub struct Forecast {
    #[property]
    storm_at: f32,
    started: bool,
}

impl Behaviour for Forecast {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        // A preset over two minutes.
        if !self.started && ctx.time_of_day() >= self.storm_at {
            ctx.set_weather_preset("storm", 120.0);
            self.started = true;
        }

        // Or field by field.
        let mut weather = ctx.weather().unwrap_or_default();
        weather.wind_speed = 18.0;
        weather.cloud_cover = 1.0;
        ctx.set_weather(&weather, 120.0);

        // Night?
        if ctx.sun_direction().y < 0.0 {
            // the sun is below the horizon
        }

        // This fixed step's events, polled.
        if let Some(metres) = ctx.lightning_struck() {
            if metres < 120.0 {
                // flinch
            }
        }

        // A looping sound, with a handle to change it by.
        let wind = ctx.play_loop("sounds/wind.ogg", 0.4);
        ctx.set_loop_volume(wind, 0.8);
        ctx.stop_loop(wind, 1.5);
    }
}
```

### C++

```cpp
#include <ackee/ackee.hpp>

class Forecast : public ackee::Component {
public:
    ACKEE_PROPERTY(float, storm_at) = 14.0f;

    void on_tick(float) override {
        if (!started_ && time_of_day() >= storm_at) {
            set_weather_preset("storm", 120.0f);
            started_ = true;
        }

        if (auto weather = this->weather()) {
            weather->wind_speed = 18.0f;
            weather->cloud_cover = 1.0f;
            set_weather(*weather, 120.0f);
        }

        const bool night = sun_direction().y < 0.0f;

        if (auto metres = lightning_struck(); metres && *metres < 120.0f) {
            // flinch
        }

        ackee::Sound wind = play_loop("sounds/wind.ogg", 0.4f);
        set_loop_volume(wind, 0.8f);
        stop_loop(wind, 1.5f);
    }

private:
    bool started_ = false;
};
```

**Events are polled, not delivered.** `weather_events()` returns this fixed step's list —
`Changed` when gameplay asked for something different (on the edge, not every tick) and
`Lightning` with a position, a distance from the active camera and the tick it was decided on.
Reading takes nothing away, so every component that polls sees the same list. Gameplay's fixed tick
runs *before* the weather of that same step, so `on_fixed_tick` sees the previous step's events.
`lightning_struck()` and `weather_changed()` are the two questions most components actually have.

The reason it is a poll rather than a callback is the same one the clip events gave — a push
arrives in whatever order the modules happened to load in, and a count and an index are the same in
every language and on every run — plus one of this phase's own: the weather happens to the *world*,
so there is no entity for a callback to arrive on.

**Every setter is authority only.** On a client `set_weather`, `set_weather_preset` and
`set_time_of_day` answer `false` and warn. Reading is the same everywhere. See
[Networking](#networking) below.

See [the ABI reference](reference/abi.md) for the 1.15 row and the raw calls.

### Graphs

Graphs get nodes for the same calls and, because a graph is attached to an entity, real event
nodes:

| Node | |
| --- | --- |
| `native.weather_field` | One field of the weather (an enum pin: `CloudCover`, `WindSpeed`, `Temperature`…). Pure. |
| `native.weather_set_field` | Sends one field towards a value over `seconds`. Every other field asks for what it already has. |
| `native.weather_set_preset` | Applies a `*.weather.ron` by name over `seconds`. |
| `native.time_of_day`, `native.set_time_of_day` | The clock, read and moved. |
| `native.sun_direction` | A unit vector towards the sun. Pure. |
| `native.set_wind`, `native.wind` | The world's wind vector. |
| `native.sound_play_loop`, `native.sound_set_volume`, `native.sound_stop` | Loops by handle. |
| `event.WeatherChanged` | Raised when a target is set, a preset applied or the clock moved. |
| `event.Lightning` | `Position` and `Distance` — measured from **this** entity, so a bolt is near for whoever is standing under it. |

None of them has a `Target` pin: there is one weather for the world. A storm rolling in is a
preset, not a field at a time — setting one field ends every walk in flight on the others where it
has got to. See [Visual scripting](visual-scripting.md).

## Networking

The server owns the weather. A `WEATHER` message on the reliable ordered channel carries the
**whole state** — every field's whole transition, the clock, the preset's name and this tick's
strikes — at every transition, on any tick that drew a bolt, once a second otherwise, and
immediately to a client that has just been welcomed. Clients advance the same simulation between
messages, fast-forwarded by half the round trip, so a client joining mid-storm is in the storm on
its first frame and a message a second apart is enough.

Each field travels as its whole walk rather than as the value in force, which is precisely what
lets a client keep simulating: told "4 m/s, heading to 12, thirty seconds into ninety" it walks the
rest of the way itself and the next message finds it already close.

A client draws no bolts of its own. The server's travel with their seeds, and a bolt whose message
arrives after its tick is fired **late rather than dropped** — a flash a sixth of a second after
the server's is a flash both players saw.

The weather is deliberately in no handshake hash. A client that loaded the scene an hour after the
server did has an hour-old weather, and the right answer is to send it the current one, not to
refuse it. [Networking](networking.md#weather) has the details.

## Audio

The weather drives the ambience beds — wind, and one for each kind that falls — through the `Ambience` resource. Give
it the files and it does the rest:

```rust
if let Some(ambience) = world.resource_mut::<ackee_engine::audio::Ambience>() {
    ambience.loops.wind = Some("sounds/wind.ogg".into());
    ambience.loops.rain = Some("sounds/rain.ogg".into());
    ambience.loops.snow = Some("sounds/snow.ogg".into());
}
```

The wind bed's level is the wind speed over 15 m/s; the others follow the intensity of whichever
kind is falling, so a change from rain to snow crossfades the two rather than playing both. A bed
starts once its level passes 0.05, refades on a change of 0.05 over a second and a half, and stops
under 0.02 — enough hysteresis that a level hovering at the threshold does not start and stop a
loop every tick.

Every loop start, volume change, fade and stop is in the game report, so a `--simulate` run says
what it played. See [Audio](audio.md#loops-and-handles).

## The report

A run with weather adds two hashes and its sound lines:

```json
{
  "weather": 12297400417542561075,
  "surface": 4952681985234617412,
  "sounds": ["loop 1 start ambience sounds/wind.ogg 0.4", "loop 1 volume 0.6",
             "loop 2 start ambience sounds/rain.ogg 0.9", "sounds/thunder.wav"]
}
```

- **`weather`** is the exact bits of the tick, the clock, the place, every transition (all five of
  its numbers), the gust, the two spikes a bolt leaves, the flash and this tick's strikes. One
  number rather than a field per field: the weather is one state that moves together.
- **`surface`** is the grid's window and every cell's wetness, snow and track. Beside the weather's
  rather than folded into it, so a parity failure says which of the two moved.

Both are omitted entirely when a scene has no weather, so every report written before Phase 21 goes
on comparing byte for byte.

## In the editor

Scene Settings has a **Weather** card: the preset list (the engine's six, anything in a
`content/weather` beside or above the assets, and every loose `*.weather.ron` under the asset
root), a time-of-day scrubber, **Advance time**, the fields as sliders and a **Storm** section.

While the editor is *editing*, a slider writes `environment.weather` as one undo step. While it is
*playing*, the same slider sets a **target** on the running world over the card's **Transition**
seconds and does not touch the document — which is how a storm is tuned while watching it arrive.

The viewport draws the sun's and the moon's paths for the day, the horizon, and where each body is
now. Wind zones are an entity section (**Add component > Wind Zone**) with a gizmo. An assistant
can read and set the same things through `scene.weather_get` and `scene.weather_set`. See
[The editor](editor.md#weather).

## Per tier

| | Full | Downlevel |
| --- | --- | --- |
| The state, the clock, the wind, the sun and moon | the same | the same |
| Drops at full intensity | 100,000 rain / 50,000 snow | 4,000, either |
| Drops stepped by | a compute pass | the CPU, from the same closed form |
| Drops drawn as | quads stretched along the velocity, lit | soft dots down the tier's particle path |
| Drop collision | the occlusion map and the scene depth | the occlusion map only |
| Splashes and the hit buffer | yes | no |
| Rain occlusion map | 512², read on the GPU | 256², read back to the CPU |
| Wet surfaces, puddles, snow, tracks | yes, at 2 m with two octaves of noise | yes, at 4 m with one |
| Puddle ripples | wind and the rain's rings | wind alone |
| Snow sparkle | yes | no — white and matte |
| Lightning, thunder, ambience | the same | the same |
| The cloud deck | a ray march, 40 steps at quarter resolution, temporally reprojected | one crossing of the slab, at the same quarter resolution |
| Cloud lighting | six steps up the sun ray, four octaves of multiple scattering | a one-tap gradient from the same weather map |
| Cloud shape noise | 128³ shape and a 32³ detail volume | 64³ shape, no detail volume |
| Cloud shadow on the ground | 512², sampled in the frame group | 512², the same map, evaluated per pixel |
| Lightning inside the deck | yes | yes |
| Moonlight and stars | the same | the same |
| Baked probe keyframes | blended | blended |

## What is not there yet

- **The deck is a flat slab**, so instead of the dense white band a real sky shows at the horizon
  it fades into the sky over the last few degrees above it. Cirrus and a painted horizon band are
  [`sky_events`](weather-map.md#the-sky), off unless a scene asks.
- **`cloud_base`, `bolt_frames`, `flash_frames` and `thunder` are scene settings**, not preset
  overrides — a preset is a set of targets that the weather *walks* towards, and a cloud base is
  only read at the instant a bolt is built. A storm cannot lower its own cloud base.
- **Thunder has one pitch.** A one-shot has no handle to set a rate on.
- **Snow is an overlay, not a depth**, unless the scene turns on [deep snow](weather-map.md#surfaces),
  which raises the terrain. On meshes it whitens what faces up; a windowsill does not grow a drift
  with a silhouette of its own.
- **The depth and motion pre-pass does not know about the weather**, so the screen-space trace aims
  its rays with the dry surface's roughness.

## Further reading

- [ADR 0045: Weather simulation and replication](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0045-weather-simulation-and-replication.md)
- [ADR 0046: Precipitation, surface state and clouds](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0046-precipitation-surface-state-and-clouds.md)
- [The seasons sample](samples.md#seasons), which is this chapter running.

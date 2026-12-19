# Skies

A scene has one of two skies, or both:

- An **image sky**, from a photograph of one (an HDRI).
- A **computed sky** (`sky_atmosphere`), from what light does in air.

This chapter is about making either look right quickly. The computed sky's own settings are in
[Rendering](rendering.md).

## Sky assets

`environment.skybox` names an image, `.hdr` or `.exr`, which is lit and drawn as it is. To turn,
tint, expose or ground it, name a `*.sky.ron` instead:

```ron
(
    image: "meadow_4k.exr",     // beside this file: .hdr, .exr, a cube map in a .ktx2 or .dds,
                                // or six faces: ["px.hdr", "nx.hdr", ...]
    rotation: 120.0,            // degrees around +Y
    tint: (1.0, 0.97, 0.92),
    saturation: 1.0,
    exposure: Lux(20000.0),     // or Ev(1.5)
    backdrop_size: 2048,        // the backdrop's face size, up to 4096
    sun: Extract,               // None, Extract or Manual(direction, color, illuminance)
    ground: Some((shape: Dome, radius: 150.0, capture_height: 1.7)),
)
```

- **Exposure in lux** calibrates the image. The cook measures what the sky, its sun included,
  puts on an upward-facing surface and scales the image to give the illuminance asked for.
  Two HDRIs of the same day, one stored 0–5 and one 0–100,000, then light a scene alike. The
  renderer's unit is the kilolux, the unit of a directional light's `intensity`.
- **The sun** can be found in the image (`Extract`): its brightest region, by a threshold over
  the rest of the sky. Its direction, colour and illuminance come from the energy above that
  threshold, and that energy is clamped out of the image's lighting, so the scene's sun light
  does not count it twice. The backdrop keeps it: the sun is seen in the sky and lit by the
  light. A `Manual` sun's illuminance is in lux whatever the sky's exposure.
- **The tint** is applied by the renderer, to the backdrop and the lighting both, so the Sky
  card can change it live. It is measured with: a tinted sky calibrated to a lux value gives
  that value.
- **The backdrop** is cooked a face at a time with all its mips: BC6H in a pack (where the cook
  compresses textures), half floats in a loose load. The Full tier draws up to 4096 a face
  (or the device's largest texture); the Downlevel tier uploads the first mip at most 1024
  across, so a 4096 sky draws from its 1024 mip there.
- **Cube maps.** A `.ktx2` or `.dds` holding six faces is read as a cube map, in the layout the
  GPU samples, from half floats, floats, `B10G11R11`, `E5B9G9R9` or BC6H. A KTX2 must not be
  supercompressed.
- `ackee cook` cooks the asset into the pack. An image named directly cooks exactly as it
  always did.

### Ground projection

An HDRI is taken from one point, so its ground is right only from there. With `ground`, the
lower half of the image is projected onto a plane at the ground's height, `capture_height`
below the point the photograph was taken from, out to `radius`, inside a dome (`Dome`) or a
wall as high as it needs to be (`Cylinder`). A camera at the capture point sees the image
exactly as it is; one that walks away sees the ground come towards it, and the horizon stays
at the photograph's horizon for any camera at the capture height.

| Field | What it does |
| --- | --- |
| `shape` | `Dome` or `Cylinder`. |
| `radius` | How far the ground reaches, in metres: about how far away the image's horizon features were. |
| `capture_height` | How high the photograph was taken, in metres. |
| `origin` | The point on the ground under the camera that took it. |
| `blend` | How far before `radius` the scene's shadows fade out, so the far ground is the photograph's own. |
| `shadows` | How dark the scene's shadows are on it, 0 to 1. |

On the Full tier the scene's shadows fall on the projected ground: where the cascades say the
sun is blocked, the sun's share of the ground's light is taken away. The Downlevel tier projects
the ground and draws no shadows on it. Reflections and probes see the sky at infinity.

## An image under the computed sky

A scene can have both an image sky and `sky_atmosphere`. `environment.image_sky_weight` says how
much of the image shows and lights the scene:

- `0` (the default) is the computed sky alone, which is what a scene with both always drew.
- `1` is the image, with the computed sky's clouds, haze and fog drawn over it: a clear-day
  HDRI gains moving clouds.
- Between, both: the backdrop, the ambient light and the reflections are mixed by the weight.

A render volume or a weather preset can set `image_sky_weight` too, and it blends by weight like
any number, so a preset for dusk can fade the image into the computed sky. Both tiers do this.

## In the editor

- **Make Sky** on an HDRI writes `<name>.sky.ron` beside it, calibrated to 20,000 lux with its
  sun extracted.
- **Use as Sky** makes it the scene's sky and turns the scene's sun light to match the image's sun:
  direction, colour and illuminance. It makes a sun light if the scene has none. This is one
  undo step.
- **The Library.** An HDRI result has a **360° Preview**: its smallest file is downloaded into
  the cache and drawn as the sky it would be, turned by dragging. **Use as Sky** imports it and
  makes `<name>.sky.ron` beside it, calibrated, with its sun extracted, the scene's sky with the
  sun light matched, in one undo step.
- **The Sky card** (Scene settings, when the scene's sky is a `*.sky.ron`) edits the asset:
  rotation, tint, saturation, exposure, backdrop size, sun and ground. Every change is cooked
  small and drawn in the viewport at once, and in the card's own 360° view; **Save** writes the
  file as one undo step and the scene draws the sky as saved.
- **Sky presets** set the computed sky and its clouds in one step: clear noon, golden hour,
  overcast, desert haze, polar and alien, each shown as a thumbnail of its sky. A project can
  add its own as `*.skypreset.ron`.
- **Capture Reflections** draws the scene from each reflection probe that names a `captured`
  file (see below).

MCP has the same: `sky.create`, `sky.set` and `sky.preview` (see the
[MCP tools reference](reference/mcp-tools.md)).

## From gameplay

| Call | What it does |
| --- | --- |
| `sky_set(sky)` | Swaps the sky at the end of the frame. An empty name (`None` in Rust) removes it. |
| `sky_blend(sky, seconds)` | Crossfades the sky and its lighting to another over `seconds`. |
| `sky_rotation(degrees)` | Turns the sky and its lighting around +Y, without cooking again. |
| `sky_exposure(ev)` | Scales them by stops over the scene's `sky_intensity`. |

The same names are in both SDKs (ABI 1.33) and are graph nodes under **Rendering ▸ Sky**.

A sky set or blended from gameplay becomes the scene's own: a save writes it, and a render
volume that lets go comes back to it. A render profile can name a `sky`. A render volume or a
weather preset whose profile does blends to that sky over two seconds when it takes hold, and
back to the scene's own sky when it lets go; its sky never becomes the scene's own. Leaving a
volume while its sky is still arriving turns the blend round where it stands.

A blend uploads the sky arriving once, beside the one leaving, and the renderer mixes the two
on the GPU each frame: the backdrops in the sky pass, the specular cubes into one the frame
reads, a face and a mip at a time, and the harmonics on the CPU. Prefiltering is linear, so
the mixed cubes are the lighting of the sky half way between. Each frame of a blend is a weight
worked out from the frame's time, so a blend replays to the same bytes at any thread count.

**The sun follows the sky.** A sky asset whose `sun` is `Extract` or `Manual` moves and re-lights
the scene's sun light (the directional light flagged `sun`) when it arrives at run time, through
a blend, and when `sky_rotation` turns it. In a scene with weather, the clock keeps the sun's
direction and the sky gives its colour and illuminance. A plain image, or `sun: None`, leaves
the light alone; a sky asked for its sun that has none puts it out. A scene loads with the
light it was saved with, which Use as Sky matched to the sky.

Since ABI 1.49 gameplay also sets how much of the scene's sky image shows under the computed sky
(`sky_image_weight`, 0 to 1) and the night (`sky_night`: the Milky Way's brightness from 0 to 4,
and whether the moon is lit by its phase rather than drawn as a flat disc). Both take effect at
the end of the frame; a render volume's profile may still override the image's weight.

## How bright the sky is

`sky_atmosphere`'s `brightness` (1) multiplies the sky, its haze, its clouds and the light it puts
in shadows, but not the sun on a surface. A surface reflects its colour times a light's intensity,
which is pi times what it would be for a light measured as the sky is. At 1, then, the sky is dimmer
for its sun than a real one, and shadows are dark. At 3.14 it is as bright as a real one, and they
fill with blue. The exposure has to go up with it.

## The night

The computed sky's night (Phase 50e), all of it off by default so a scene's night is the one it
always had:

- **Stars from a catalogue.** `environment.star_catalogue` names the Yale Bright Star
  Catalogue's `catalog` text (public domain; the engine ships none, so a project puts it in its
  content). Its stars replace the hashed field, drawn by magnitude and by colour from their B-V
  index, and turned by the latitude and the local sidereal time from the weather's clock.
- **The Milky Way.** `sky_atmosphere`'s `milky_way` draws a band along the galactic plane,
  brighter at the bulge and split by the dark lanes, turned with the stars. It is computed from
  the galactic coordinates, not taken from a photograph.
- **The moon's phase.** `sky_atmosphere`'s `moon_phase: true` draws the moon as a sphere lit
  for the weather's date, with a textured face, and `earthshine` lights its dark side, most at
  new moon.

Without weather, the night is turned for 45 degrees north on day 172 at midnight. Both tiers
draw all of it.

`ackee_scene::night` has the clock: `moon_lit_fraction`, `star_direction`,
`equatorial_to_world` and `StarCatalogue::parse_bsc5`.

## Captured reflection probes

The Downlevel tier has no voxel clipmap to trace reflection probes from. A reflection probe can
name a file its surroundings are captured into instead:

```ron
reflection_probe: Some((size: (12.0, 5.0, 16.0), captured: Some("reflections/hall.reflection"))),
```

`ackee bake --reflections` (or the editor's **Capture Reflections**) draws the scene from the
probe's centre into a cube with the real renderer, prefilters it as a sky is cooked, and writes
it; `ackee cook` packs it. On the Downlevel tier, a camera inside the probe's box is lit from its
cube in place of the sky's, one probe at a time. The Full tier traces its probes as it always
has. A scene whose probes name no file is unchanged on both tiers.

ADR 0087 records the decisions.

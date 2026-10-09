# Skies

A scene has one of two skies:

- An **image sky**, from a photograph of one (an HDRI).
- A **computed sky** (`sky_atmosphere`), from what light does in air.

This chapter is about making either look right quickly. The computed sky's own settings are in
[Rendering](rendering.md).

## Sky assets

`environment.skybox` names an image, `.hdr` or `.exr`, which is lit and drawn as it is. To turn,
tint or expose it, name a `*.sky.ron` instead:

```ron
(
    image: "meadow_4k.exr",     // beside this file; or six faces: ["px.hdr", "nx.hdr", ...]
    rotation: 120.0,            // degrees around +Y
    tint: (1.0, 0.97, 0.92),
    saturation: 1.0,
    exposure: Lux(20000.0),     // or Ev(1.5)
    backdrop_size: 1024,        // the backdrop's face size, up to 4096
    sun: Extract,               // None, Extract or Manual(direction, color, illuminance)
)
```

- **Exposure in lux** calibrates the image. The cook measures what the sky, its sun included,
  puts on an upward-facing surface and scales the image to give the illuminance asked for.
  Two HDRIs of the same day, one stored 0–5 and one 0–100,000, then light a scene alike. The
  renderer's unit is the kilolux, the unit of a directional light's `intensity`.
- **The sun** can be found in the image (`Extract`): its brightest region, by a threshold over
  the rest of the sky. Its direction, colour and illuminance come from the energy above that
  threshold, and that energy is clamped out of the image's lighting, so the scene's sun light
  does not count it twice.
- `ackee cook` cooks the asset into the pack as image-based lighting. An image named directly
  cooks exactly as it always did.

## In the editor

- **Make Sky** on an HDRI writes `<name>.sky.ron` beside it, calibrated to 20,000 lux with its
  sun extracted.
- **Use Sky** makes it the scene's sky and turns the scene's sun light to match the image's sun:
  direction, colour and illuminance. It makes a sun light if the scene has none. This is one
  undo step.
- **Sky presets** set the computed sky and its clouds in one step: clear noon, golden hour,
  overcast, desert haze, polar and alien. A project can add its own as `*.skypreset.ron`.

## From gameplay

| Call | What it does |
| --- | --- |
| `sky_set(sky)` | Swaps the sky at the end of the frame. An empty name removes it. |
| `sky_blend(sky, seconds)` | Crossfades the sky and its lighting to another over `seconds`. |
| `sky_rotation(degrees)` | Turns the sky and its lighting around +Y, without cooking again. |
| `sky_exposure(ev)` | Scales them by stops over the scene's `sky_intensity`. |

The same names are in both SDKs (ABI 1.33) and are graph nodes under **Rendering ▸ Sky**.

A render profile can name a `sky`. A render volume or a weather preset whose profile does
blends to that sky over two seconds when it takes hold, and back to the scene's own sky when it
lets go.

A blend mixes the two skies' cooked lighting frame by frame, on both tiers. The mix is plain
arithmetic in a set order, so a blend replays to the same bytes.

## The night

- The moon's phase follows the weather's date: `ackee_scene::night::moon_lit_fraction`.
- Stars turn with the local sidereal time: `star_direction` places a star given by right
  ascension and declination.
- `StarCatalogue::parse_bsc5` reads the Yale Bright Star Catalogue's text, which is public
  domain. The engine does not ship the catalogue, and the night sky still draws its hashed star
  field.

## What is not built yet

These parts of Phase 50 are not built yet:

- **Ground projection** onto a dome or cylinder that catches shadows.
- **The atmosphere drawn over an image.**
- **Catalogue stars and a phase-lit moon** in the renderer.
- **Captured reflection cubes** for the Downlevel tier.
- **The backdrop compressed as BC6H.** It is stored at float precision.
- **The Library's 360° preview, a Sky panel and the `sky.*` MCP tools.**

ADR 0087 records what was built and what remains.

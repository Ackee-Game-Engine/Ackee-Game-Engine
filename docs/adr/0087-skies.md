# ADR 0087: Sky assets cooked on the CPU; blends mixed on the GPU; rotation and tint in the shaders

- **Status:** Accepted (Phase 50)
- **Date:** 2026-10-09; amended 2026-10-10 when the rest of the phase was built

## Context

Phase 50 asked for an image sky that is easy to make look right: rotation, tint, exposure in
EV or lux, a sun found in the image, ground projection, the atmosphere over the image, blends
from gameplay and render profiles, presets, a real night sky, and captured cubes for the
Downlevel tier. The first pass built part of it; an audit found three faults in that part
(the sun clamped out of the backdrop, volume skies that stuck, a sun that never followed the sky)
and a blend that mixed every texel on the CPU each frame. This records both passes.

## Decision

### A sky asset is a recipe for the existing cook

`*.sky.ron` names an image (an equirectangular `.hdr` or `.exr`, a cube map in a `.ktx2` or
`.dds`, or six faces) and the adjustments; `ackee_asset::sky::cook` applies them as a
direction-to-radiance function. The lighting goes through the same IBL cook every environment
has (`Environment::from_fns`); the backdrop is cooked a face at a time, with every mip, as BC6H
in a pack and as half floats in a loose load. An image named directly, or a sky asset that
changes nothing, goes through the old path untouched, so every existing scene cooks and draws
the same bytes. A cooked sky asset is its own pack format (`ACKSKYMP`), carrying the lighting,
the backdrop, the sun, what the sun light does, the tint and the ground; a plain image keeps the
environment format.

### Measured on the image's own texels

Exposure calibration and sun extraction integrate the source image texel by texel, each
weighted by its solid angle, not a resampled cube. A sun half a degree across is a few texels
of a 4K HDRI and would fall between the centres of any cube coarse enough to integrate
quickly. The sun is everything above a level (twenty times the median, or 2 % of the peak):
its energy above that level is the light, and its region is clamped to the level in the
**lighting only**: the backdrop keeps the sun, so it is seen once and counted once.

### The renderer's unit is the kilolux

A directional light's `intensity` is in kilolux, so a sky exposed in lux is cooked to
kilolux. A calibrated sky and the sun light extracted from it then sit in one scale. A sun
given by hand (`Manual`) is in lux whatever the sky's exposure, so it is a thousandth of its
number in the renderer's units with an EV exposure too.

### Rotation and tint are uniforms

`frame.environment.z` and the sky pass's uniform carry a rotation around +Y; every environment
lookup goes through `env_dir`. The asset's tint is not baked: the sky pass multiplies the
backdrop by it, the frame's harmonics are multiplied by it on the CPU, and the specular lookups
by `frame.environment_tint`. Gameplay turns a sky without a re-cook, the Sky panel changes a
tint live, and a sky that never turns or tints has 0 and 1 there and samples exactly as before.

### Blends mix the cooked skies on the GPU

The roadmap suggested re-deriving the IBL incrementally on the Full tier and crossfading on the
Downlevel tier. Prefiltering is linear in the radiance, so the mix of two prefiltered cubes *is*
the prefiltered mix of the two skies, at the same sizes and samples: re-deriving would do more
work for the same lighting. A blend therefore uploads the sky arriving once, beside the one
leaving, and each frame:

- the sky pass draws both backdrops (each with its tint and ground) and mixes them;
- the frame's specular cube is the two mixed into a target, a fragment pass a face and a mip at
  a time (`sky_compose.wgsl`), which the frame group binds through the blend;
- the harmonics, nine numbers, are mixed on the CPU.

The same on both tiers. A frame of a blend is a weight from the frame's time, so the frames are
the same bytes at any thread count. This replaced the first pass's CPU crossfade, which lerped
and hashed every texel and uploaded new textures every frame.

### Whose sky it is

A sky set or blended by gameplay becomes the scene's own (`SceneEnvironment.skybox`, which a
save writes and the render volumes blend away from); a profile's sky is the scene's only while
the profile holds. A blend asked to go back where it came from turns round where it stands. The
first pass wrote every finished blend into the scene's environment, so a volume's sky stuck and
re-applying a profile cancelled gameplay's blend.

### The sun follows the sky at run time

A sky asset with `sun: Extract` or `Manual` moves and re-lights the scene's light flagged `sun`
when it arrives by `sky_set`, through `sky_blend` or a profile (interpolated over the blend), and
when `sky_rotation` turns it. A world without a renderer reads only the sky's sun
(`load_sky_light`), so a headless run keeps the light where a drawn one would. The weather owns
the sun's direction where a scene has it; the sky then gives the colour and illuminance. A scene
loads with the light it was saved with: moving it on load would change every scene whose light
was set by hand.

### The ground is projected in the sky pass

A sky's ground (50c) is a ray cast in `sky.wgsl`: the view ray meets the ground plane inside the
radius, or the dome or wall beyond it, and the backdrop is read along the direction from the
capture point to that point. The projection is continuous from the ground into the dome; the
scene's shadows on it fade out over `blend` before the radius, so the far ground is the
photograph's. The Full tier's sky pipeline binds the frame group beside its own, as the fog's
does, and reads the cascades there; the Downlevel tier projects without shadows. Reflections and
probes still see the sky at infinity.

### An image under the computed sky

With both, the image sky pass draws first and the atmosphere's background is blended over it
(`fs_background_over`: the air's share plus what was drawn times what the clouds and fog leave),
so the clouds, haze and fog lie over the image. `image_sky_weight` (environment, profile) mixes
the lighting the same way. At 0, the default, the computed sky is drawn and lights alone, as it
did.

### The night is a map in the equatorial frame

A star catalogue's stars and the Milky Way are laid into one cube map in the equatorial frame
on the CPU (`ackee_scene::night::night_sky_map`) and the background turns the view into it by the
latitude and the sidereal time each frame. A map rather than points: it is filtered like the
rest of the sky, behind the deck and the fog at no cost, and one texture on the Downlevel tier.
The Milky Way is computed from the galactic coordinates rather than shipped as a photograph,
and the moon's face is noise: the engine ships no image or catalogue with a licence of its own.

### Captured cubes are a bake, not part of the cook

A reflection probe that names a `captured` file is drawn from its centre with the real renderer
(`Renderer::capture_cube`) by `ackee bake --reflections` or the editor, prefiltered as a sky is,
and written; `ackee cook` packs the file. The roadmap said "at cook time", but the cook is
deterministic on the CPU and has no GPU, and a capture needs one: it is a bake, as the light
probes' is. The Downlevel tier lights a camera inside a probe's box from its cube, in place of
the sky's, one probe at a time; the Full tier traces its own.

### Not built

- The star catalogue itself is not shipped: it could not be fetched where this was built. It is
  public domain, and a project names its copy in `environment.star_catalogue`.
- The captured cubes are not parallax-corrected or blended at the box's edge on the Downlevel
  tier: the frame binds one cube.

## Consequences

- ABI 1.33 adds `sky_set`, `sky_blend`, `sky_rotation` and `sky_exposure`. Nothing else in the
  phase needs the ABI; an `image_sky_weight` call would, and is listed for a later one.
- `RenderProfile` and `RenderSettings` gain `sky` and `image_sky_weight`; `EnvironmentDesc`
  gains `image_sky_weight` and `star_catalogue`; `AtmosphereDesc` gains `milky_way`,
  `moon_phase` and `earthshine`; `ReflectionProbeDesc` gains `captured`. Every default is the
  old behaviour.
- The frame uniform gains `environment_tint`, and its `environment.w` carries the image weight.
- A blend holds two skies' textures and a compose target while it runs: the arriving sky's
  backdrop and lighting, and a specular cube.

## Addendum: the image's weight and the night from gameplay (ABI 1.49, 2026-10-11)

`sky_image_weight(weight)` sets the scene's `image_sky_weight` (the render volumes push it again
and may still override it), and `sky_night_set(milky_way, moon_phase)` the Milky Way's
brightness and whether the moon is lit by its phase, in the scene's atmosphere, which the night
is drawn from every frame; both are sky requests applied at the end of the frame. A sky's tint
stays the sky asset's: it reaches the renderer with the sky's textures, and no run-time setter
was added for it.

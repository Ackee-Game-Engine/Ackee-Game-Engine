# ADR 0087: Sky assets cooked on the CPU; blends as crossfades; rotation in the shaders

- **Status:** Accepted (Phase 50, in part)
- **Date:** 2026-10-09

## Context

Phase 50 asked for an image sky that is easy to make look right: rotation, tint, exposure in
EV or lux, a sun found in the image, ground projection, the atmosphere over the image, blends
from gameplay and render profiles, presets, a real night sky, and captured cubes for the
Downlevel tier.

## Decision

### A sky asset is a recipe for the existing cook

`*.sky.ron` names an image (or six faces) and the adjustments; `ackee_asset::sky::cook` applies
them as a direction-to-radiance function and hands it to the same IBL cook every environment
has (`Environment::from_fn`). An image named directly, or a sky asset that changes nothing,
goes through the old path untouched, so every existing scene cooks to the same bytes.

### Measured on the image's own texels

Exposure calibration and sun extraction integrate the source image texel by texel, each
weighted by its solid angle, not a resampled cube. A sun half a degree across is a few texels
of a 4K HDRI and would fall between the centres of any cube coarse enough to integrate
quickly. The sun is everything above a level (twenty times the median, or 2 % of the peak):
its energy above that level is the light, and its region is clamped to the level in the
lighting.

### The renderer's unit is the kilolux

A directional light's `intensity` is in kilolux, so a sky exposed in lux is cooked to
kilolux. A calibrated sky and the sun light extracted from it then sit in one scale.

### Blends crossfade the cooked lighting

The roadmap suggested re-deriving the IBL incrementally on the Full tier. A crossfade of the
two cooked environments, mixed on the CPU each frame and uploaded, is deterministic by
construction and the same on both tiers. Re-deriving would only differ from it for skies that
are very different mid-blend. If a measured cost asks for the incremental path, it can replace
the crossfade.

### Rotation is a uniform

`frame.environment.z` and the sky pass's `fog.w` carry a rotation around +Y. Every
environment lookup, SH or cube, goes through `env_dir`. Gameplay turns a sky without a
re-cook, and a sky that never turns has 0 there and samples exactly as before.

### Not built in this pass

These are listed in the Skies chapter and stay open on the roadmap:

- Ground projection (50c).
- The atmosphere drawn over an image (50d's first half).
- Catalogue stars and a phase-lit moon in the renderer (the maths and the loader are built).
- Captured cubes (50f).
- A BC6H backdrop.
- The Library's 360° preview, the Sky panel and the `sky.*` MCP tools (50g). The editor's
  Make Sky, Use Sky and presets are built.

The star catalogue itself could not be fetched where this was built. A project adds it to
its own content.

## Consequences

- ABI 1.33 adds `sky_set`, `sky_blend`, `sky_rotation` and `sky_exposure`.
- `RenderProfile` and `RenderSettings` gain `sky`. A scene's own profile carries its
  `skybox`, so volumes without a sky change nothing.

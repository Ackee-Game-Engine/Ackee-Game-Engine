# ADR 0159: A thermal view

- **Status:** Accepted
- **Date:** 2026-12-16
- **Builds on:** [ADR 0154](0154-a-scope-view.md) (a view as a world resource and one call),
  [ADR 0070](0070-an-appearance-override.md) (overrides down the hierarchy)

## Context

A game with modern armour or aircraft has a thermal sight: the picture is of how warm things are,
not of the light on them. A post effect over the lit frame cannot make one. It does not know an
engine deck from a rock of the same brightness, and what the fog or the smoke hid from the eye is
not in the frame to be shown.

## Decision

### A world resource, a component and one call (ABI 1.57)

`ThermalView { white_hot, gain, noise, resolution }` is a world resource: present, the frame is the
imager's. `set_thermal_view(Option<ThermalView>) -> bool` sets it, from Rust, C++ and graphs
(`thermal_view_set`). It answers false where nothing draws it, as a scope's lens does.

`Heat { kelvin }` is how much warmer than its surroundings an entity is, with everything under it
that has none of its own. Gameplay writes it as it writes `Appearance`. An emitter has `heat` and
`blocks_thermal`.

### The frame is a debug view to the passes

`DebugView::Thermal` is drawn through the branch every opaque shader already has for the debug
views. That is what keeps everything only light needs out of it (exposure, bloom, reflections,
outlines, highlights, upscaling, the deferred lighting) without a switch in each pass, and it costs
a lit frame nothing. The sky, clouds, rain, flares, sprites and hair are left out, and the target
is cleared to the sky's cold.

- **A surface's temperature** is worked out, not simulated: the sun on it with its shadows, less
  for a pale surface; the open sky above it; a mirror of the cold sky for bare metal; a little of
  its own colour, for contrast; its height; and its `Heat`. Foliage
  takes a quarter of the sun, as leaves stay near the air's temperature: a hull in front of a wood
  stands out from it.
- **The heat rides where the tint would**, in the appearance override's fourth channel: nothing
  in this frame is coloured by a tint, so no draw, buffer or pipeline changes.
- **The target holds a signal**, kelvin over the air in hundredths plus one. The composite turns it
  into a picture: the sensor's pixels, the gain, a curve that never clips, polarity and noise.
- **Fog** takes 0.12 of the optical depth it takes from light. **Smoke** hides 2 per cent or so a
  particle, hot gas more, in its own glow; an emitter with `blocks_thermal` hides what its alpha
  says. How hot a particle is comes from `heat`, the entity's `Heat`, or how brightly it shines.

## Consequences

- The Full tier only. The Downlevel tier draws the lit frame and the call says so.
- Not a scope's lens: a lens is not drawn in a debug view, so a thermal sight fills the window and
  the game zooms the camera and draws its own reticle and frame over it.
- Nothing remembers: a wall the sun has left is cool at once, tracks leave no warm trail, and a
  tank's shadow on the ground is cold the moment it is cast. A game sets what a vehicle gives off.
- Entities with heat are drawn on the vertex path, as ones with an `Appearance` are.
- Hair strands and sprites in the world are not in the picture. Emissive maps are not read as hot.

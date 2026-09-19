# ADR 0037: Rendering settings are overrides, blended by where the camera is

- **Status:** Accepted
- **Date:** 2026-09-18

## Context
Before Phase 19 every scene-wide rendering setting lived in one `environment` section, read once
at scene load and never again. That is the right shape for a scene that looks the same
everywhere, and it has nothing to say about a scene that does not. Walking from a terrace at
golden hour into a room should cost two stops and thicken the fog; standing under the colonnade
on the way should cost neither. With one section per scene the only way to write that is for
gameplay code to notice the doorway and set the numbers itself, which makes a lighting decision
into a script, puts it out of the editor's reach, and means every scene that wants it writes it
again.

Both of the engines this phase takes its reference points from solved it the same way and it is
worth saying why the shape is the same in both. Unreal has Post Process Volumes and Unity HDRP
has the Volume framework; in each, a *profile* is a set of **overrides** rather than a set of
values, a volume says where a profile applies and how hard, and the frame blends the volumes
containing the camera. The override is the load-bearing part. A profile that held values would
have to hold *all* of them — a volume that wanted to thicken the fog would also be asserting an
exposure, a tonemapper and a shadow distance it had no opinion about, and moving the scene's
exposure would silently stop working wherever a volume had been placed.

## Decision

### A profile is a file of optional fields, and a missing field is a silence
`*.volume.ron` deserializes into `ackee_scene::volume::RenderProfile`, whose every field is an
`Option`. The fields are the `environment` section's own, so a profile is read by anything that
can already read a scene, and a field left out is not "off" — it is nothing, and whatever the
scene or a lower-priority volume said stays.

Settings that are themselves off-or-on (ambient occlusion, reflections, depth of field, motion
blur) need three states, not two, so they override through `EffectOverride<T>`: `Off` turns the
effect off, `On(settings)` turns it on with those settings, and the field's absence says
nothing. Without the distinction a volume could never turn an effect *off*, because `None`
already means "no opinion".

### A volume is an entity section, and blending is by priority then distance
`render_volume` on an entity names a profile and a shape: `Global`, or a box or sphere with a
blend distance. Each frame `blended_settings_at` collects the volumes containing the camera,
sorts them by priority with a stable sort, so two volumes of equal priority blend in the order
the world iterates them and every machine gets the same answer, and folds them into the scene's
`environment` lowest priority first,
each weighted by how far inside its blend distance the camera is. `RenderSettings` is what comes
out, and it is what feeds the sky, fog and post setters. **The `environment` section is the
default global profile**, which is what makes the whole feature cost nothing: a scene with no
volumes blends nothing and renders byte for byte what it rendered before.

### Global material parameters are a separate table, on purpose
How wet the street is, or how far into the night, is a thing many materials multiply by rather
than a rendering setting, so it does not live in the profile's fields. `ackee_render::parameters`
keeps 32 named `vec4` slots in one uniform buffer that every material bind group points at
(`common/parameters.wgsl`). A slot is handed out on first mention and never moves, so writing a
parameter writes sixteen bytes and rebuilds nothing — the change is visible next frame without a
bind group being built again. Volumes override parameters by name, and so does gameplay.

### The editor shows the blend and names its sources
The Settings panel has the scene's `environment` at the top and, under it, what the renderer is
actually being given, with the volume that last moved each value named beside it. That is the
answer to "why is it dark in here", and it is the reason volume blending is worth a panel rather
than a tooltip. Volume bounds draw in the viewport, and profiles are edited in the inspector.

## Consequences
Anything scene-wide is now three things — a field in `EnvironmentDesc`, an `Option` of it in
`RenderProfile`, and a line in the blend — which is more places than one. It is the cost of the
override being a first-class state, and the blend test catches an omission: a field that is
never blended keeps the scene's value everywhere and the volume that sets it does nothing.

## Alternatives considered
- **A profile holding values rather than overrides.** See the context: a volume would assert
  settings it has no opinion about, and the scene's own values would stop propagating.
- **Two states instead of three.** Makes a volume unable to turn an effect off. `EffectOverride`
  is one enum and removes the whole class of "why will this volume not disable the fog".
- **Blending by distance alone, without priority.** An interior volume inside a building-wide
  volume is the normal case, and the inner one has to win regardless of which centre the camera
  is nearer.
- **Gameplay setting the numbers at a trigger.** What the phase replaces. It works, it is a
  script where a lighting decision belongs, and it is invisible to the editor.
- **Lerping every setting.** Only the continuous ones blend; a tonemapper, an exposure mode, an
  anti-aliasing mode and a reflection mode switch when the weight passes half, because there is
  no halfway between ACES and AgX, and pretending otherwise would mean running both curves every
  frame to cross-fade between them.

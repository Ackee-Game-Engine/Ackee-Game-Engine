# ADR 0062: A visibility switch, and the tier by name

- **Status:** Accepted
- **Date:** 2026-09-29

## Context
Fogbound's Shaft Nine is four levels stacked 38 m and more apart: the Headframe with its woods,
and three levels of drifts, stopes and a cavern, about 4,300 meshes and 5,900 colliders in all.
Its design contract (`samples/fogbound_assets/DESIGN.md` §5, *Performance budget*) asks for a
median frame of 12 ms at 1600×900 on the reference machine with the game running, and says
what the engine should do if that cannot be held: the GPU-driven path's occlusion culling hides
the levels behind rock, and only if that is not enough, "a switch that hides an entity and its
children from every view … to hide the levels the player is not on" (§7).

Measured with a wave in progress, the lamp on and a generator running, every view was at 25 to
34 ms (headless, the GPU waited for each frame, on a machine shared with other builds; Main
Street measured 14 ms the same way). The GPU's part was 7 to 11 ms; the rest was the main thread.
Occlusion culling was doing its job -- of 92,000 meshlets on Level 1's drive, 89,000 were culled
-- but the CPU does its work before the GPU culls: every frame the renderer read all 4,300 meshes
out of the world, chose their levels of detail, built the forward draw list, a caster list per
shadow view and the object buffer from all of them. That was 4.5 ms of a Level 1 frame for
geometry 40 m and more of rock away. (The rest was a physics sync that walked every collider up
its hierarchy twice a frame, fixed separately in `ackee_physics`, and wgpu's submission.)

The contract also wants a shorter far plane underground on the Downlevel tier (80 m rather than
140 m), and a game had no way to ask which tier it runs on.

## Decision

### A `Visibility` component, reachable by name
`ackee_render::Visibility { visible: bool }` switches an entity and everything under it out of
every view. An entity without one is visible. The renderer leaves a switched-off subtree out
exactly as it leaves out what an editor hides (`Renderer::set_hidden`): meshes, skinned and
virtual meshes, sprites, hair, cloth, particles and local lights -- and now terrains and their
foliage too, for both. Physics, navigation, audio and gameplay are untouched: the switch is about
pictures, so it cannot change a simulation or a replay.

Gameplay reaches it through the engine-component registry, as `Visibility.visible`, with the
usual `set_field`. Every live entity reads `visible` whether or not it has the component, and
writing it adds the component, so a game can switch off a group the scene wrote as a plain
entity -- which is what a level's groups are. There is no ABI change and no scene field: a level
that wants something hidden from the start can have its game switch it on the first frame.

The renderer works out the hidden set from the world each frame it needs to: the entities whose
switch is off and their descendants, joined with the editor's set. It keeps the set, and the
world's change tick when it made it, and makes it again only when a `Visibility`, `Parent` or
`Children` component has changed at or after that tick (at or after, so a world whose tick
nothing advances is never trusted). With nothing switched off the cost is three change-tick scans.
Making the set for Shaft Nine's three hidden levels (about 12,000 entities) is 0.6 ms; kept, it
costs nothing. For those scans `ackee_ecs::World::query_ref_filtered_since` takes the tick to
compare against, rather than the world's `last_change_tick`, for code outside the schedule that
keeps its own; the physics sync uses it too.

### The tier as a read-only graphics setting
`ctx.graphics("tier")` reads 2 on the Full tier and 1 on Downlevel. It is a named graphics
setting, so it costs no ABI; a host that predates it reads 0, which a game takes as "not told".
Writing it fails, like the other read-only names.

## Consequences
- On Shaft Nine the game switches off the level groups (`HF_…`, `L1_…`, `L2_…`, `L3_…`) whose
  band the eye is not in; the bands overlap wherever the shaft, the manway and the inclines join
  two levels, and those belong to no level and are always drawn. Level 1's drive went from
  4,327 meshes a frame to 1,566, and the renderer's CPU work before submission from 4.5 ms to
  1.5 ms. Numbers are in `docs/perf.md`.
- A hidden entity still costs the walk over its components in the renderer's queries (a hash
  lookup each). A world with a very large hidden part would want the renderer's queries to skip
  it by archetype; nothing needs that yet.
- Removing the component (rather than writing `visible: true`) is not seen until something else
  in the hierarchy changes. The registry never removes it; code that does should write it instead.
- The switch hides what the GPU would probably have culled anyway, and is not occlusion culling:
  a game that switches off something the camera can see will see it vanish. It is for spaces the
  game knows cannot be seen from where the player is.

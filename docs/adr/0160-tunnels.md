# ADR 0160: Tunnels

- **Status:** Accepted
- **Date:** 2026-12-31
- **Builds on:** [ADR 0154](0154-runtime-meshes.md) (runtime meshes), [ADR 0155](0155-runtime-terraforming.md) (terraforming), [ADR 0157](0157-engine-components-as-data.md) (engine components as data)

## Context

Terrain is a height field: one height to a point. A game could not go under it. A hole in a cell
was something only the editor could paint, a mesh put through a hillside met a staircase of cells
and a field of grass, and its inside was lit by the whole sky.

## Decision

**The ground over a tunnel is not touched.** A buried tube is only a mesh under the height field.
Cells are cut where the ground's surface passes through the tube, which is on the hillside at each
end, and nowhere else.

**One call makes all of it.** `terrain_tunnel_create` takes the path of the floor and a radius,
finds where the path is under ground, cuts the openings, and makes one runtime mesh: the lining,
the floor, and an outside draped over the staircase the cut leaves. The cross-section is fixed:
walls half a radius high under a round arch. A game that wants another shape has
`terrain_cut_holes`, `terrain_fill_holes` and its own mesh.

**A tunnel is an entity.** The plan had an id of its own kind. An entity already has a lifetime, a
name in the editor and a place in queries, so `terrain_tunnel_create` answers one, and it wears
`Tunnel` as a query term like the engine's other components. Writing `radius` builds it again.
The call also takes materials, which the plan did not have: without them every tunnel in every
game would be the same concrete.

**A rule keeps the ground true.** `terrain.tunnels` fills in after a tunnel whose entity has gone,
however it went, and rebuilds one whose radius changed. Each tunnel remembers which cells it opened
itself, so removing one leaves holes that were there before, and a cell two tunnels need passes to
the one that stays. Switched off, the ground stays as it is.

**The shaders know where the inside is.** Shadow maps keep the sun out of a tunnel. Nothing kept
the sky out: ambient light is the same everywhere, and not every tier or scene has probes. The
frame carries the 32 stretches of tunnel nearest the camera, and a point inside one gets as much of
the sky as its distance from an opening leaves. The same test keeps wetness, snow and mud off the
inside. Rain and snow themselves already stop at what is over them.

**The underground view is a dither.** `terrain_set_xray` leaves out that share of the ground's
pixels, the same ones in every pass, with no transparency to sort.

## Consequences

- Six calls are added to the table, and nothing in it changes. They are not for graphs, as the
  other terraforming calls are not.
- A frame with no tunnels tests one number per lit pixel.
- On a gentle slope the tube breaks the surface over a long way, and that stretch shows as a
  long concrete shell. Level a cutting to where the hill is steep first
  (`terrain_flatten_path`).
- The outside is draped on the ground as it was when the tunnel was built. Terraforming over it
  afterwards does not move it: remove it and build it again.
- Trees and grass taken by a cut do not come back when it is filled.
- Past 32 stretches (a gently bending tunnel has about 10 to 20) the far ones are lit as if in the
  open.
- Nothing is saved, as with all terraforming.

## Not yet

- Shafts, stations and junctions as shapes of their own.
- Navigation through a tunnel.

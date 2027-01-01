# ADR 0162: Large editable worlds

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0055](0055-navigation-meshes.md) (navigation), [ADR 0155](0155-runtime-terraforming.md) (terraforming), [ADR 0160](0160-tunnels.md) (tunnels), [ADR 0161](0161-the-illusion-of-water.md) (water)

## Context

A game could dig, tunnel and flood, and lost all of it on loading. Agents walked where the ground had
been. Building on the land was left to the game: it swept its own road meshes, sampled the ground to
see whether a house would fit, and had no way to colour the world by its own numbers. A world with
fifty thousand placed things spent 25 ms of the processor on each frame.

## Decision

**Saved ground is what changed.** A tile's changes are kept as runs against the tile's file, so an
untouched world adds nothing to a save and a dug trench some tens of kilobytes. Tunnels, roads,
junctions and poured water are kept as what was asked for and made again on loading, so a better
mesh in a later engine reaches old saves. It is a project's choice, `[game] save_world_edits`:
games that do it for themselves already must not get it twice.

**Navigation follows when a scene asks.** With `follow_edits: true` the tiles over changed ground,
tunnels, roads and water are baked again once the changes rest. A scene that does not ask keeps the
navigation it had, and its frames.

**A road is a section swept along a curve.** The game gives the points and what the road looks like cut
across, so a street, a railway bed and a footpath are one call. Where it is near the ground it has sides
that go down into it and walls where it cuts a slope; further up it is a deck on supports; further
down it leaves the hill to a tunnel. The plan had these as separate pieces. One call decides along
the path, because a bridge's ends are where the ground says they are.

**A junction is made from the roads' ends**, not from a template, and so takes any number at any
angle. Both are entities with data to query (`Road`, `RoadJunction`), as tunnels and water are.

**Ground is looked over before it is built on.** `terrain_buildable` answers with everything that
stands against it, not only yes or no: a game tells the player why. `terrain_level_area` was added
beside it, since the next thing a game does is level the plot.

**An overlay is one pass over the finished picture**, from the depth the frame has already. Terrain,
roads and buildings are tinted alike without a material knowing of it. With none shown there is no
pass. Its colours are the game's, whatever the exposure.

**World bounds hold for gameplay's calls only.** The engine's own upkeep, such as refilling a
tunnel's openings, is not stopped by them.

**Dense scenery needed no call.** Instancing, levels of detail, impostors and the GPU's own culling
were there; the time went on moving the draw list about. Draws are now put in order by their few keys
and copied once, casters that the GPU culls are not copied for the cascades, and entities hash
with one multiply. The pictures are the same ([perf.md](../perf.md)).

## Consequences

- Ten calls are added to the table, and nothing in it changes. They are not for graphs, as the
  terraforming calls are not.
- A project that sets nothing runs, saves and draws as it did.
- Loading a save builds its tunnels and roads again, which takes as long as building them did.
- A road's collider is there from the tick after it is built, so `terrain_buildable` sees it from then.
- Taking a road away leaves its bed. Terraforming under a road does not rebuild it, and a junction
  stays when one of its roads goes.
- A junction takes a road once: a loop that comes back to its own start needs two roads.
- Overlays tint by position, so whatever stands in a cell is tinted with it. They are not saved.
- Ground raised above the navigation's bounds is not baked. A dock kept dry below sea level counts
  as water to agents where the scene has a `water` area.
- A hollow that was still filling is full after loading. Poured water that finds no place is
  logged and left out.

## Not yet

- Roads that rebuild when the ground under them moves.
- A lane graph from roads and junctions.
- Overlays on chosen things only.

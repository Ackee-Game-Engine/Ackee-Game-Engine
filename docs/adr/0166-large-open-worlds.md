# ADR 0166: Large open worlds

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0162](0162-large-editable-worlds.md) (roads and junctions), [ADR 0164](0164-lanes-and-traffic.md) (lanes), [ADR 0092](0092-a-floating-origin.md) (the floating origin)

## Context

A world many kilometres across already streamed in cells and moved under its player. Four things kept
it from being crossed fast, by road and at night: a camera at 80 m/s reached cells before the disk
did; roads were calls a game made one by one, all of them built at once; forty thousand lamps filled
the light budget with ones too far off to see; and some of what the engine remembers by position did
not follow when the origin moved.

## Decision

**The engine loads where a source will be, and nothing else changes.** `[streaming] look_ahead` in
`ackee.toml` is so many seconds: along a source's own speed, cells, levels and terrain are read
early. When a cell joins the world is decided as before, from where the source is, so a replay does
the same with any look-ahead and any disk. It is off unless a project asks.

**A network of roads is one file.** A `*.roads.ron` has styles (a road cut across, its materials, its
lanes), nodes and the roads between them. The geometry, the colliders, the lanes and the lines of a
map come from it, so they cannot disagree. The roads are made by the code behind `road_build`,
`road_junction_build` and `lanes_from_road`.

**Lanes are everywhere, geometry is where someone is.** A lane is a line and costs little; a road is
a mesh and a collider. All the lanes are laid when the network loads, so a route crosses the whole
map and traffic on the far side goes on. Roads and junctions are built within `reach` of a streaming
source and taken away a little beyond it.

**Its places are absolute, in 64-bit metres.** They do not hang from the entity that has the network:
a network is as large as the world, and the world has one origin.

**Small lights go first.** `light_fade` is a share of half the view's height: a lamp whose reach covers
less than that fades out and leaves its place in the budget to another. It is off by default, so
pictures do not change. The clusters lights are sorted into are now fitted to the depth the lights
of a view take up, which changes how long a picture takes and not what is in it.

**What moves with the origin is tested by doing something after the move.** Navigation that follows
the ground forgot where things had been and baked them all again, and read the ground by the scene's
bounds where they had been before. Both move now.

## Consequences

- Five calls are added to the table, and nothing in it changes. They are not for graphs. The query
  term is `RoadNetwork`.
- A disk slower than the travel still holds the clock, where the world partition asks for that.
- A saved network is its file and where it was up to, not its roads. Change the file, and an old save
  has the new roads; a driver whose lane is gone is lost, and `lost()` says so.
- The editor does not draw a network while a scene is edited; it is there when the scene plays.
- Despawning a road of a network does not take it off the network. Despawn the network, or load
  another file.

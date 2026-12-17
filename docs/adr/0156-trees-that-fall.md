# ADR 0156: Painted trees that fall

- **Status:** Accepted
- **Date:** 2026-12-16
- **Builds on:** [ADR 0028](0028-terrain.md) (terrain and its painted trees),
  [ADR 0020](0020-networking-model.md) (the server decides),
  [ADR 0123](0123-generated-abi-shims.md) (the ABI's host table)

## Context

A painted tree with a `collider` was solid and permanent: a tank of sixty tonnes stopped dead at
a birch, so War-Sim painted fifty thousand trees without colliders and drove through their
pictures. It wants them solid to a person, down to a tank, and down on everyone's machine.

## Decision

### State beside the tiles

`ackee_terrain::TerrainTrees`, a component on every terrain entity whose foliage loaded, says
which trees are down: by tile and place in the tile's list, with the way each falls (one of 256
headings) and how long ago it started. Nothing writes tile data, so the terrain hash of the
connect check is the same before and after, and the state of a tile that is not loaded is kept.
Felled is final: nothing stands a tree up again but a client's wrong guess (below) and loading
the level.

### Felled before the contact, not by it

A foliage layer with `fell: Some((momentum: ...))` falls to a body. Reacting to the contact is too
late: the solver has stopped the body by the time it reports one, and undoing that is guesswork.
So before the physics steps, each body that moves with enough momentum is swept a step and a half
ahead against the trunks near it (its own shapes, at the velocity of the point that will touch,
spin included, so a hull that swings round fells what its corner reaches). A tree it will touch
and has the momentum for is felled then: its collider is gone before the step, the solver never
sees it, and the body gives up the layer's `loss` (a tenth of the momentum unless set) as an
impulse. Kinematic bodies fell trees too; they give up nothing.

Both numbers are for a tree of scale 1 and grow with the square of the scale. A body leaning on a
tree it is too slow to fell stays stopped by it.

The tile's trees are one compound collider, which is made again without the fallen ones. On tiles
of up to a few thousand trees that is a fraction of a millisecond in the tick of the fall.

### What gameplay gets (ABI 1.57)

- `terrain_tree_at(point, radius)` tells a tree from the ground for a ray that hit a terrain,
  rather than a new field in `AckeeRayHit`, whose layout is frozen.
- `terrain_fell_trees(center, radius, direction, strength)` for shells and blasts.
- `terrain_tree_felled(index)`, the trees that started to fall this frame, polled as every engine
  event is, on clients as well: the crack and the dust are the game's.

### The server decides, and a client guesses for its own body

What a server fells goes out on the reliable ordered channel as `wire::TREES` (kind 25): the
terrain's network id, then each tile's trees as index steps and headings, two or three bytes a
tree. A client that joins is sent all of them, marked as lying. A client that predicts its own
tank would stop at every tree for a round trip and be corrected past it, so it fells what its own
predicted bodies run into by the same rule, marked as a guess; the server's message confirms it,
and one not confirmed in two seconds stands again.

### Drawn by the foliage that drew it standing

A fallen tree is the same instance with another rotation, so every path that draws foliage draws
it: both tiers, shadows, impostors, virtual geometry, the ray scene. The standing trees of a tile
and its felled ones are two patches, so an animating tree rewrites a small patch and not the
wood; a patch's instances are shared, so that rewriting one while a frame in flight holds the set
copies no other. An impostor has views from its upper half only, so a fallen one seen from its
roots' end is drawn end for end rather than as a smear. The culling sphere is placed along the instance's own up, and the wind lets go
of a tree as it goes past sixty degrees.

It takes 1.5 to 2.5 seconds to fall by its height, slowly at first, with one small bounce, and
comes to rest along the ground where its top lands.

## Consequences

- The wire protocol has a new kind from the server. An older client refuses the server for its
  RPC schema or drops the message and counts it.
- A falling tree has no motion vectors of its own: temporal filtering sees it as it sees sway.
- A fallen trunk collides with nothing. Cover that lies there would be a collider per felled
  tree, which nobody has asked for yet.
- The navigation mesh keeps the hole where a tree stood until it is baked or rebuilt.

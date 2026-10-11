# Large worlds

Positions in Ackee are `f32`, which is fine to a fraction of a millimetre near the origin and
coarser the farther out you go. Phase 55 measured what that costs ([perf.md](../../perf.md#far-from-the-origin-phase-55a))
and chose a **floating origin**: when the camera strays far from `(0, 0, 0)`, the whole world is
moved back under it, so what you are looking at is always near the origin. See
[ADR 0092](../../adr/0092-a-floating-origin.md) for why this and not `f64` positions.

## Turning it on

```ron
environment: (
    floating_origin: Some((threshold: 2048.0, step: 1024.0)),
),
```

- `threshold`: how far (metres, along X or Z) the camera goes before the world moves.
- `step`: the world moves by whole multiples of this, rounded to 4 m so every grid the engine
  keeps (surface cells, ripples, voxel and probe cascades) stays snapped.
- `vertical`: move the height too, for flight and space.

A scene without it never moves, exactly as before.

## What moves

In one step at the start of a frame: every root entity, the physics (bodies, terrain colliders,
the water things float on), what the renderer remembers of last frame (so motion blur, TAA,
reflections and frame generation see nothing happen), particles and trails, the listener and
every positional sound, storms, the surface grid, agents' memories, the navigation meshes and
the paths agents are walking on them. Foliage grows again
where it was; cloth and hair settle as after a teleport. Nothing in the world moves relative to
anything else.

## Gameplay

Positions you read and write stay `f32` and relative to the origin, so most code never notices.
Code that keeps a position across frames as an *absolute* one asks where the origin is:

```rust
let origin = ctx.world_origin();          // f64 x, y, z and an epoch
let absolute = origin.absolute(here);     // [f64; 3]
// ...later, if origin.epoch changed, turn it back into a translation:
let here = ctx.world_origin().local(absolute);
```

```cpp
const ackee::WorldOrigin origin = world_origin();
```

Before a long teleport, move the origin to the destination first, so the arrival is near it:

```rust
ctx.rebase_world_origin([40_960.0, 0.0, -12_288.0]);
```

## Saves and reports

A save records where the origin was, and its positions are relative to it; loading it puts the
origin back first. The game report adds `world_origin` once the origin has moved, so a run
30 km out reports the same positions as one at the origin, and says how far it went.

## Networked play

The origin stays still in networked play: the server and every client would have to move
together. Positions on the wire cover ±4 km at 1 mm, as before.

## Larger terrains

A terrain lists at most 64 × 64 tiles when every tile is present. A larger one lists only the
tiles it has, in `sparse` (row by row), on a grid of up to 4096 × 4096 tiles — a thousand
kilometres across at 250 m tiles — like Godot's Terrain3D's region map:

```ron
(
    version: 1,
    tiles: (4096, 4096),
    sparse: [(2048, 2048), (2049, 2048), (2048, 2049)],
    layers: [(name: "ground")],
    hashes: [...],
)
```

Only tiles near the camera are looked at each frame, and only the ones the terrain has are
read. The GPU holds up to 128 tiles at once.

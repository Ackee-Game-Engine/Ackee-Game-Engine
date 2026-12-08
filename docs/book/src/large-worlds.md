# Large worlds

Positions in Ackee are `f32`, which is fine to a fraction of a millimetre near the origin and
coarser the farther out you go. Phase 55 measured what that costs ([perf.md](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md#far-from-the-origin-phase-55a))
and chose a **floating origin**: when the camera strays far from `(0, 0, 0)`, the whole world is
moved back under it, so what you are looking at is always near the origin. See
[ADR 0092](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0092-a-floating-origin.md) for why this and not `f64` positions.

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

The server decides where the origin is. It keeps its world near its players (the middle of what
each client sees from, and a listen server's own camera) and rebases as a standalone game does;
from then on its snapshots say where its origin is, and each client moves its world with the
server's at the snapshot that says so, its predictions and interpolated players with it, so
nothing jumps and nothing is predicted wrong. A client never moves the origin on its own, and
`rebase_world_origin` works on the server only.

Positions on the wire are a millimetre within ±4 km of the session's origin, as before, and sent
whole past it, so a player 20 km from the others is still where the server says. A session
whose origin never moves sends exactly the bytes it always did; the protocol is version 10 (8
brought far sessions, 9 Phase 88's servers at scale and 10 whether the host allows cheats), so older builds cannot join a newer server. Players far apart share one origin: the farthest from
the middle of the group plays with the precision of its distance from it.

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

### Larger tiles

`tile_cells` stores a terrain in tiles of 512, 1024 or 2048 cells a side rather than 256:

```ron
(
    version: 1,
    tiles: (2048, 2048),
    tile_cells: 1024,
    sparse: [(1024, 1024)],
    layers: [(name: "ground")],
    hashes: [...],
)
```

`tiles`, `sparse` and `hashes` count the stored tiles. Once loaded, the terrain is counted in
256-cell pages (here 8192 × 8192 of them, sixteen present), which is what streams, draws,
collides and is painted, so it behaves exactly as the same ground in 256-cell tiles; it is just
fewer, larger files. A page is read with its file, and the file's other pages come with it.

A terrain this large, moved by the floating origin, may be thousands of kilometres from its
own corner while the camera stands near `(0, 0, 0)`. Past 4 km the engine places its tiles and
answers its heights in `f64`, so the ground under the camera is where it should be to the
millimetre; nearer, nothing changes.

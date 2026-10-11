# Destruction and soft bodies

A wall that breaks where it is hit, a crate that comes apart, a jelly that wobbles: Phase 62
adds meshes fractured into pieces ahead of time, which break apart at run time as damage
strains them, and soft bodies that squash and spring back.

## Fracturing a mesh

A `*.fracture.ron` asset says how a mesh breaks:

```ron
(
    mesh: Box(half_extents: (1.5, 1.5, 0.15)),     // or Gltf("models/pillar.gltf")
    settings: (
        pattern: Clustered(clusters: 4, pieces: 5), // or Voronoi(pieces: 16), Slices(cuts: 6)
        seed: 62,
        strength: 60.0,          // damage a square metre of a break withstands
        cluster_strength: 2.0,   // how much harder a break inside a cluster holds
        interior_uv_scale: 1.0,  // texture repeats per metre on the broken faces
    ),
    interior_color: (0.55, 0.5, 0.45, 1.0),
)
```

The three patterns:

- **Voronoi** scatters sites inside the mesh. Each piece is the part of the mesh nearer its
  site than any other.
- **Clustered** does that twice, so pieces come in clusters that part from each other before
  they break up themselves.
- **Slices** cuts the mesh with planes at random angles: planks and shards.

The mesh must be closed. Every cut caps both sides, so the pieces' volumes add up to the
mesh's. The faces the cuts make are drawn with the interior colour; the outside keeps the
entity's material.

A fracture is computed in 64-bit floats from the seed alone, so a seed gives the same pieces,
to the bit, on every run and every machine. `destructible_hash` returns the hash of the
pieces and their connections, and both SDKs read the same number.

`ackee cook` breaks each fracture asset once and stores the result in the pack beside it as
`<asset>.collection`: the pieces, the connections between pieces that touch, and the strain
each holds. A loose project breaks the asset when it first loads.

**In the editor**, add a **Destructible** section to an entity with a box collider, a cube or
a glTF model. Set the pieces, clusters and seed, then press **Fracture**. The editor writes
`fractures/<name>.fracture.ron`, breaks it once to check it, reports how many pieces it made,
and points the section at it. It is one undoable edit.

## Breaking at run time

```ron
(
    name: Some("Wall"),
    transform: (translation: (7.0, 1.5, -3.0)),
    mesh: Some(Cube),
    rigid_body: Some((kind: Fixed)),
    collider: Some((shape: Cuboid(half_extents: (1.5, 1.5, 0.15)), friction: 0.8)),
    destructible: Some((
        fracture: "wall.fracture.ron",
        anchored: true,          // the pieces at its bottom stay put
        force_threshold: 3000.0, // contact forces under this do no harm (N)
        impact_damage: 0.02,     // damage per newton over it
        debris_seconds: 6.0,     // a broken-off piece lies this long, then fades
    )),
)
```

A destructible is one body made of its pieces, each a convex-hull collider. The entity's own
collider is only the settings every piece copies. Damage strains the connections near where
it lands. It comes from two places:

- a blow from gameplay: `destructible_damage` on one destructible, or
  `destruction_damage_at` for every destructible in reach, like an explosion;
- the contact forces on a piece above `force_threshold`, such as a heavy ball hitting it.

A connection strained past its limit breaks. After the physics step, the pieces still joined
form islands:

- The island holding the anchor, or the first island for a wall that is not anchored, stays on
  the original body.
- Every other island becomes a body of its own, moving as the original moved and thrown away
  from the blow that broke it off.
- A static wall that loses pieces asks the navigation mesh to rebuild under it. (A static wall is
  made of its pieces as it starts, and the mesh under it is rebuilt from them then, so it blocks
  the way until it breaks.)

A broken-off body fades after `debris_seconds`: its pieces shrink away over the next second,
and then it goes. Past `DestructionSettings::debris_budget` (64 bodies), the oldest goes at once.
Debris that goes is despawned, not kept in a pool.

**Rollback.** A client that predicts the world rolls back a `SimulationSnapshot`
(`ackee_engine::rollback`): the physics, every collection's broken connections and which body
each piece is on, and every soft body's particles. Restoring one before a break puts the pieces
back on the wall and the debris bodies made since go; restoring one after a break puts each piece
back on the debris body it was on, where that body was. Breaks themselves are still the
server's.

| | Rust | C++ |
|---|---|---|
| An explosion | `destruction_damage_at(point, radius, amount)` | `destruction_damage_at(point, radius, amount)` |
| A blow on one | `destructible_damage(entity, point, radius, amount)` | the same |
| Break it all | `destructible_shatter(entity)` | the same |
| How broken | `destructible_state(entity)` → `DestructibleState` | the same |
| Its pieces' hash | `destructible_hash(entity)` | the same |

You can name a destructible by any of its entities: the original, a piece, or a body that
broke off it.

**Determinism.** Everything runs on the fixed step, in entity and index order. The same blow
breaks the same connections, and a replay's report hashes each destructible's state and the
pose of every body its pieces are on. The hash is the same at one thread and at many.

**Networking.** The server breaks; a client's blows break nothing. The server sends what
broke as `FRACTURE` messages, and a client that joins late is sent everything broken so far.
Clients break the same connections and move their own debris, as they do cosmetic ragdolls.

**Saves** write the broken connections into the section, and a load breaks them again.

## Soft bodies

```ron
(
    name: Some("SoftCrate"),
    transform: (translation: (7.0, 2.5, 1.5), scale: (0.8, 0.8, 0.8)),
    mesh: Some(Cube),
    soft_body: Some((resolution: 3, mass: 6.0, edge_compliance: 0.002)),
)
```

A soft body is its mesh on a cage of tetrahedra. The engine lays a grid of `resolution`
cells across the mesh's longest side and splits each cell inside the mesh into six
tetrahedra. Each step the cage is solved with XPBD, the method cloth uses: every edge keeps
its length and every tetrahedron its volume, as far as their compliance allows.

**Compliance** is divided by the substep squared, so small numbers go a long way. An edge
compliance of 1e-4 is firm rubber and 1e-2 is jelly. Keep `volume_compliance` at 0
(incompressible) or below 1e-7, or the body loses volume under its own weight.

The mesh is drawn from the cage. Each vertex follows the tetrahedron it lies in, and the
entity's translation follows the cage's centre.

The physics colliders push the cage out of themselves, with friction. The cage does not push
back. A soft body has no rigid body or collider of its own, as a garment has none.

| | Rust | C++ |
|---|---|---|
| A push | `soft_body_impulse(entity, point, radius, impulse)` | the same |
| Its volume now over at rest | `soft_body_volume(entity)` | the same |
| Its give | `soft_body_set_compliance(entity, edge, volume)` | the same |

A soft body steps on the fixed step after the physics, in entity order. A replay is identical,
and its particles' hash is in the report as `soft_bodies`.

The ragdoll playground sample has a demolition corner. A `Wrecker` strikes a clustered wall
two seconds in, and a soft crate drops and is tossed. Its C++ and Rust versions write the
same report.

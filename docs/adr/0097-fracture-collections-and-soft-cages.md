# ADR 0097: Collections fractured ahead of time, islands as bodies, and soft cages beside rapier

- **Status:** Accepted (Phase 62)
- **Date:** 2026-10-09

## Context

Phase 62 asked for destruction and soft bodies:

- meshes fractured at cook time, seeded and deterministic, with interior faces;
- bodies that break when damage exceeds a strain limit, in snapshots, saves and replication,
  rebuilding the navmesh under them;
- soft props with XPBD tetrahedra that collide with rapier.

Rapier has no fracture and no soft bodies.

## Decision

### Fracture is geometry, done once, in f64

`ackee_destruction` knows nothing of the engine. To break a closed triangle soup, it clips it
by planes and caps each cut. The kept triangles' edges on the plane are chained into rings and
triangulated by ear clipping, with holes bridged in first. Two triangles that share an edge
compute the crossing point from the edge's endpoints in the same order, so rings close exactly.
A plane within a hair of a vertex moves off it.

The patterns are cells of that clipping:

- Voronoi: bisector planes between sites scattered inside the mesh, found by its winding
  number;
- Clustered: Voronoi within Voronoi;
- Slices: random planes.

Connections come from probing just beyond each cap: whichever piece owns that point, by the
pattern's own membership rule, shares the face. A connection's strain limit is the face's area
times the strength, and more within a cluster. Everything is f64 and seeded, so a seed gives
the same collection on every machine. The cook stores the collection beside the asset, and a
loose run breaks the asset on load.

### A collection is one body of child colliders; islands become bodies

Rapier compounds already exist in the engine as child colliders attached to an ancestor's
body. So a destructible's pieces are child entities with convex hull colliders under the body
that holds them, and breaking a piece off means a new body entity and the piece entity
respawned under it.

After each physics step, broken collections regroup by union-find over the unbroken
connections, in index order:

- the anchored island keeps the original body;
- the rest get bodies with the original's velocity, plus a throw away from the blow.

Contact forces between pieces of one collection are not damage. A blow is a gameplay call
that strains connections within a radius, with the falloff measured in each body's own frame.

### Determinism, network and saves follow the state, not the bodies

The state is the per-connection damage and the broken flags. A client does not damage. It
applies the server's broken indices, sent reliably and in full to late joiners, and moves its
debris locally. Saves write the broken list into the section. Reports hash the state and the
pose of each piece's body.

Making that hold across runs exposed a physics bug: physics removed dead bodies in hash-map
order, so the order of a frame's despawns changed rapier's handles and the solver's order. It
now removes them in entity order.

### Soft bodies are their own physics

A soft body is a cage of Kuhn tetrahedra over its mesh's grid cells, with the mesh embedded
barycentrically. It is stepped with XPBD edge and volume constraints after the rigid step, and
pushed out of colliders by point projection, with friction. The coupling is one-way: rigid
bodies do not feel soft ones. The mesh is rewritten each step relative to the cage's centre,
which the entity's transform follows.

## Consequences

- ABI 1.43 adds eight calls.
- Fracture needs closed meshes. A cell of a concave mesh may hold disjoint parts, which are
  one piece with a convex hull collider that covers both.
- Breaking is server-authoritative; a client's debris is cosmetic.
- A rollback restores what broke and the soft bodies with the physics (amended 2026-10-10). A
  client that predicts the world keeps a `SimulationSnapshot` a tick: rapier's snapshot, every
  collection's state and which body each piece is on, and every soft body's particles. Restoring
  one puts the physics back, then each piece onto the body it was on (a debris body made since is
  emptied and goes; one gone since puts its pieces back on the original), then the particles.
  Breaks are still not predicted: a client applies the server's.
- Soft bodies do not push rigid bodies and are not replicated.
- Debris is despawned, not pooled, though the roadmap said pooled. A pooled body would still
  leave rapier and come back, and its pieces would still be respawned under it, so a pool saves
  only the entity; despawning keeps the solver's order a matter of entity order. Debris fades
  over the second after `debris_seconds` and keeps to a budget (64 bodies by default), the oldest
  going first.
- A static collection's scene collider is taken off it for its pieces, so the navigation mesh
  baked with the scene never saw it; activating one rebuilds the mesh under it from its pieces,
  and a break rebuilds it again (2026-10-10).
- Blows throw debris by a gameplay rule (0.03 m/s per unit of damage, at most 8 m/s), not by an
  impulse model.

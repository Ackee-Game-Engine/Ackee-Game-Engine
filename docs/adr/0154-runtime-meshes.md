# ADR 0154: Runtime meshes

- **Status:** Accepted
- **Date:** 2026-12-03
- **Builds on:** [ADR 0105](0105-asset-identity-and-the-registry.md) (assets by path),
  [ADR 0111](0111-blockout-and-level-design.md) (meshes the editor makes, saved as glTF),
  [ADR 0123](0123-generated-abi-shims.md) (the ABI's host table),
  [ADR 0153](0153-six-things-a-game-asked-for.md) (ABI 1.53)

## Context

A city builder lays roads along Bézier curves while the game runs: asphalt, lane dashes, edge
and centre lines, kerbs, raised sidewalks and junction fills, all real geometry, rebuilt while
the player drags a road. Gameplay could only spawn prefabs naming glTF files cooked ahead of
time. The renderer could upload and replace a mesh (`upload_mesh`, `replace_mesh`), but the
scripting ABI gave a module no way to hand it vertex data.

The game's figures: about 2,000 such meshes alive at once, each up to about 20,000 vertices,
and about ten rebuilt in one frame while a road is dragged, without a hitch.

## Decision

ABI 1.54 (`ACKEE_RUNTIME_MESHES_MINOR`) adds eight calls after `clock_now`. No existing entry
changes.

- `mesh_create` and `mesh_update` take positions, normals, optional UVs and colours, a
  triangle list and submeshes (runs of the indices, each wearing a material slot), as six
  slices. The host checks them (lengths agree, indices in range and whole triangles, submeshes
  inside the indices, every number finite) and refuses what fails with 0 or false. A mesh is a
  `u32` handle, never 0.
- `mesh_destroy` frees one.
- `material_create` makes a material from a versioned `AckeeMaterialDesc`: base colour (alpha
  below 1 blends), roughness, metallic, emissive, flags for double-sided and for casting no
  shadow, and a tiling texture with a UV scale (the material's texture transform).
  `material_load` makes one from a `*.material.ron` file, the same handle for the same path.
  `material_destroy` frees one.
- `mesh_spawn` spawns an entity wearing a mesh, slot `i` in `materials[i]`. `mesh_set_of`
  dresses an entity that already exists, or undresses it with mesh 0.
  `ACKEE_MESH_COLLIDER` also gives the entity a fixed triangle collider of the mesh.

**The host keeps; the engine uploads.** The calls only check the data and put it in a world
resource, `RuntimeMeshes`, so a module gets its handle at once. The entity is marked with
`RuntimeMeshOf`. A system after the frame's requests (`runtime_meshes`) frees what was
destroyed, then uploads everything made or changed: one GPU mesh per submesh, holding only that
submesh's vertices. A mesh with the same number of submeshes as before is replaced in place,
so the handles entities wear stay good. Then it makes the new materials. Last, it dresses each
entity whose mesh or materials changed, with the `MeshRenderer` and `MeshParts` an imported
model has, so it is drawn, lit, shadowed and culled by the same paths. Updating a mesh several
times in one frame uploads it once.

**Speed.** An imported model's upload does two things a mesh rebuilt every frame cannot pay
for. It generates MikkTSpace tangents (87 ms for 20,000 vertices on an M2) and it cuts meshlets
for the GPU-driven path (30 ms). Runtime meshes skip both. The engine computes their tangents in
one linear pass (`ackee_asset::fast_tangents`, about 1 ms, the same as MikkTSpace on smooth
surfaces). It uploads them with `Renderer::upload_dynamic_mesh` and `replace_dynamic_mesh`,
which draw on the vertex path as skinned meshes do. A mesh of one submesh is moved to the
renderer, not copied.

Measured headless on an M2 with the dev profile (the workspace builds at opt-level 1): 1,990
meshes of 1,024 vertices and 10 of 20,164 drew at 32 ms a frame. Rebuilding the ten every frame
added about 24 ms of engine time, down from about 1,100 ms before the two skips. That is
about 2.4 ms for each 20,000-vertex mesh. A release build has not been measured.

**Memory.** A mesh's vertex data is dropped once it is on the GPU. 2,000 meshes of 20,000
vertices kept on the CPU as well would be about 2 GB. Only a mesh some entity wants a collider
of keeps its triangles, from its next change on.

**Ownership.** Meshes and materials are the world's, not the entities'. A despawn takes the
drawing off the entity before the engine gives back its materials, so it never frees a runtime
material another entity still wears. Dressing an entity that wore a prefab's model gives that
model's materials back first.

**Headless.** Without a renderer nothing is uploaded or drawn, and colliders are made all the
same. Screenshot and replay runs have a renderer.

**A spawn's transform.** `mesh_spawn` makes the entity at once, with no request at the end of
the frame, so `set_transform` in the same frame takes. The same fix is made for prefab spawns:
a prefab is now attached at the transform its entity has when the frame's requests run, not
the one it was spawned with. A transform set in the spawn frame used to be overwritten.

**Graphs.** Graphs get no nodes for these calls. A mesh is arrays built in a loop.

## Consequences

- A module can build, update and remove geometry, and give it to ordinary entities.
- The SDKs add `MeshData`, `Submesh`, `MeshHandle`, `MaterialRef`, `RuntimeMaterial` and
  `MeshFlags`, and the calls on `Context` and `ackee::Component`.
- Rebuilding ten meshes of 20,000 vertices in one frame costs about 24 ms in a dev build. The
  next steps, if a release build still shows a hitch, are uploading on a worker thread and
  re-uploading only the vertex range that changed.
- Not done: per-instance batching of many small runtime meshes into one draw, and a UV scale
  for materials loaded from files (they carry their own). Each runtime mesh is its own draw,
  as each imported model is.

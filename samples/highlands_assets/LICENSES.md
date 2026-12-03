# The highlands sample's assets

Every asset here is CC0 (public domain dedication) or made by the engine's own tools:

- `terrain/*.ron` — the generator graph, rivers, road, river water, rules and scatter, written
  or traced for this sample (CC0). The tiles and the biome map are not committed; the cook and
  the player build them from these, and the road's mesh is laid along its spline when the level
  loads.
- `models/pine.glb`, `pine_far.glb`, `fern.glb` and `textures/heather.png` — made from code by
  `cargo run --release -p ackee_terragen --example make_highlands_assets` (CC0).
- `models/robot.gltf`, `models/grass_tuft*.gltf`, `textures/grass.png`, `dirt.png`, `rock.png` —
  copied from the terrain sample (`samples/terrain_assets`). The robot is still there, where its
  licence is recorded; the grass tufts and the three textures are the ones
  `make_terrain_assets` generated for it before Phase 71 replaced its art (CC0).
- `level.ron`, `input.ron`, `foliage/*.foliage.ron` and `replays/walk.ron` — written for this
  sample (CC0).

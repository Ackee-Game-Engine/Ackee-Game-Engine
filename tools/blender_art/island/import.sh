#!/usr/bin/env bash
# Brings the island's exported models into samples/terrain_assets/models through the engine's own
# import pipeline (Phase 24), recording each model's source, its hash and its settings in a
# `<model>.glb.model.ron` beside it.
#
#   bash tools/blender_art/island/import.sh [path/to/ackee]
#
# Run from the repository root after `build.py` has written tools/blender_art/island/export.
# The rocks and cliffs take the sample's own `island_prop` preset
# (samples/terrain_assets/import_presets), which adds two generated levels of detail; the
# plants have levels made by hand in Blender (a foliage layer names each level's file), and the
# jetty, the lighthouse, the ruin and the driftwood take Blender's glTF as it comes
# (`blender_gltf`).
set -euo pipefail

ackee=${1:-${CARGO_TARGET_DIR:-target}/debug/ackee}
src=tools/blender_art/island/export
into=samples/terrain_assets/models
root=samples/terrain_assets

props=(rock_a rock_b rock_c rock_flat cliff_a cliff_b)
plain=(boulder palm palm_mid palm_far bush bush_far grass_tuft grass_tuft_far jetty
    driftwood_0 driftwood_1 lighthouse_tower lighthouse_iron lighthouse_glass ruin)

mkdir -p "$into"
for name in "${props[@]}"; do
    "$ackee" import "$src/$name.glb" --into "$into" --preset island_prop --asset-root "$root" \
        --overwrite >/dev/null
    echo "imported $name (with levels of detail)"
done
for name in "${plain[@]}"; do
    "$ackee" import "$src/$name.glb" --into "$into" --preset blender_gltf --asset-root "$root" \
        --overwrite >/dev/null
    echo "imported $name"
done

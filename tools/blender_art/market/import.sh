#!/usr/bin/env bash
# Brings the night market's exported models into samples/lights_assets/models through the
# engine's own import pipeline (Phase 24), recording each model's source, its hash and its
# settings in a `<model>.glb.model.ron` beside it.
#
#   bash tools/blender_art/market/import.sh [path/to/ackee]
#
# Run from the repository root after `build.py` has written tools/blender_art/market/export.
# The props the square has hundreds of (the lanterns, the crates and the produce) take the sample's
# own `market_prop` preset (samples/lights_assets/import_presets), which adds two generated
# levels of detail; the rest take Blender's glTF as it comes (`blender_gltf`).
set -euo pipefail

ackee=${1:-${CARGO_TARGET_DIR:-target}/debug/ackee}
src=tools/blender_art/market/export
into=samples/lights_assets/models
root=samples/lights_assets

props=(lantern crates produce)
plain=(stall_frame stall_awning grill stall_lamp cables festoon signboard street)

mkdir -p "$into"
for name in "${props[@]}"; do
    "$ackee" import "$src/$name.glb" --into "$into" --preset market_prop --asset-root "$root" \
        --overwrite >/dev/null
    echo "imported $name (with levels of detail)"
done
for name in "${plain[@]}"; do
    "$ackee" import "$src/$name.glb" --into "$into" --preset blender_gltf --asset-root "$root" \
        --overwrite >/dev/null
    echo "imported $name"
done

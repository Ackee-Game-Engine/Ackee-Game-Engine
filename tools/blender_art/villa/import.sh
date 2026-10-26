#!/usr/bin/env bash
# Brings the villa's exported models into samples/villa_assets/models through the engine's own
# import pipeline (Phase 24), recording each model's source, its hash and its settings in a
# `<model>.glb.model.ron` beside it.
#
#   bash tools/blender_art/villa/import.sh [path/to/ackee]
#
# Run from the repository root after `build.py` has written tools/blender_art/villa/export.
# The architecture takes Blender's glTF as it comes (`blender_gltf`); the stonework (the column and
# the statues) and the props take the sample's own `villa_prop` preset
# (samples/villa_assets/import_presets), which adds two generated levels of detail.
set -euo pipefail

ackee=${1:-${CARGO_TARGET_DIR:-target}/debug/ackee}
src=tools/blender_art/villa/export
into=samples/villa_assets/models
root=samples/villa_assets

architecture=(villa_plaster villa_stone villa_roof villa_paving villa_terrazzo villa_fresco_wall
    villa_fresco_dome villa_doors villa_shutters villa_lawn villa_gravel villa_oculus)
props=(column statue_a statue_b statue_c cabinet armillary armillary_stand decanter bowl sofa
    candelabrum table cypress)

mkdir -p "$into"
for name in "${architecture[@]}"; do
    "$ackee" import "$src/$name.glb" --into "$into" --preset blender_gltf --asset-root "$root" \
        --overwrite >/dev/null
    echo "imported $name"
done
for name in "${props[@]}"; do
    "$ackee" import "$src/$name.glb" --into "$into" --preset villa_prop --asset-root "$root" \
        --overwrite >/dev/null
    echo "imported $name (with levels of detail)"
done

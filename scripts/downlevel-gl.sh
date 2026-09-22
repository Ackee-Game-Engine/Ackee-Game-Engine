#!/usr/bin/env bash
# Renders samples on the Downlevel tier through wgpu's GL backend with Mesa's llvmpipe
# software rasterizer, in C++ and Rust, and requires identical screenshots (and reports, for
# samples that play out a replay). Linux only (run through WSL on Windows by
# scripts/ci-local.sh downlevel-gl).
#
# Usage: scripts/downlevel-gl.sh [output-dir] [sample ...]
#
# With no samples, runs every sample in SAMPLES below. Each sample runs for its own frame
# count: llvmpipe is a software rasterizer, so these are far shorter than the counts
# samples/parity.toml uses on a GPU.
#
# Needs Mesa's EGL and llvmpipe (libegl-mesa0, libgl1-mesa-dri), a Rust toolchain, CMake and a
# C++20 compiler. CARGO_TARGET_DIR is honoured; keep it on a Linux filesystem under WSL.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=${1:-${CARGO_TARGET_DIR:-target}/downlevel-gl}
shift || true
target=${CARGO_TARGET_DIR:-target}

# Every sample this script can run, with the frames it renders and the replay it plays.
# The villa is here for the tier split Phase 19 made: it is the sample whose analytic fog, PCF
# and wrapped lighting stand in for a froxel volume, PCSS and a screen-space blur, and it has
# no replay because it drives itself from the elapsed time.
#
# The seasons island is **not** here, and not because of anything Phase 21 did. wgpu-hal's GL
# backend numbers texture units across every bind group at once, whatever stage each binding
# belongs to, and its table is sixteen long; the forward pipeline with a morph group bound is
# 9 + 7 + 1 = 17, so creating it panics with `index out of bounds: the len is 16 but the index
# is 16`. Seasons is the only Downlevel sample with a blendshape character in it (Isla), so it
# is the only one that reaches that pipeline, and the limit is in wgpu-hal rather than in
# anything here. `lights`, `terrain` and `villa` still cover the Downlevel tier on GL.
SAMPLES=(lights terrain villa)
# `seasons` keeps its row so it can still be named on the command line -- 120 frames are two
# seconds, which at sixty times is two hours of the day, enough for the sun to move and for the
# first preset change -- but it is not in SAMPLES and a plain run does not reach it.
declare -A FRAMES=([lights]=60 [terrain]=45 [villa]=60 [seasons]=120)
declare -A REPLAYS=([terrain]=samples/terrain_assets/replays/walk.ron [seasons]=samples/seasons_assets/replays/day.ron)

samples=("$@")
if [[ ${#samples[@]} -eq 0 ]]; then
    samples=("${SAMPLES[@]}")
fi
for sample in "${samples[@]}"; do
    if [[ -z ${FRAMES[$sample]:-} ]]; then
        echo "unknown sample: $sample (samples: ${SAMPLES[*]})"
        exit 2
    fi
done

mkdir -p "$out"
cargo build -p ackee_cli -p ackee_player

# A C++ module builds in its project's `build` directory. Build a copy of each project
# instead, so a checkout shared with Windows (WSL) keeps its own CMake cache; the copy reaches
# the assets and the SDK through links at the same relative paths.
mirror="$out/mirror"
rm -rf "$mirror"
mkdir -p "$mirror/samples"
ln -s "$root/sdk" "$mirror/sdk"
for sample in "${samples[@]}"; do
    mkdir -p "$mirror/samples/${sample}_cpp"
    cp -r "samples/${sample}_cpp/CMakeLists.txt" "samples/${sample}_cpp/ackee.toml" \
        "samples/${sample}_cpp/src" "$mirror/samples/${sample}_cpp/"
    ln -s "$root/samples/${sample}_assets" "$mirror/samples/${sample}_assets"
done

export WGPU_BACKEND=gl
export ACKEE_RENDER_TIER=downlevel
export LIBGL_ALWAYS_SOFTWARE=1
export GALLIUM_DRIVER=llvmpipe
for sample in "${samples[@]}"; do
    declare -A projects=([cpp]="$mirror/samples/${sample}_cpp" [rust]=samples/${sample}_rust)
    replay=${REPLAYS[$sample]:-}
    for language in cpp rust; do
        log="$out/${sample}_$language.log"
        arguments=(--mute --no-hot-reload --frames "${FRAMES[$sample]}"
            --screenshot "$out/${sample}_$language.png")
        if [[ -n $replay ]]; then
            arguments+=(--replay "$root/$replay" --report "$out/${sample}_$language.json")
        fi
        "$target/debug/ackee" run "${projects[$language]}" "${arguments[@]}" >"$log" 2>&1 || {
            tail -30 "$log"
            exit 1
        }
        # The renderer logs the adapter, backend and tier it started with.
        line=$(grep "renderer initialized" "$log" | sed 's/\x1b\[[0-9;]*m//g')
        echo "$sample, $language: $line"
        if [[ $line != *llvmpipe* || $line != *backend=Gl* || $line != *downlevel* ]]; then
            echo "error: expected llvmpipe through GL on the Downlevel tier"
            exit 1
        fi
    done
    cmp "$out/${sample}_cpp.png" "$out/${sample}_rust.png"
    if [[ -n $replay ]]; then
        cmp "$out/${sample}_cpp.json" "$out/${sample}_rust.json"
    fi
    echo "$sample renders identically in C++ and Rust on llvmpipe (GL, Downlevel tier)"
done
echo "done: $out"

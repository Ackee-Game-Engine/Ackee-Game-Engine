#!/usr/bin/env bash
# Renders samples on the Downlevel tier through wgpu's GL backend with Mesa's llvmpipe software
# rasterizer, in C++ and Rust, and requires identical screenshots and reports. Linux only (run
# through WSL on Windows by scripts/ci-local.sh downlevel-gl).
#
# Usage: scripts/downlevel-gl.sh [output-dir] [sample...]
#
# Samples default to the ones below: the night market (clustered lights, shadows, image-based
# lighting) and the island (terrain, streaming and foliage, with its walk replayed).
#
# Needs Mesa's EGL and llvmpipe (libegl-mesa0, libgl1-mesa-dri), a Rust toolchain, CMake and a
# C++20 compiler. CARGO_TARGET_DIR is honoured; keep it on a Linux filesystem under WSL.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=${1:-${CARGO_TARGET_DIR:-target}/downlevel-gl}
shift || true
samples=("$@")
if [[ ${#samples[@]} -eq 0 ]]; then
    samples=(lights terrain)
fi
mkdir -p "$out"
target=${CARGO_TARGET_DIR:-target}

# Frames to render, and the recorded input to replay, per sample. llvmpipe draws a frame in
# about a second, so these stay small.
declare -A frames=([lights]=60 [terrain]=60)
declare -A replays=([terrain]=samples/terrain_assets/replays/walk.ron)

cargo build -p ackee_cli -p ackee_player

# The C++ module builds in its project's `build` directory. Build a copy of the project instead,
# so a checkout shared with Windows (WSL) keeps its own CMake cache; the copy reaches the assets
# and the SDK through links at the same relative paths.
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
    declare -A projects=([cpp]="$mirror/samples/${sample}_cpp" [rust]="samples/${sample}_rust")
    replay=${replays[$sample]:-}
    for language in cpp rust; do
        # `_downlevel_` in the name, so these don't land on the Full tier's parity screenshots
        # when both end up in one directory.
        log="$out/${sample}_downlevel_$language.log"
        arguments=(run "${projects[$language]}" --mute --no-hot-reload --frames "${frames[$sample]}"
            --screenshot "$out/${sample}_downlevel_$language.png"
            --report "$out/${sample}_downlevel_$language.json")
        if [[ -n $replay ]]; then
            arguments+=(--replay "$root/$replay")
        fi
        "$target/debug/ackee" "${arguments[@]}" >"$log" 2>&1 || {
            tail -30 "$log"
            exit 1
        }
        # The renderer logs the adapter, backend and tier it started with.
        line=$(grep "renderer initialized" "$log" | sed 's/\x1b\[[0-9;]*m//g')
        echo "$sample $language: $line"
        if [[ $line != *llvmpipe* || $line != *backend=Gl* || $line != *downlevel* ]]; then
            echo "error: expected llvmpipe through GL on the Downlevel tier"
            exit 1
        fi
    done
    cmp "$out/${sample}_downlevel_cpp.png" "$out/${sample}_downlevel_rust.png"
    cmp "$out/${sample}_downlevel_cpp.json" "$out/${sample}_downlevel_rust.json"
    echo "the $sample sample renders identically in C++ and Rust on llvmpipe (GL, Downlevel tier)"
done
echo "downlevel-gl: ${#samples[@]} sample(s) match: $out"

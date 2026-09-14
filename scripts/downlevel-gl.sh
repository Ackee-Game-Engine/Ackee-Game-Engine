#!/usr/bin/env bash
# Renders the lights sample on the Downlevel tier through wgpu's GL backend with Mesa's llvmpipe
# software rasterizer, in C++ and Rust, and requires identical screenshots. Linux only (run
# through WSL on Windows by scripts/ci-local.sh downlevel-gl).
#
# Usage: scripts/downlevel-gl.sh [output-dir]
#
# Needs Mesa's EGL and llvmpipe (libegl-mesa0, libgl1-mesa-dri), a Rust toolchain, CMake and a
# C++20 compiler. CARGO_TARGET_DIR is honoured; keep it on a Linux filesystem under WSL.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=${1:-${CARGO_TARGET_DIR:-target}/downlevel-gl}
mkdir -p "$out"
target=${CARGO_TARGET_DIR:-target}

cargo build -p ackee_cli -p ackee_player

# The C++ module builds in its project's `build` directory. Build a copy of the project instead,
# so a checkout shared with Windows (WSL) keeps its own CMake cache; the copy reaches the assets
# and the SDK through links at the same relative paths.
mirror="$out/mirror"
rm -rf "$mirror"
mkdir -p "$mirror/samples/lights_cpp"
cp -r samples/lights_cpp/CMakeLists.txt samples/lights_cpp/ackee.toml samples/lights_cpp/src \
    "$mirror/samples/lights_cpp/"
ln -s "$root/samples/lights_assets" "$mirror/samples/lights_assets"
ln -s "$root/sdk" "$mirror/sdk"
declare -A projects=([cpp]="$mirror/samples/lights_cpp" [rust]=samples/lights_rust)

export WGPU_BACKEND=gl
export ACKEE_RENDER_TIER=downlevel
export LIBGL_ALWAYS_SOFTWARE=1
export GALLIUM_DRIVER=llvmpipe
for language in cpp rust; do
    log="$out/lights_$language.log"
    "$target/debug/ackee" run "${projects[$language]}" --mute --no-hot-reload --frames 60 \
        --screenshot "$out/lights_$language.png" >"$log" 2>&1 || {
        tail -30 "$log"
        exit 1
    }
    # The renderer logs the adapter, backend and tier it started with.
    line=$(grep "renderer initialized" "$log" | sed 's/\x1b\[[0-9;]*m//g')
    echo "$language: $line"
    if [[ $line != *llvmpipe* || $line != *backend=Gl* || $line != *downlevel* ]]; then
        echo "error: expected llvmpipe through GL on the Downlevel tier"
        exit 1
    fi
done
cmp "$out/lights_cpp.png" "$out/lights_rust.png"
echo "the lights sample renders identically in C++ and Rust on llvmpipe (GL, Downlevel tier): $out"

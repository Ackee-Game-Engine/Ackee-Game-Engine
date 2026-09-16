#!/usr/bin/env bash
# Runs the checks from .github/workflows/ci.yml on this machine.
#
# Usage: scripts/ci-local.sh [step ...]
#
# Without arguments, runs every step. Steps:
#   editions      Rust edition guard (and that it rejects an edition 2021 crate)
#   fmt           cargo fmt --check
#   clippy        clippy on stable, the whole workspace
#   clippy-msrv   clippy on Rust 1.96 (the engine's minimum), the whole workspace
#   test          tests on stable, with GPU and C++ tests required
#   test-msrv     tests on Rust 1.96
#   parity        the spinning cube, `ackee parity` (every sample in samples/parity.toml
#                 in C++ and Rust, dynamic and packaged), and editor screenshots
#   determinism   physics snapshot/restore and the deterministic world hash (debug and
#                 release), and the player built with deterministic physics
#   miri          Miri (strict provenance) on ackee_core, ackee_ecs and ackee_reflect
#   book          mdBook build
#   cpp-sdk       the C++ SDK in C++20 and C++23 with modules (MSVC on Windows; the
#                 default compiler elsewhere), warnings as errors, with ctest
#   cpp-sdk-linux the C++ SDK with GCC 13, GCC 14 and Clang 18 in C++20/23/26
#                 (scripts/cpp-sdk-matrix.sh; through WSL on Windows)
#   wasm-check    `cargo check --target wasm32-unknown-unknown` for the web player and the
#                 runtime crates it needs (with and without deterministic physics)
#   web-build     packages a sample for the web (needs wasm-bindgen-cli) and checks the binary
#                 against the 15 MB raw / 5 MB brotli budget
#   downlevel-gl  the lights sample in C++ and Rust on the Downlevel tier through wgpu's GL
#                 backend and Mesa llvmpipe (scripts/downlevel-gl.sh; through WSL on Windows)
#
# Logs and screenshots go to target/ci-local/ (override with ACKEE_CI_OUT). The script
# runs every requested step and exits non-zero if any failed.
#
# Needs: rustup with the stable, 1.96 and nightly (miri) toolchains and the
# wasm32-unknown-unknown target; CMake and Ninja; mdbook; jq; on Windows, Visual Studio or
# its Build Tools, and WSL with g++-13, g++-14, clang-18, clang-tools-18, cmake and
# ninja-build, plus Rust, CMake and Mesa's EGL and llvmpipe for downlevel-gl. The Rust jobs on
# Linux and macOS need those machines.
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=${ACKEE_CI_OUT:-target/ci-local}
mkdir -p "$out"
out=$(cd "$out" && pwd)

export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export ACKEE_REQUIRE_GPU=1
export ACKEE_REQUIRE_CPP=1

all_steps=(editions fmt clippy clippy-msrv test test-msrv parity determinism miri book cpp-sdk cpp-sdk-linux wasm-check web-build downlevel-gl)
steps=("$@")
if [[ ${#steps[@]} -eq 0 ]]; then
    steps=("${all_steps[@]}")
fi

is_windows() {
    case "$(uname -s)" in
        MINGW* | MSYS* | CYGWIN*) return 0 ;;
        *) return 1 ;;
    esac
}

exe() {
    if is_windows; then echo "$1.exe"; else echo "$1"; fi
}

step_editions() {
    bash scripts/check-rust-editions.sh || return 1
    local manifest=crates/ackee_core/Cargo.toml
    cp "$manifest" "$out/ackee_core.Cargo.toml.bak"
    sed -i 's/^edition.workspace = true\r\?$/edition = "2021"/' "$manifest"
    local accepted=0
    bash scripts/check-rust-editions.sh && accepted=1
    cp "$out/ackee_core.Cargo.toml.bak" "$manifest"
    if [[ $accepted -eq 1 ]]; then
        echo "error: the edition guard accepted an edition 2021 crate"
        return 1
    fi
}

step_fmt() {
    cargo fmt --all --check
}

step_clippy() {
    cargo clippy --workspace --all-targets -- -D warnings
}

step_clippy_msrv() {
    RUSTUP_TOOLCHAIN=1.96 cargo clippy --workspace --all-targets -- -D warnings
}

# The CLI's package test runs `ackee_player` from the target directory when it exists, so
# build it first: a player left over from an older build would load modules of another ABI.
step_test() {
    cargo build -p ackee_player -p ackee_cli || return 1
    ACKEE_TEST_OUTPUT="$out" cargo test --workspace --no-fail-fast
}

step_test_msrv() {
    RUSTUP_TOOLCHAIN=1.96 cargo build -p ackee_player -p ackee_cli || return 1
    RUSTUP_TOOLCHAIN=1.96 cargo test --workspace --no-fail-fast
}

step_parity() {
    set -e
    local ackee
    ackee=target/debug/$(exe ackee)
    cargo run -p ackee_player --example spinning_cube -- --frames 30 --screenshot "$out/spinning_cube.png"
    cargo build -p ackee_cli -p ackee_player -p ackee_editor

    # Every sample in samples/parity.toml, in C++ and Rust, dynamic and packaged.
    "$ackee" parity --out "$out"

    "$ackee" edit samples/demo_rust --screenshot "$out/editor_rust.png" --select Player
    "$ackee" edit samples/demo_cpp --screenshot "$out/editor_cpp.png" --select GameManager
}

# The reference hash in crates/ackee_physics/tests/determinism.rs must match on every
# platform; the hash this machine computed is written to $out/determinism-hash.txt.
step_determinism() {
    set -e
    cargo clippy -p ackee_player --features deterministic -- -D warnings
    ACKEE_DETERMINISM_OUT="$out/determinism-hash.txt" \
        cargo test -p ackee_physics --features deterministic --test determinism
    cargo test --release -p ackee_physics --features deterministic --test determinism
}

step_wasm_check() {
    set -e
    if ! rustup target list --installed | grep -q '^wasm32-unknown-unknown$'; then
        echo "the wasm32-unknown-unknown target is not installed: rustup target add wasm32-unknown-unknown"
        return 1
    fi
    # The whole player, which pulls in every runtime crate the web needs.
    cargo check --target wasm32-unknown-unknown -p ackee_player
    cargo check --target wasm32-unknown-unknown -p ackee_physics --features deterministic
    cargo check --target wasm32-unknown-unknown -p ackee_vfs --no-default-features
    # The browser transports, which replace the UDP one.
    cargo check --target wasm32-unknown-unknown -p ackee_net --no-default-features --features web
    cargo check --target wasm32-unknown-unknown -p ackee_terrain -p ackee_ragdoll -p ackee_bake
}

# Packages a sample for the web end to end (cargo, wasm-bindgen, the page) and checks the
# binary against the size budget: 15 MB raw and 5 MB brotli-compressed.
step_web_build() {
    set -e
    local sample=${ACKEE_WEB_SAMPLE:-samples/blaster_rust}
    local name
    name=$(basename "$sample")
    if ! command -v wasm-bindgen >/dev/null; then
        local version
        version=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p;q;}' Cargo.lock)
        echo "wasm-bindgen is not installed: cargo install wasm-bindgen-cli --version $version"
        return 1
    fi
    cargo build -p ackee_cli -p ackee_player
    local dist="$out/web/$name"
    rm -rf "$dist"
    "$(exe target/debug/ackee)" package "$sample" --target web --out "$dist"

    local wasm="$dist/${name}_bg.wasm"
    local raw
    raw=$(wc -c < "$wasm")
    echo "  $wasm: $((raw / 1024)) KB raw"
    if (( raw > 15 * 1024 * 1024 )); then
        echo "the web binary is over the 15 MB budget"
        return 1
    fi
    if command -v brotli >/dev/null; then
        local compressed
        compressed=$(brotli -q 11 -c "$wasm" | wc -c)
        echo "  $((compressed / 1024)) KB brotli"
        if (( compressed > 5 * 1024 * 1024 )); then
            echo "the web binary is over the 5 MB compressed budget"
            return 1
        fi
    else
        echo "  (install brotli to check the compressed budget)"
    fi
    for file in index.html "$name.js" "$name.ackpak" game.toml; do
        [[ -f "$dist/$file" ]] || { echo "the web build has no $file"; return 1; }
    done
}

# The Linux C++ compilers from CI (GCC 13, GCC 14 and Clang 18, C++20 to C++26) through
# scripts/cpp-sdk-matrix.sh: natively on Linux, in WSL (`ACKEE_WSL_DISTRO`, default Ubuntu)
# on Windows.
step_cpp_sdk_linux() {
    if ! is_windows; then
        bash scripts/cpp-sdk-matrix.sh
        return
    fi
    local distro=${ACKEE_WSL_DISTRO:-Ubuntu}
    local wsl_root
    wsl_root=$(MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- wslpath -a "$(cygpath -m "$root")" | tr -d '\r')
    if [[ -z $wsl_root ]]; then
        echo "WSL distribution '$distro' is not available (set ACKEE_WSL_DISTRO)"
        return 1
    fi
    MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- bash "$wsl_root/scripts/cpp-sdk-matrix.sh" | tr -d '\r'
}

# The lights sample on llvmpipe (scripts/downlevel-gl.sh): natively on Linux, in WSL on Windows,
# where it builds into its own target directory on the Linux filesystem (`ACKEE_WSL_TARGET`,
# default ~/ackee-ci-target) instead of sharing Windows' build output.
step_downlevel_gl() {
    if ! is_windows; then
        bash scripts/downlevel-gl.sh "$out/downlevel-gl"
        return
    fi
    local distro=${ACKEE_WSL_DISTRO:-Ubuntu}
    local wsl_root wsl_out
    wsl_root=$(MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- wslpath -a "$(cygpath -m "$root")" | tr -d '\r')
    wsl_out=$(MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- wslpath -a "$(cygpath -m "$out")" | tr -d '\r')
    if [[ -z $wsl_root ]]; then
        echo "WSL distribution '$distro' is not available (set ACKEE_WSL_DISTRO)"
        return 1
    fi
    local target=${ACKEE_WSL_TARGET:-'$HOME/ackee-ci-target'}
    MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- bash -lc \
        "export CARGO_TARGET_DIR=\"$target\" CARGO_PROFILE_DEV_DEBUG=line-tables-only && cd '$wsl_root' && bash scripts/downlevel-gl.sh /tmp/ackee-downlevel-gl && cp /tmp/ackee-downlevel-gl/lights_* '$wsl_out/'" |
        tr -d '\r'
}

step_miri() {
    RUSTUP_TOOLCHAIN=nightly MIRIFLAGS=-Zmiri-strict-provenance \
        cargo miri test -p ackee_core -p ackee_ecs -p ackee_reflect
}

step_book() {
    mdbook build docs/book
}

# Runs a command with the MSVC x64 developer environment (Windows only).
with_msvc() {
    local vswhere="/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe"
    local install
    install=$("$vswhere" -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 \
        -property installationPath | tr -d '\r')
    if [[ -z "$install" ]]; then
        echo "error: no Visual Studio installation with the C++ tools found"
        return 1
    fi
    local script="$out/msvc-step.bat"
    {
        echo "@echo off"
        echo "call \"$install\\VC\\Auxiliary\\Build\\vcvars64.bat\" >nul || exit /b 1"
        echo "$*"
    } > "$script"
    cmd.exe //c "$(cygpath -w "$script")"
}

step_cpp_sdk() {
    local std status=0
    for std in 20 23; do
        local build="$out/sdk-cxx$std" compilers=""
        rm -rf "$build"
        if is_windows; then
            build=$(cygpath -w "$build")
            compilers="-DCMAKE_C_COMPILER=cl -DCMAKE_CXX_COMPILER=cl"
        fi
        local commands="cmake -S sdk/cpp -B \"$build\" -G Ninja $compilers -DCMAKE_BUILD_TYPE=Debug -DCMAKE_CXX_STANDARD=$std -DCMAKE_CXX_STANDARD_REQUIRED=ON -DCMAKE_CXX_EXTENSIONS=OFF -DACKEE_USE_MODULES=ON -DACKEE_BUILD_TESTS=ON -DACKEE_WARNINGS_AS_ERRORS=ON && cmake --build \"$build\" && ctest --test-dir \"$build\" --output-on-failure"
        echo "--- C++$std"
        if is_windows; then
            with_msvc "$commands" || status=1
        else
            bash -c "$commands" || status=1
        fi
    done
    return $status
}

results=()
failed=0
for step in "${steps[@]}"; do
    function_name="step_${step//-/_}"
    if ! declare -F "$function_name" > /dev/null; then
        echo "unknown step: $step (steps: ${all_steps[*]})"
        exit 2
    fi
    log="$out/$step.log"
    started=$(date +%s)
    echo "=== $step (log: $log)"
    # Not inside `if`, where bash would ignore `set -e` in the step.
    ( "$function_name" ) > "$log" 2>&1
    status=$?
    if [[ $status -eq 0 ]]; then
        results+=("PASS  $step ($(($(date +%s) - started))s)")
    else
        results+=("FAIL  $step ($(($(date +%s) - started))s, see $log)")
        failed=1
    fi
    echo "${results[${#results[@]} - 1]}"
done

echo
echo "Summary:"
printf '  %s\n' "${results[@]}"
exit $failed

#!/usr/bin/env bash
# Runs the checks from .github/workflows/ci.yml on this machine.
#
# Usage: scripts/ci-local.sh [step ...]
#
# Without arguments, runs every step. Steps:
#   editions      Rust edition guard (and that it rejects an edition 2021 crate)
#   fmt           cargo fmt --check
#   clippy        clippy on stable, the whole workspace
#   clippy-msrv   clippy on Rust 1.89 (the runtime and SDK minimum), without the editor
#   clippy-editor clippy on Rust 1.96 (the editor's minimum)
#   test          tests on stable, with GPU and C++ tests required
#   test-msrv     tests on Rust 1.89, without the editor
#   parity        spinning cube, spinner, demo and Blaster C++/Rust parity, the packaged
#                 Blaster, and editor screenshots (like CI's smoke steps)
#   determinism   physics snapshot/restore and the deterministic world hash (debug and
#                 release), and the player built with deterministic physics
#   miri          Miri (strict provenance) on ackee_core, ackee_ecs and ackee_reflect
#   book          mdBook build
#   cpp-sdk       the C++ SDK in C++20 and C++23 with modules (MSVC on Windows; the
#                 default compiler elsewhere), warnings as errors, with ctest
#
# Logs and screenshots go to target/ci-local/ (override with ACKEE_CI_OUT). The script
# runs every requested step and exits non-zero if any failed.
#
# Needs: rustup with the stable, 1.89, 1.96 and nightly (miri) toolchains; CMake and
# Ninja; mdbook; jq; on Windows, Visual Studio or its Build Tools. CI also runs the C++
# SDK with GCC and Clang and the Rust jobs on Linux; those need a Linux machine.
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=${ACKEE_CI_OUT:-target/ci-local}
mkdir -p "$out"
out=$(cd "$out" && pwd)

export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export ACKEE_REQUIRE_GPU=1
export ACKEE_REQUIRE_CPP=1

all_steps=(editions fmt clippy clippy-msrv clippy-editor test test-msrv parity determinism miri book cpp-sdk)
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
    RUSTUP_TOOLCHAIN=1.89 cargo clippy --workspace --exclude ackee_editor --all-targets -- -D warnings
}

step_clippy_editor() {
    RUSTUP_TOOLCHAIN=1.96 cargo clippy -p ackee_editor --all-targets -- -D warnings
}

# The CLI's package test runs `ackee_player` from the target directory when it exists, so
# build it first: a player left over from an older build would load modules of another ABI.
step_test() {
    cargo build -p ackee_player -p ackee_cli || return 1
    ACKEE_TEST_OUTPUT="$out" cargo test --workspace --no-fail-fast
}

step_test_msrv() {
    RUSTUP_TOOLCHAIN=1.89 cargo build -p ackee_player -p ackee_cli || return 1
    RUSTUP_TOOLCHAIN=1.89 cargo test --workspace --exclude ackee_editor --no-fail-fast
}

step_parity() {
    set -e
    local ackee
    ackee=target/debug/$(exe ackee)
    cargo run -p ackee_player --example spinning_cube -- --frames 30 --screenshot "$out/spinning_cube.png"
    cargo build -p ackee_cli -p ackee_player -p ackee_editor

    "$ackee" run samples/spinner_cpp --frames 45 --screenshot "$out/spinner_cpp.png"
    "$ackee" run samples/spinner_rust --frames 45 --screenshot "$out/spinner_rust.png"
    cmp "$out/spinner_cpp.png" "$out/spinner_rust.png"

    for lang in cpp rust; do
        "$ackee" run samples/demo_$lang --mute --frames 240 \
            --replay samples/demo_assets/replays/collect.ron \
            --screenshot "$out/demo_$lang.png" --report "$out/demo_$lang.json"
    done
    cmp "$out/demo_cpp.json" "$out/demo_rust.json"
    cmp "$out/demo_cpp.png" "$out/demo_rust.png"

    for lang in cpp rust; do
        "$ackee" run samples/blaster_$lang --mute --frames 600 \
            --replay samples/blaster_assets/replays/play.ron \
            --screenshot "$out/blaster_$lang.png" --report "$out/blaster_$lang.json"
    done
    cmp "$out/blaster_cpp.json" "$out/blaster_rust.json"
    cmp "$out/blaster_cpp.png" "$out/blaster_rust.png"

    rm -rf "$out/dist"
    "$ackee" package samples/blaster_cpp --out "$out/dist/blaster_cpp"
    (
        cd "$out/dist/blaster_cpp"
        "./$(exe blaster_cpp)" --mute --frames 600 --replay "$root/samples/blaster_assets/replays/play.ron" \
            --save-dir saves --screenshot "$out/blaster_packaged.png" --report "$out/blaster_packaged.json"
    )
    cmp "$out/blaster_packaged.json" "$out/blaster_cpp.json"
    cmp "$out/blaster_packaged.png" "$out/blaster_cpp.png"

    "$ackee" edit samples/demo_rust --screenshot "$out/editor_rust.png" --select Player
    "$ackee" edit samples/demo_cpp --screenshot "$out/editor_cpp.png" --select GameManager
}

# The reference hash in crates/ackee_physics/tests/determinism.rs must match on every
# platform; the hash this machine computed is written to $out/determinism-hash.txt.
step_determinism() {
    set -e
    cargo clippy -p ackee_player --features deterministic -- -D warnings
    ACKEE_DETERMINISM_OUT="$out/determinism-hash.txt"         cargo test -p ackee_physics --features deterministic --test determinism
    cargo test --release -p ackee_physics --features deterministic --test determinism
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
    echo "${results[-1]}"
done

echo
echo "Summary:"
printf '  %s\n' "${results[@]}"
exit $failed

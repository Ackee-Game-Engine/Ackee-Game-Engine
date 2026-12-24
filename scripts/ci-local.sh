#!/usr/bin/env bash
# Runs the checks from .github/workflows/ci.yml on this machine.
#
# Usage: scripts/ci-local.sh [step ...] [--bless]
#
# Without arguments, runs every step. `--bless` makes this run's frames the `regress` step's
# baseline. Steps:
#   editions      Rust edition guard (and that it rejects an edition 2021 crate)
#   notices       licenses/*-notices.txt match Cargo.lock (scripts/third_party_notices.py)
#   unsafe        Phase 68f: no crate's count of `unsafe` blocks above its baseline without an
#                 allow-list entry naming why (scripts/count_unsafe.py, scripts/unsafe-allow.toml)
#   fmt           cargo fmt --check
#   clippy        clippy on stable, the whole workspace
#   clippy-msrv   clippy on Rust 1.97.1 (the engine's minimum), the whole workspace
#   test          tests on stable under cargo-nextest (.config/nextest.toml), plus the doc
#                 tests, with GPU and C++ tests required
#   test-msrv     the same on Rust 1.97.1
#   parity        the spinning cube, `ackee parity` (every sample in samples/parity.toml
#                 in C++ and Rust, dynamic and packaged), and editor screenshots
#   regress       Phase 33c: every parity screenshot and report against a local baseline from
#                 the last main build, byte for byte, with SSIM and mean error for any that
#                 changed (the parity step's output when it ran first, else a parity run of its
#                 own). The baseline is target/regress-baseline/<backend> (ACKEE_REGRESS_BASELINE
#                 moves it), never committed; a run with none makes it and passes, a run on main
#                 or with --bless replaces it
#   determinism  physics snapshot/restore and the deterministic world hash (debug and
#                 release), and the player built with deterministic physics
#   miri          Miri (strict provenance) on ackee_core, ackee_ecs, ackee_reflect and
#                 ackee_abi_core (the scripting ABI's shim core, Phase 68f), then Tree Borrows
#                 on ackee_core and ackee_abi_core
#   book          mdBook build
#   doc           rustdoc for the workspace with warnings as errors (broken intra-doc links)
#   cpp-sdk       the C++ SDK in C++20 and C++23 with modules (MSVC on Windows; the
#                 default compiler elsewhere), warnings as errors, with ctest
#   cpp-sdk-linux the C++ SDK with GCC 13, GCC 14 and Clang 18 in C++20/23/26
#                 (scripts/cpp-sdk-matrix.sh; through WSL on Windows)
#   wasm-check    `cargo check --target wasm32-unknown-unknown` for the runtime crates the web
#                 player needs (with and without deterministic physics)
#   downlevel-gl  the lights, terrain and villa samples in C++ and Rust on the Downlevel tier through
#                 wgpu's GL backend and Mesa llvmpipe (scripts/downlevel-gl.sh; through WSL on
#                 Windows)
#   d3d12         Windows only (Phase 28a): the renderer and upscaler tests on Direct3D 12, every
#                 parity sample on it twice (byte-identical run to run), and its frames against
#                 Vulkan's within a tolerance (SSIM and mean error; reports byte for byte), with
#                 DXC named by path (ACKEE_DXC_DIR, beside the binaries or the Windows SDK); and
#                 virtual geometry's tests again with ACKEE_MESH_SHADERS=off (Phase 28g)
#   dlss          Windows with an NVIDIA RTX GPU and STREAMLINE_SDK set: NVIDIA Streamline's files
#                 beside the tests, its C interface held to the SDK's headers, the DLSS and Ray
#                 Reconstruction suites on Vulkan and D3D12 with DLSS required
#                 (ACKEE_REQUIRE_DLSS), and DLSS Frame Generation and Reflex behind a window that
#                 comes to the front for some seconds on each (ACKEE_REQUIRE_STREAMLINE)
#   reflex        Windows with an NVIDIA GPU (ADR 0126), with Reflex required
#                 (ACKEE_REQUIRE_REFLEX) and no window shown: the low latency layer's tests
#                 against the fake driver (pacing, markers, frame generation, 2D); NVAPI on a
#                 D3D12 device with no window at all (each mode set, the sleep, the markers);
#                 then NVIDIA Reflex behind a window that is made, presented to and never
#                 shown, once on Vulkan (VK_NV_low_latency2) and once on D3D12 (NVAPI): the
#                 mode read back, the driver's sleep pacing the frames, and a latency report
#                 with whole, ordered frames. It needs no SDK: the driver's own nvapi64.dll
#                 and Vulkan extension
#   macos         macOS only (Phase 100A4), with `test` and `parity` for the rest of the macOS
#                 job: the C++ SDK with Apple clang (C++20 and C++23, modules off) and with
#                 Homebrew LLVM 18 (modules on), then the `.app` smoke run: the Blaster sample
#                 packaged with `--target macos`, started through LaunchServices as a
#                 double-click starts it, playing its recorded session to a report that must
#                 equal the plain desktop package's byte for byte
#   launcher      Phase 93: the Ackee Launcher. Its lists, model and UI kit under nextest (the
#                 pictures of every page and card state are kept in the output folder), then
#                 the launcher itself timed: its start, ten seconds left alone, and a list of
#                 500 projects scrolled (scripts/measure_launcher_start.py). An idle window that
#                 keeps drawing, or a list that scrolls slower than 16.6 ms a frame, fails
#
# Logs and screenshots go to target/ci-local/ (override with ACKEE_CI_OUT). The script
# runs every requested step and exits non-zero if any failed.
#
# Needs: rustup with the stable, 1.97.1 and nightly (miri) toolchains and the
# cargo-nextest binary (`cargo install cargo-nextest --locked`) and the
# wasm32-unknown-unknown target; CMake and Ninja; mdbook; jq; Python 3; on Windows, Visual
# Studio or its Build Tools, and WSL with g++-13, g++-14, clang-18, clang-tools-18, cmake and
# ninja-build, plus Rust, CMake, Mesa's EGL and llvmpipe and libudev-dev (gamepads) for
# downlevel-gl. The Rust jobs on Linux and macOS need those machines.
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=${ACKEE_CI_OUT:-target/ci-local}
mkdir -p "$out"
out=$(cd "$out" && pwd)

export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export ACKEE_REQUIRE_GPU=1
export ACKEE_REQUIRE_CPP=1
# The launcher's lists of projects and engines (Phase 93a) stay out of the developer's own:
# the steps run `ackee new` and `ackee edit` on projects that are gone when they finish.
export ACKEE_USER_DIR="$out/ackee-user"

all_steps=(editions notices unsafe fmt clippy clippy-msrv test test-msrv parity regress determinism miri book doc cpp-sdk cpp-sdk-linux wasm-check downlevel-gl d3d12 dlss reflex macos launcher)
steps=()
for arg in "$@"; do
    case $arg in
        --bless) export ACKEE_REGRESS_BLESS=1 ;;
        *) steps+=("$arg") ;;
    esac
done
if [[ ${#steps[@]} -eq 0 ]]; then
    steps=("${all_steps[@]}")
fi

is_macos() {
    [[ "$(uname -s)" == Darwin ]]
}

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
    # perl, not `sed -i`: BSD sed on a Mac takes `-i`'s next word for a backup suffix (100A4).
    perl -pi -e 's/^edition\.workspace = true\r?$/edition = "2021"/' "$manifest"
    local accepted=0
    bash scripts/check-rust-editions.sh && accepted=1
    cp "$out/ackee_core.Cargo.toml.bak" "$manifest"
    if [[ $accepted -eq 1 ]]; then
        echo "error: the edition guard accepted an edition 2021 crate"
        return 1
    fi
}

# The third-party notices every package carries are generated from Cargo.lock; a dependency
# change without a regenerated file would ship a game with the wrong licences.
step_notices() {
    local python=python3
    command -v python3 > /dev/null && python3 -c '' 2> /dev/null || python=python
    "$python" scripts/third_party_notices.py --check
}

# Phase 68f (ADR 0123): the scripting ABI's shims are generated, so a new call adds no `unsafe`
# block; a crate whose count rises needs an entry in scripts/unsafe-allow.toml saying why.
step_unsafe() {
    local python=python3
    command -v python3 > /dev/null && python3 -c '' 2> /dev/null || python=python
    "$python" scripts/count_unsafe.py
}

step_fmt() {
    local output status=0 package
    output=$(cargo fmt --all --check 2>&1) && return 0
    # On Windows `cargo fmt --all` hands rustfmt every crate's root files on one command line,
    # which from a deep enough checkout passes the 32,767 characters Windows allows (os error
    # 206). One workspace member at a time stays under it (jq writes CRLF on Windows).
    if [[ $output != *"os error 206"* ]]; then
        echo "$output"
        return 1
    fi
    echo "cargo fmt --all: the command line is too long here; one package at a time"
    local packages
    packages=$(cargo metadata --no-deps --format-version 1 | jq -r '.packages[].name' | tr -d '\r')
    for package in $packages; do
        cargo fmt -p "$package" --check || status=1
    done
    return $status
}

step_clippy() {
    cargo clippy --workspace --all-targets -- -D warnings
}

step_clippy_msrv() {
    RUSTUP_TOOLCHAIN=1.97.1 cargo clippy --workspace --all-targets -- -D warnings
}

# The CLI's package test runs `ackee_player` from the target directory when it exists, so
# build it first: a player left over from an older build would load modules of another ABI.
#
# Phase 30c: the tests run under cargo-nextest, every test in its own process, with the GPU
# suites in a group of their own (.config/nextest.toml) so they do not all open a device at
# once. nextest does not run doc tests, so `cargo test --doc` runs beside it. Missing nextest
# fails the step rather than falling back to `cargo test` without a word.
need_nextest() {
    if ! cargo nextest --version > /dev/null 2>&1; then
        echo "cargo-nextest is not installed: cargo install cargo-nextest --locked"
        return 1
    fi
}

step_test() {
    need_nextest || return 1
    cargo build -p ackee_player -p ackee_cli || return 1
    local status=0
    ACKEE_TEST_OUTPUT="$out" cargo nextest run --workspace --no-fail-fast || status=1
    cargo test --workspace --doc --no-fail-fast || status=1
    # Phase 28g: virtual geometry draws through mesh shaders wherever the GPU has them, so the
    # run above holds the mesh raster to the suite (and the vertex raster beside it). Again with
    # the mesh shaders taken away, as a GPU without them runs it: the vertex raster alone.
    ACKEE_MESH_SHADERS=off cargo nextest run -p ackee_render --test virtual_geometry || status=1
    return $status
}

step_test_msrv() {
    need_nextest || return 1
    RUSTUP_TOOLCHAIN=1.97.1 cargo build -p ackee_player -p ackee_cli || return 1
    local status=0
    RUSTUP_TOOLCHAIN=1.97.1 cargo nextest run --workspace --no-fail-fast || status=1
    RUSTUP_TOOLCHAIN=1.97.1 cargo test --workspace --doc --no-fail-fast || status=1
    return $status
}

step_parity() {
    set -e
    local ackee
    ackee=${CARGO_TARGET_DIR:-target}/debug/$(exe ackee)
    cargo run -p ackee_player --example spinning_cube -- --frames 30 --screenshot "$out/spinning_cube.png"
    cargo build -p ackee_cli -p ackee_player -p ackee_editor

    # Every sample in samples/parity.toml, in C++ and Rust, dynamic and packaged.
    "$ackee" parity --out "$out"

    "$ackee" edit samples/demo_rust --screenshot "$out/editor_rust.png" --select Player
    "$ackee" edit samples/demo_cpp --screenshot "$out/editor_cpp.png" --select GameManager

    # Phase 15: the same samples on one thread, and every report and screenshot compared with
    # the run above. The engine is allowed to use as many cores as it likes; it is not allowed
    # to produce a different frame because of it.
    local single="$out/threads-1"
    rm -rf "$single"
    mkdir -p "$single"
    ACKEE_THREADS=1 "$ackee" parity --out "$single"

    local differed=0
    local name
    for file in "$single"/*.json "$single"/*.png; do
        [[ -e "$file" ]] || continue
        name=$(basename "$file")
        if [[ ! -e "$out/$name" ]]; then
            echo "only the single-threaded run produced $name"
            differed=1
        elif ! cmp -s "$file" "$out/$name"; then
            echo "$name differs between ACKEE_THREADS=1 and $(nproc 2>/dev/null || echo many) threads"
            differed=1
        fi
    done
    if [[ $differed -ne 0 ]]; then
        echo "the thread count changed the output; see $single"
        return 1
    fi
    echo "every parity report and screenshot is identical on 1 thread and on many"
}

# Phase 33c: the parity samples' frames against the last main build's. Parity compares C++ with
# Rust within one run, so a change that alters both the same way passes it; this compares the
# run with a baseline kept on this machine, byte for byte, and reports the SSIM and mean error
# of anything that changed so a real change can be told from a pixel. The baseline is per
# backend and never committed: its bytes belong to this machine's driver and backend.
#
# - No baseline yet: this run becomes it, and the step passes saying so.
# - On main, or with --bless: the run is compared and reported, then becomes the baseline.
# - Otherwise: any changed frame or report fails the step; --bless accepts it.
step_regress() {
    local ackee
    ackee=${CARGO_TARGET_DIR:-target}/debug/$(exe ackee)
    local backend=${WGPU_BACKEND:-default}
    local baseline=${ACKEE_REGRESS_BASELINE:-target/regress-baseline}/$backend
    local run="$out/regress"
    local branch commit
    branch=$(git rev-parse --abbrev-ref HEAD 2> /dev/null || echo unknown)
    commit=$(git rev-parse --short HEAD 2> /dev/null || echo unknown)
    rm -rf "$run"
    mkdir -p "$run"

    # The parity step's output when it ran earlier in this invocation, else a run of its own.
    local from
    if [[ -n ${ACKEE_REGRESS_FROM:-} ]]; then
        from=$ACKEE_REGRESS_FROM
        echo "comparing the parity step's frames in $from"
    else
        from="$run/parity"
        cargo build -p ackee_cli -p ackee_player || return 1
        # A parity failure (C++ against Rust) is the parity step's to report; what it rendered
        # is still compared here.
        "$ackee" parity --out "$from" ||
            echo "ackee parity reported a failure; comparing the frames it rendered"
    fi
    # Only the parity rows' files: <row>_<language>[_packaged|_static].{png,json}.
    local row file
    for row in $(sed -n 's/^name = "\([^"]*\)".*$/\1/p' samples/parity.toml); do
        for file in "$from/${row}_"*.png "$from/${row}_"*.json; do
            [[ -e "$file" ]] && cp "$file" "$run/"
        done
    done
    local count
    count=$(find "$run" -maxdepth 1 -name '*.png' | wc -l)
    if [[ $count -eq 0 ]]; then
        echo "no parity screenshots to compare"
        return 1
    fi

    save_baseline() {
        rm -rf "$baseline"
        mkdir -p "$baseline"
        cp "$run"/*.png "$baseline/"
        cp "$run"/*.json "$baseline/" 2> /dev/null
        echo "$branch at $commit ($(git log -1 --format=%cd --date=short 2> /dev/null)), backend $backend, $count screenshots, saved $(date '+%Y-%m-%d %H:%M')" > "$baseline/BASELINE"
    }

    if [[ -z $(find "$baseline" -maxdepth 1 -name '*.png' 2> /dev/null) ]]; then
        save_baseline
        echo "no baseline yet: this run's $count screenshots ($branch at $commit, backend $backend)"
        echo "are now the baseline in $baseline; later runs are compared with them"
        return 0
    fi
    echo "baseline: $(cat "$baseline/BASELINE" 2> /dev/null || echo "$baseline")"
    echo "this run: $branch at $commit, backend $backend, $count screenshots"
    local status=0
    cargo run -q -p ackee_render --example compare_frames -- "$baseline" "$run" --identical --new-ok ||
        status=1
    if [[ -n ${ACKEE_REGRESS_BLESS:-} || $branch == main ]]; then
        save_baseline
        if [[ -n ${ACKEE_REGRESS_BLESS:-} ]]; then
            echo "--bless: this run is the baseline now"
        else
            echo "a main build: this run is the baseline now"
        fi
        return 0
    fi
    if [[ $status -ne 0 ]]; then
        echo "frames or reports changed against the baseline; look at them in $run, and accept"
        echo "them with: scripts/ci-local.sh regress --bless"
    else
        echo "every screenshot and report is identical to the baseline"
    fi
    return $status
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
    cargo check --target wasm32-unknown-unknown \
        -p ackee_core -p ackee_ecs -p ackee_reflect -p ackee_scene -p ackee_physics \
        -p ackee_render -p ackee_asset -p ackee_ragdoll -p ackee_terrain
    cargo check --target wasm32-unknown-unknown -p ackee_physics --features deterministic
    cargo check --target wasm32-unknown-unknown -p ackee_vfs --no-default-features
    cargo check --target wasm32-unknown-unknown -p ackee_net --no-default-features
    cargo check --target wasm32-unknown-unknown -p ackee_graph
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

# The Downlevel-tier samples on llvmpipe (scripts/downlevel-gl.sh): natively on Linux, in WSL on
# Windows, where they build into their own target directory on the Linux filesystem
# (`ACKEE_WSL_TARGET`, default ~/ackee-ci-target) instead of sharing Windows' build output.
step_downlevel_gl() {
    if ! is_windows; then
        bash scripts/downlevel-gl.sh "$out/downlevel-gl"
        return
    fi
    local distro=${ACKEE_WSL_DISTRO:-Ubuntu}
    local wsl_root wsl_out
    # Their own directory, as on Linux: these samples share their names with the ones the
    # parity step renders, and flattening them into $out would overwrite those.
    mkdir -p "$out/downlevel-gl"
    wsl_root=$(MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- wslpath -a "$(cygpath -m "$root")" | tr -d '\r')
    wsl_out=$(MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- wslpath -a "$(cygpath -m "$out/downlevel-gl")" | tr -d '\r')
    if [[ -z $wsl_root ]]; then
        echo "WSL distribution '$distro' is not available (set ACKEE_WSL_DISTRO)"
        return 1
    fi
    local target=${ACKEE_WSL_TARGET:-'$HOME/ackee-ci-target'}
    MSYS_NO_PATHCONV=1 wsl.exe -d "$distro" -- bash -lc \
        "export CARGO_TARGET_DIR=\"$target\" CARGO_PROFILE_DEV_DEBUG=line-tables-only && cd '$wsl_root' && bash scripts/downlevel-gl.sh /tmp/ackee-downlevel-gl && find /tmp/ackee-downlevel-gl -maxdepth 1 \( -name '*.png' -o -name '*.json' \) -exec cp -t '$wsl_out/' {} +" |
        tr -d '\r'
}

# The DXC and Agility SDK a D3D12 run uses, exported for the renderer, and `path_without_dxc`
# (global) for the one test that wants DXC's directory off PATH. Fails without a DXC.
use_dxc() {
    # DXC: ACKEE_DXC_DIR, else what scripts/fetch-dxc.ps1 put beside the tools (DXC 1.9), else
    # the Windows SDK's (1.8). The Agility SDK the same way: ACKEE_AGILITY_DIR, else a `D3D12\`
    # beside that DXC (scripts/fetch-agility.ps1), else the system's runtime.
    # Exported absolute and in Windows form: the test binaries run from their crate's directory.
    local tools dxc
    path_without_dxc=$PATH
    tools=$(cd "${CARGO_TARGET_DIR:-target}/debug" 2>/dev/null && pwd || echo .)
    if [[ -n "${ACKEE_DXC_DIR:-}" ]]; then
        dxc=$ACKEE_DXC_DIR
    elif [[ -f "$tools/dxcompiler.dll" && -f "$tools/dxil.dll" ]]; then
        dxc=$tools
    else
        dxc="/c/Program Files (x86)/Windows Kits/10/Redist/D3D/x64"
    fi
    if [[ ! -f "$dxc/dxcompiler.dll" || ! -f "$dxc/dxil.dll" ]]; then
        echo "no DXC in '$dxc': run scripts/fetch-dxc.ps1, set ACKEE_DXC_DIR or install the Windows SDK"
        return 1
    fi
    dxc=$(cygpath -u "$dxc")
    export ACKEE_DXC_DIR="$(cygpath -w "$dxc")"
    export PATH="$dxc:$PATH"
    if [[ -z "${ACKEE_AGILITY_DIR:-}" && -f "$dxc/D3D12/D3D12Core.dll" ]]; then
        export ACKEE_AGILITY_DIR="$(cygpath -w "$dxc")"
    fi
    # DXC's output kept across runs (28e): the first parity run fills the cache and the second
    # draws from it, so the byte-for-byte check below also holds cached DXIL to compiled.
    if [[ -z "${ACKEE_DXC_CACHE_DIR:-}" ]]; then
        local cache=${CARGO_TARGET_DIR:-target}/dxc-cache
        mkdir -p "$cache"
        ACKEE_DXC_CACHE_DIR=$(cygpath -w "$(cd "$cache" && pwd)")
        export ACKEE_DXC_CACHE_DIR
    fi
    echo "DXC from '$dxc'; Agility SDK from '${ACKEE_AGILITY_DIR:-the system}'; DXC cache in" \
        "'$ACKEE_DXC_CACHE_DIR'"
    # The Agility SDK's runtime validates with its own debug layer, beside it, and no other:
    # without the file these debug builds run D3D12 with nothing checking how it is used
    # (`ackee_render/tests/d3d12_validation.rs` holds that it comes on where the file is).
    if [[ -n "${ACKEE_AGILITY_DIR:-}" ]]; then
        if [[ -f "$(cygpath -u "$ACKEE_AGILITY_DIR")/D3D12/d3d12SDKLayers.dll" ]]; then
            echo "D3D12 validation: the Agility SDK's debug layer is beside its runtime"
        else
            echo "D3D12 validation: OFF, the Agility SDK has no debug layer beside its runtime" \
                "(scripts/fetch-agility.ps1 -DebugLayer)"
        fi
    fi
}

# Phase 28a: Direct3D 12 tested like Vulkan. The renderer names DXC itself (beside the binary,
# ACKEE_DXC_DIR, then the Windows SDK); the upscaler's tests make their own wgpu instances, whose
# default compiler looks on PATH, so the same directory goes there too. Parity compares C++ with
# Rust on D3D12 as it does on Vulkan; D3D12 against Vulkan is two compilers and two drivers, so
# those frames are held to a tolerance (`compare_frames`: SSIM over 8x8 luminance windows and the
# mean error in 8-bit levels) and only the reports, which the GPU must not change, byte for byte.
# A second D3D12 run must match the first byte for byte: the backend's own output is deterministic.
step_d3d12() {
    if ! is_windows; then
        echo "Direct3D 12 is Windows only; nothing to do here"
        return 0
    fi
    local ackee
    ackee=${CARGO_TARGET_DIR:-target}/debug/$(exe ackee)
    use_dxc || return 1
    cargo build -p ackee_cli -p ackee_player || return 1

    local status=0
    mkdir -p "$out/d3d12-tests"
    # Among them `meshlets_d3d12` and `virtual_geometry_d3d12` (Phase 28g), which name DXC
    # themselves and hold the mesh shaders' frames to Vulkan's.
    WGPU_BACKEND=dx12 ACKEE_TEST_OUTPUT="$out/d3d12-tests" \
        cargo nextest run -p ackee_render -p ackee_upscale --no-fail-fast \
        -E 'not binary(d3d12_compiler)' || status=1
    # Except the one test that holds the renderer to finding DXC by name with its directory off
    # PATH (Phase 28b), which the upscaler's own instances above need it on.
    PATH=$path_without_dxc WGPU_BACKEND=dx12 \
        cargo nextest run -p ackee_render --test d3d12_compiler || status=1
    # Virtual geometry's vertex raster on D3D12, as a GPU without mesh shaders draws it.
    WGPU_BACKEND=dx12 ACKEE_MESH_SHADERS=off cargo nextest run -p ackee_render --test virtual_geometry ||
        status=1

    local d3d12="$out/d3d12" again="$out/d3d12-again" vulkan="$out/d3d12-vulkan"
    rm -rf "$d3d12" "$again" "$vulkan"
    mkdir -p "$d3d12" "$again" "$vulkan"
    WGPU_BACKEND=dx12 "$ackee" parity --out "$d3d12" || status=1
    WGPU_BACKEND=dx12 "$ackee" parity --out "$again" || status=1
    WGPU_BACKEND=vulkan "$ackee" parity --out "$vulkan" || status=1
    echo "--- D3D12 against itself"
    cargo run -q -p ackee_render --example compare_frames -- "$d3d12" "$again" --identical ||
        status=1
    echo "--- D3D12 against Vulkan"
    cargo run -q -p ackee_render --example compare_frames -- "$vulkan" "$d3d12" || status=1
    return $status
}

# DLSS and Reflex through NVIDIA Streamline (Phases 22 and 117), tested where the other steps skip
# them: NVIDIA's files go into the profile directory (scripts/fetch-dlss.ps1), where the tests look
# for them, and the suites run with `ACKEE_REQUIRE_DLSS=1`, so a machine that should run DLSS and
# does not is a failure rather than a skip. Both backends: the tests name Vulkan and D3D12
# themselves. NVIDIA generates frames only for the window in front, so the last test shows one and
# says so where something else keeps the front. Needs an NVIDIA RTX GPU.
step_dlss() {
    if ! is_windows; then
        echo "NVIDIA Streamline is for Windows; nothing to do"
        return 0
    fi
    if [[ -z "${STREAMLINE_SDK:-}" ]]; then
        echo "STREAMLINE_SDK is not set: point it at an unpacked release of NVIDIA's Streamline SDK"
        echo "(https://github.com/NVIDIA-RTX/Streamline/releases)"
        return 1
    fi
    need_nextest || return 1
    use_dxc || return 1
    local debug=${CARGO_TARGET_DIR:-target}/debug shell=pwsh
    command -v pwsh > /dev/null || shell=powershell.exe
    "$shell" -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-dlss.ps1 \
        -Destination "$(cygpath -w "$debug")" || return 1
    cargo build -p ackee_cli -p ackee_player || return 1
    local status=0
    export ACKEE_REQUIRE_DLSS=1
    cargo nextest run -p ackee_streamline --no-fail-fast || status=1
    ACKEE_TEST_OUTPUT="$out" cargo nextest run -p ackee_upscale --no-fail-fast || status=1
    ACKEE_TEST_OUTPUT="$out" cargo nextest run -p ackee_render --no-fail-fast \
        --test upscaling --test ray_reconstruction || status=1
    ACKEE_TEST_OUTPUT="$out" cargo nextest run -p ackee_editor --test screenshot --no-fail-fast \
        -E 'test(upscaling)' || status=1
    local backend
    for backend in vulkan dx12; do
        echo "--- DLSS Frame Generation and Reflex behind a window on $backend"
        ACKEE_REQUIRE_STREAMLINE=1 WGPU_BACKEND=$backend \
            cargo test -p ackee_engine --test streamline -- --ignored || status=1
    done
    return $status
}

# NVIDIA Reflex (ADR 0126). Nothing here puts a window on the screen: NVAPI's test takes a
# D3D12 device alone, and the test that needs a swapchain makes its window and never shows it.
# That one is its own program (a window's event loop wants the main thread), so it runs under
# `cargo test` with `--ignored`, one backend at a time; everything else is under nextest.
step_reflex() {
    if ! is_windows; then
        echo "NVIDIA Reflex is driven on Windows (Vulkan and D3D12) here; nothing to do"
        return 0
    fi
    need_nextest || return 1
    use_dxc || return 1
    local status=0
    export ACKEE_REQUIRE_REFLEX=1
    cargo nextest run -p ackee_render --no-fail-fast --lib -E 'test(low_latency)' || status=1
    cargo nextest run -p ackee_render --no-fail-fast --test low_latency || status=1
    WGPU_BACKEND=dx12 cargo nextest run -p ackee_render --no-fail-fast --test low_latency \
        -E 'test(nvidia_reflex)' || status=1
    cargo nextest run -p ackee_render --no-fail-fast --test frame_generation \
        -E 'test(low_latency)' || status=1
    cargo nextest run -p ackee_engine --no-fail-fast --lib \
        -E 'test(frame_pacing) | test(perf_overlay)' || status=1
    local backend
    for backend in vulkan dx12; do
        echo "--- NVIDIA Reflex behind a hidden window on $backend"
        WGPU_BACKEND=$backend cargo test -p ackee_engine --test reflex -- --ignored || status=1
    done
    return $status
}

step_launcher() {
    need_nextest || return 1
    local python=python3
    command -v python3 > /dev/null && python3 -c '' 2> /dev/null || python=python
    local status=0
    ACKEE_TEST_OUTPUT="$out" cargo nextest run --no-fail-fast         -p ackee_launcher_core -p ackee_ui_kit -p ackee_launcher || status=1
    cargo build -p ackee_launcher || return 1
    local launcher="${CARGO_TARGET_DIR:-target}/debug/$(exe ackee_launcher)"
    "$python" scripts/measure_launcher_start.py --launcher "$launcher" --runs 5         --projects 500 --idle 10 --check --json "$out/launcher-start.json" || status=1
    return $status
}

step_miri() {
    RUSTUP_TOOLCHAIN=nightly MIRIFLAGS=-Zmiri-strict-provenance \
        cargo miri test -p ackee_core -p ackee_ecs -p ackee_reflect -p ackee_abi_core
    # The tracking allocator (Phase 47b, ADR 0085's amendment) under Miri's other model too:
    # each model refused a different part of the header it used to keep.
    RUSTUP_TOOLCHAIN=nightly MIRIFLAGS="-Zmiri-strict-provenance -Zmiri-tree-borrows" \
        cargo miri test -p ackee_core -p ackee_abi_core
}

step_book() {
    mdbook build docs/book
}

# Phase 30c: rustdoc with warnings as errors, which catches broken intra-doc links.
step_doc() {
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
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

# Phase 100A4: what a Mac adds to `test` and `parity` (which run there as everywhere).
step_macos() {
    if ! is_macos; then
        echo "the macos step runs on a Mac"
        return 1
    fi
    local status=0 std build
    # Apple clang, as Xcode ships it: modules are off (it cannot build `import ackee;`).
    for std in 20 23; do
        build="$out/sdk-apple-cxx$std"
        rm -rf "$build"
        echo "--- Apple clang, C++$std"
        cmake -S sdk/cpp -B "$build" -G Ninja -DCMAKE_BUILD_TYPE=Debug \
            -DCMAKE_CXX_STANDARD=$std -DCMAKE_CXX_STANDARD_REQUIRED=ON -DCMAKE_CXX_EXTENSIONS=OFF \
            -DACKEE_USE_MODULES=OFF -DACKEE_BUILD_TESTS=ON -DACKEE_WARNINGS_AS_ERRORS=ON \
            && cmake --build "$build" && ctest --test-dir "$build" --output-on-failure || status=1
    done
    # Homebrew's LLVM 18 builds the named module.
    local llvm
    llvm=$(brew --prefix llvm@18 2>/dev/null)
    if [[ -x "$llvm/bin/clang++" ]]; then
        for std in 20 23; do
            build="$out/sdk-llvm18-cxx$std"
            rm -rf "$build"
            echo "--- Homebrew LLVM 18, C++$std, modules on"
            cmake -S sdk/cpp -B "$build" -G Ninja -DCMAKE_BUILD_TYPE=Debug \
                -DCMAKE_CXX_COMPILER="$llvm/bin/clang++" \
                -DCMAKE_CXX_STANDARD=$std -DCMAKE_CXX_STANDARD_REQUIRED=ON -DCMAKE_CXX_EXTENSIONS=OFF \
                -DACKEE_USE_MODULES=ON -DACKEE_BUILD_TESTS=ON -DACKEE_WARNINGS_AS_ERRORS=ON \
                && cmake --build "$build" && ctest --test-dir "$build" --output-on-failure || status=1
        done
    else
        echo "Homebrew LLVM 18 is not installed (brew install llvm@18): modules on are not tested"
        status=1
    fi

    # The .app smoke run.
    cargo build -p ackee_cli -p ackee_player || return 1
    local ackee=${CARGO_TARGET_DIR:-target}/debug/ackee
    local replay="$root/samples/blaster_assets/replays/play.ron"
    local smoke="$out/macos-app"
    rm -rf "$smoke"
    "$ackee" package samples/blaster_rust --target macos --out "$smoke/app" || return 1
    "$ackee" package samples/blaster_rust --static --out "$smoke/desktop" || return 1
    local app
    app=$(ls -d "$smoke/app/"*.app | head -1)
    codesign --verify --strict "$app" || status=1
    # `open` starts it as Finder does; -W waits for it to quit.
    open -W -n "$app" --args --replay "$replay" --simulate --frames 900 --mute \
        --report "$smoke/app.json" || status=1
    "$smoke/desktop/blaster_rust" --replay "$replay" --simulate --frames 900 --mute \
        --report "$smoke/desktop.json" || status=1
    if cmp -s "$smoke/app.json" "$smoke/desktop.json"; then
        echo "the .app played the recorded session to the desktop package's report"
    else
        echo "the .app's report differs from the desktop package's: see $smoke"
        status=1
    fi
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
    echo "${results[${#results[@]}-1]}"
    # The regress step compares what the parity step has just rendered rather than rendering it
    # again.
    if [[ $step == parity ]]; then
        export ACKEE_REGRESS_FROM="$out"
    fi
done

echo
echo "Summary:"
printf '  %s\n' "${results[@]}"
exit $failed

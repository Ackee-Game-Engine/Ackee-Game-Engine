#!/usr/bin/env bash
# Builds and tests the C++ SDK with every Linux compiler and standard CI covered: GCC 13
# (headers only; its CMake module support is incomplete), GCC 14 and Clang 18 (with modules).
# Runs on Linux; `scripts/ci-local.sh cpp-sdk-linux` runs it through WSL on Windows.
#
# Usage: scripts/cpp-sdk-matrix.sh [build-root]   (default: ~/.cache/ackee-cpp-sdk)
# Needs: g++-13, g++-14, clang-18, clang-tools-18 (clang-scan-deps), cmake, ninja.
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
build_root=${1:-$HOME/.cache/ackee-cpp-sdk}
mkdir -p "$build_root"

# Clang 18 uses GCC 14's standard library, as on Ubuntu 24.04 where CI ran: it can't compile
# libstdc++ 15's <format> in C++26 mode (the default on newer distributions).
clang_stdlib="--gcc-install-dir=/usr/lib/gcc/x86_64-linux-gnu/14"

matrix=(
    "gcc-13 g++-13 20 OFF"
    "gcc-13 g++-13 23 OFF"
    "gcc-14 g++-14 20 ON"
    "gcc-14 g++-14 23 ON"
    "gcc-14 g++-14 26 ON"
    "clang-18 clang++-18 20 ON"
    "clang-18 clang++-18 23 ON"
    "clang-18 clang++-18 26 ON"
)

failed=0
results=()
for entry in "${matrix[@]}"; do
    read -r cc cxx std modules <<< "$entry"
    flags=""
    if [[ $cc == clang-* ]] && [ -d /usr/lib/gcc/x86_64-linux-gnu/14 ]; then
        flags=$clang_stdlib
    fi
    name="$cc-c++$std$([ "$modules" = ON ] && echo -modules)"
    build="$build_root/$name"
    log="$build_root/$name.log"
    rm -rf "$build"
    started=$(date +%s)
    if {
        cmake -S "$root/sdk/cpp" -B "$build" -G Ninja \
            -DCMAKE_BUILD_TYPE=Debug \
            -DCMAKE_C_COMPILER="$cc" -DCMAKE_CXX_COMPILER="$cxx" -DCMAKE_CXX_FLAGS="$flags" \
            -DCMAKE_CXX_STANDARD="$std" -DCMAKE_CXX_STANDARD_REQUIRED=ON -DCMAKE_CXX_EXTENSIONS=OFF \
            -DACKEE_USE_MODULES="$modules" -DACKEE_BUILD_TESTS=ON -DACKEE_WARNINGS_AS_ERRORS=ON &&
            cmake --build "$build" &&
            ctest --test-dir "$build" --output-on-failure
    } > "$log" 2>&1; then
        results+=("PASS  $name ($(($(date +%s) - started))s)")
    else
        results+=("FAIL  $name (see $log)")
        failed=1
    fi
done

printf '%s\n' "${results[@]}"
exit $failed

#!/usr/bin/env bash
# Fails if any package in a Cargo workspace uses a Rust edition older than 2024
# or declares a rust-version below 1.97.1 (or none at all).
#
# Usage: scripts/check-rust-editions.sh [path/to/Cargo.toml]
# Requires: cargo, jq
set -euo pipefail

manifest_args=()
if [[ $# -ge 1 ]]; then
    manifest_args=(--manifest-path "$1")
fi

offenders=$(
    # The `+` form: bash 3.2, which macOS ships, calls an empty array unbound under `set -u`.
    cargo metadata --format-version 1 --no-deps ${manifest_args[@]+"${manifest_args[@]}"} | jq -r '
        .packages[]
        | select(
            (.edition | tonumber) < 2024
            or ((.rust_version // "0") | split(".") | map(tonumber)) < [1, 97, 1]
          )
        | "  \(.name): edition \(.edition), rust-version \(.rust_version // "unset")"
    '
)

if [[ -n "$offenders" ]]; then
    echo "error: Ackee requires Rust edition 2024 or newer and rust-version >= 1.97.1." >&2
    echo "The following packages do not meet this requirement:" >&2
    echo "$offenders" >&2
    exit 1
fi

echo "All packages use edition >= 2024 and rust-version >= 1.97.1."

#!/usr/bin/env bash
# Fuzzes every network decoder (crates/ackee_net/src/fuzzing.rs) for a while each.
#
# With cargo-fuzz and a nightly toolchain, runs the libFuzzer targets in
# crates/ackee_net/fuzz, seeded from valid messages; crashes land in
# crates/ackee_net/fuzz/artifacts/<target>/. Without them, runs the built-in mutation
# fuzzer in crates/ackee_net/tests/fuzz.rs for the same time per target (in the test profile,
# which keeps overflow checks on).
#
# Usage: scripts/fuzz.sh [seconds per target, default 600] [target...]
#   ACKEE_FUZZ_ENGINE=builtin   use the built-in fuzzer even where cargo-fuzz is installed
set -euo pipefail

cd "$(dirname "$0")/.."
seconds="${1:-600}"
shift || true
targets=("$@")
if [[ ${#targets[@]} -eq 0 ]]; then
    targets=(handshake snapshot ack input input_ack spawn despawn ownership rpc)
fi

have_libfuzzer() {
    [[ "${ACKEE_FUZZ_ENGINE:-}" != builtin ]] \
        && cargo fuzz --version >/dev/null 2>&1 \
        && cargo +nightly --version >/dev/null 2>&1
}

if have_libfuzzer; then
    corpus=crates/ackee_net/fuzz/corpus
    cargo run --quiet -p ackee_net --example fuzz_seeds -- "$corpus"
    for target in "${targets[@]}"; do
        echo "== $target: libFuzzer for ${seconds}s"
        (cd crates/ackee_net && cargo +nightly fuzz run "$target" "fuzz/corpus/$target" -- \
            -max_total_time="$seconds" -max_len=4096)
    done
else
    echo "cargo-fuzz or nightly not found: using the built-in fuzzer" >&2
    ACKEE_FUZZ_TARGETS="$(IFS=,; echo "${targets[*]}")" ACKEE_FUZZ_SECONDS="$seconds" cargo test -p ackee_net --test fuzz \
        seeds_decode_and_every_target_survives_mutations -- --nocapture
fi

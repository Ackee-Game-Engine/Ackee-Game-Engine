#!/usr/bin/env bash
# Fuzzes every network decoder (crates/ackee_net/src/fuzzing.rs), the graph loader, compiler
# and VM (crates/ackee_graph/src/fuzzing.rs) and the MCP server's decoder and `tools/call`
# (crates/ackee_mcp/src/fuzzing.rs) for a while each.
#
# With cargo-fuzz and a nightly toolchain, runs the libFuzzer targets in
# crates/ackee_net/fuzz and crates/ackee_graph/fuzz, seeded from valid inputs; crashes land in
# crates/<crate>/fuzz/artifacts/<target>/. Without them, runs the built-in mutation fuzzers
# (crates/ackee_net/tests/fuzz.rs, crates/ackee_graph/tests/robustness.rs) for the same time
# per target (in the test profile, which keeps overflow checks on); a graph crash is saved to
# target/ackee-fuzz/<target>/.
#
# Usage: scripts/fuzz.sh [seconds per target, default 600] [target...]
#   Network targets: handshake snapshot ack input input_ack spawn despawn ownership rpc token
#   Graph targets:   graph_load graph_build
#   MCP targets:     mcp_decode mcp_call
#   ACKEE_FUZZ_ENGINE=builtin   use the built-in fuzzers even where cargo-fuzz is installed
set -euo pipefail

cd "$(dirname "$0")/.."
seconds="${1:-600}"
shift || true
targets=("$@")
if [[ ${#targets[@]} -eq 0 ]]; then
    targets=(handshake snapshot ack input input_ack spawn despawn ownership rpc token)
    targets+=(graph_load graph_build mcp_decode mcp_call)
fi

net_targets=()
graph_targets=()
mcp_targets=()
for target in "${targets[@]}"; do
    case "$target" in
        graph_*) graph_targets+=("$target") ;;
        mcp_*) mcp_targets+=("$target") ;;
        *) net_targets+=("$target") ;;
    esac
done

have_libfuzzer() {
    [[ "${ACKEE_FUZZ_ENGINE:-}" != builtin ]] \
        && cargo fuzz --version >/dev/null 2>&1 \
        && cargo +nightly --version >/dev/null 2>&1
}

# libfuzzer <crate> <seed corpus example> <target...>
libfuzzer() {
    local crate="$1" seeds="$2"
    shift 2
    cargo run --quiet -p "$crate" --example "$seeds" -- "crates/$crate/fuzz/corpus"
    for target in "$@"; do
        echo "== $target: libFuzzer for ${seconds}s"
        (cd "crates/$crate" && cargo +nightly fuzz run "$target" "fuzz/corpus/$target" -- \
            -max_total_time="$seconds" -max_len=16384)
    done
}

# builtin <crate> <test> <test name> <target...>
builtin() {
    local crate="$1" test="$2" name="$3"
    shift 3
    ACKEE_FUZZ_TARGETS="$(IFS=,; echo "$*")" ACKEE_FUZZ_SECONDS="$seconds" \
        cargo test -p "$crate" --test "$test" "$name" -- --exact --nocapture
}

if have_libfuzzer; then
    [[ ${#net_targets[@]} -eq 0 ]] || libfuzzer ackee_net net_fuzz_seeds "${net_targets[@]}"
    [[ ${#graph_targets[@]} -eq 0 ]] || libfuzzer ackee_graph graph_fuzz_seeds "${graph_targets[@]}"
    [[ ${#mcp_targets[@]} -eq 0 ]] || libfuzzer ackee_mcp mcp_fuzz_seeds "${mcp_targets[@]}"
else
    echo "cargo-fuzz or nightly not found: using the built-in fuzzers" >&2
    [[ ${#net_targets[@]} -eq 0 ]] \
        || builtin ackee_net fuzz seeds_decode_and_every_target_survives_mutations "${net_targets[@]}"
    [[ ${#graph_targets[@]} -eq 0 ]] \
        || builtin ackee_graph robustness seeds_run_and_every_target_survives_mutations "${graph_targets[@]}"
    [[ ${#mcp_targets[@]} -eq 0 ]] \
        || builtin ackee_mcp robustness seeds_run_and_every_target_survives_mutations "${mcp_targets[@]}"
fi

//! The decoder and the server never panic, whatever they're given (`ackee_mcp::fuzzing`):
//! mutated JSON-RPC lines, and `tools/call` parameters built from random choices against the
//! demo table, each dispatched to a server that has finished its handshake.
//!
//! By default each target runs a few thousand inputs from a fixed seed, so a failure
//! reproduces. Set `ACKEE_FUZZ_SECONDS` to run each target for that long instead
//! (`scripts/fuzz.sh`), `ACKEE_FUZZ_TARGETS` to a comma-separated list of target names to run
//! only those, and `ACKEE_FUZZ_SEED` to vary the inputs. A crashing input is written to
//! `target/ackee-fuzz/<target>/`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_mcp::fuzzing::{
    Crash, MAX_INPUT, Outcome, Rng, Source, Tally, Target, fuzz, mutate, run, seeds,
};

const DEFAULT_ITERATIONS: u64 = 1500;

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

fn save(crash: &Crash) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-fuzz")
        .join(crash.target.name());
    std::fs::create_dir_all(&dir).unwrap();
    let hash = crash.input.iter().fold(0xCBF2_9CE4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01B3)
    });
    let path = dir.join(format!("crash-{hash:016x}"));
    std::fs::write(&path, &crash.input).unwrap();
    path
}

#[test]
fn seeds_run_and_every_target_survives_mutations() {
    let seed = env_u64("ACKEE_FUZZ_SEED").unwrap_or(0x0ACE_E0A5_5E75);
    let budget = env_u64("ACKEE_FUZZ_SECONDS").map(Duration::from_secs);
    let only = std::env::var("ACKEE_FUZZ_TARGETS").unwrap_or_default();
    let only: Vec<&str> = only
        .split(',')
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .collect();
    for target in Target::ALL {
        if !only.is_empty() && !only.contains(&target.name()) {
            continue;
        }
        // Every seed is a message the server reads, except the malformed ones the decode
        // corpus carries on purpose.
        let handled = seeds(target)
            .iter()
            .filter(|input| run(target, input) == Outcome::Handled)
            .count();
        assert!(handled > 0, "{target:?} has seeds that get through");

        let start = Instant::now();
        let mut tally = Tally::default();
        let mut round = 0;
        loop {
            let iterations = if budget.is_some() {
                1000
            } else {
                DEFAULT_ITERATIONS
            };
            match fuzz(target, iterations, seed.wrapping_add(round)) {
                Ok(more) => tally.merge(more),
                Err(crash) => panic!(
                    "{target:?} crashed ({}) on the input saved to {}:\n{}",
                    crash.message,
                    save(&crash).display(),
                    String::from_utf8_lossy(&crash.input)
                ),
            }
            round += 1;
            if budget.is_none_or(|budget| start.elapsed() >= budget) {
                break;
            }
        }
        // Inputs reach the handlers, and some are turned away before them.
        assert!(
            tally.handled > tally.total() / 50 && tally.unreadable + tally.refused > 0,
            "{target:?} reaches both the checks and the handlers: {tally:?}"
        );
        println!(
            "{target:?}: {tally:?} in {:.0?}",
            Instant::now().duration_since(start)
        );
    }
}

#[test]
fn every_target_takes_empty_extreme_and_oversized_inputs() {
    let mut inputs: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0],
        vec![0xFF; 64],
        b"{".to_vec(),
        br#"{"jsonrpc":"2.0"}"#.to_vec(),
        br#"{"jsonrpc":"2.0","id":9999999999999999999999,"method":"ping"}"#.to_vec(),
        // What the first nightly's fuzzing found (2026-11-30): a number too long to be an
        // integer, which the JSON parser reads one unit in the last place away from where it
        // reads the same number written back out.
        br#"{"jsonrpc":"2.0","method":"notifiations/caneelled","params":{"reEuestId":9999999996999999999993}}"#
            .to_vec(),
        br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"demo.slow","arguments":{"steps":999999999999}}}"#
            .to_vec(),
        // Deeply nested JSON, which the decoder must refuse rather than blow the stack on.
        [vec![b'['; 5_000], vec![b']'; 5_000]].concat(),
        vec![b'{'; MAX_INPUT * 2],
    ];
    let mut rng = Rng::new(7);
    inputs.push((0..MAX_INPUT * 2).map(|_| rng.next_u64() as u8).collect());
    for target in Target::ALL {
        for input in &inputs {
            run(target, input);
        }
    }
}

#[test]
fn mutations_stay_bounded_and_vary() {
    let mut rng = Rng::new(1);
    let seed = vec![b'1'; 32];
    let mut changed = 0;
    for _ in 0..1000 {
        let out = mutate(&mut rng, &seed, &[b'2'; 8]);
        assert!(out.len() <= MAX_INPUT);
        changed += usize::from(out != seed);
    }
    assert!(changed > 900, "most mutations change the input: {changed}");
    let long = vec![b'x'; MAX_INPUT];
    for _ in 0..100 {
        assert!(mutate(&mut rng, &long, &long).len() <= MAX_INPUT);
    }
}

#[test]
fn every_target_has_a_libfuzzer_binary() {
    for target in Target::ALL {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fuzz/fuzz_targets")
            .join(format!("{}.rs", target.name()));
        assert!(source.exists(), "a libFuzzer target for {target:?}");
    }
}

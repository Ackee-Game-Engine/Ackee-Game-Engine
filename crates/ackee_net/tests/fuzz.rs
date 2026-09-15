//! Every network decoder against mutated messages: none may panic.
//!
//! By default each target runs a few thousand inputs, enough to catch a decoder that panics
//! on a truncated or oversized message. Set `ACKEE_FUZZ_SECONDS` to run each target for that
//! long instead (`scripts/fuzz.sh`), `ACKEE_FUZZ_TARGETS` to a comma-separated list of target
//! names to run only those, and `ACKEE_FUZZ_SEED` to vary the inputs.

use std::time::{Duration, Instant};

use ackee_net::fuzzing::{Fixture, Rng, Tally, Target, fuzz, mutate, run, seeds};

const DEFAULT_ITERATIONS: u64 = 4000;

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

#[test]
fn seeds_decode_and_every_target_survives_mutations() {
    let fixture = Fixture::new();
    let seed = env_u64("ACKEE_FUZZ_SEED").unwrap_or(0x5eed_ac4e);
    let budget = env_u64("ACKEE_FUZZ_SECONDS").map(Duration::from_secs);
    let only = std::env::var("ACKEE_FUZZ_TARGETS").unwrap_or_default();
    let only: Vec<&str> = only
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    for target in Target::ALL {
        if !only.is_empty() && !only.contains(&target.name()) {
            continue;
        }
        assert!(!seeds(&fixture, target).is_empty(), "{target:?} has seeds");
        let tally = match budget {
            None => fuzz(&fixture, target, DEFAULT_ITERATIONS, seed),
            Some(budget) => {
                let start = Instant::now();
                let mut tally = Tally::default();
                let mut round = 0;
                while start.elapsed() < budget {
                    tally.merge(fuzz(&fixture, target, 10_000, seed.wrapping_add(round)));
                    round += 1;
                }
                tally
            }
        };
        // The mutations get past the kind byte: some are valid, some are refused.
        assert!(
            tally.accepted > 50 && tally.rejected > 50,
            "{target:?} explores its decoder: {tally:?}"
        );
        println!("{target:?}: {tally:?}");
    }
}

#[test]
fn every_target_rejects_empty_and_extreme_inputs() {
    let fixture = Fixture::new();
    let mut inputs: Vec<Vec<u8>> = vec![Vec::new(), vec![0], vec![0xFF; 64]];
    for kind in 0..=u8::MAX {
        inputs.push(vec![kind]);
        // The kind, then the longest varints and lengths a message could claim.
        let mut huge = vec![kind];
        huge.extend(std::iter::repeat_n(0xFF, 9));
        huge.push(0x01);
        huge.extend(std::iter::repeat_n(0xFF, 32));
        inputs.push(huge);
    }
    for target in Target::ALL {
        for input in &inputs {
            run(target, &fixture, input);
        }
    }
}

#[test]
fn mutations_stay_bounded_and_vary() {
    let mut rng = Rng::new(1);
    let seed = vec![1u8; 32];
    let mut changed = 0;
    for _ in 0..1000 {
        let out = mutate(&mut rng, &seed, &[2u8; 8]);
        assert!(out.len() <= ackee_net::fuzzing::MAX_INPUT);
        changed += usize::from(out != seed);
    }
    assert!(changed > 900, "most mutations change the input: {changed}");
}

#[test]
fn every_target_has_a_libfuzzer_binary() {
    let names: std::collections::HashSet<&str> = Target::ALL.iter().map(|t| t.name()).collect();
    assert_eq!(names.len(), Target::ALL.len());
    for target in Target::ALL {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fuzz/fuzz_targets")
            .join(format!("{}.rs", target.name()));
        assert!(source.exists(), "a libFuzzer target for {target:?}");
    }
}

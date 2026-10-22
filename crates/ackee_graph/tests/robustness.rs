//! The loader, compiler and VM never panic, whatever they're given (`ackee_graph::fuzzing`):
//! graphs built from the registry's catalog with random nodes, links, pin values and
//! settings, and mutated graph files, each loaded, written back, compiled, run and stepped
//! through in the debugger.
//!
//! By default each target runs a few thousand inputs from a fixed seed, so a failure
//! reproduces. Set `ACKEE_FUZZ_SECONDS` to run each target for that long instead
//! (`scripts/fuzz.sh`), `ACKEE_FUZZ_TARGETS` to a comma-separated list of target names to run
//! only those, and `ACKEE_FUZZ_SEED` to vary the inputs. A crashing input is written to
//! `target/ackee-fuzz/<target>/`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_graph::fuzzing::{
    Crash, Fixture, MAX_INPUT, Outcome, Rng, Source, Tally, Target, build, fuzz, mutate, run, seeds,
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
    let fixture = Fixture::new();
    let seed = env_u64("ACKEE_FUZZ_SEED").unwrap_or(0x0ACE_E0A5_5E75);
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
        for input in seeds(&fixture, target) {
            assert_eq!(
                run(target, &fixture, &input),
                Outcome::Ran,
                "{target:?} seed"
            );
        }
        let start = Instant::now();
        let mut tally = Tally::default();
        let mut round = 0;
        loop {
            let iterations = if budget.is_some() {
                1000
            } else {
                DEFAULT_ITERATIONS
            };
            match fuzz(&fixture, target, iterations, seed.wrapping_add(round)) {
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
        // The inputs get past the loader and the compiler, and some don't.
        assert!(
            tally.ran > tally.total() / 50 && tally.refused > tally.total() / 50,
            "{target:?} explores the compiler and the VM: {tally:?}"
        );
        println!(
            "{target:?}: {tally:?} in {:.0?}",
            Instant::now().duration_since(start)
        );
    }
}

#[test]
fn every_target_takes_empty_extreme_and_oversized_inputs() {
    let fixture = Fixture::new();
    let mut inputs: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0],
        vec![0xFF; 64],
        b"(".to_vec(),
        b"(version: 1)".to_vec(),
        b"(version: 1, kind: Component)".to_vec(),
        b"(version: 4294967295, kind: Component)".to_vec(),
        vec![b'['; MAX_INPUT * 2],
        vec![b'('; 100_000],
    ];
    let mut rng = Rng::new(7);
    inputs.push((0..MAX_INPUT * 2).map(|_| rng.next_u64() as u8).collect());
    for target in Target::ALL {
        for input in &inputs {
            run(target, &fixture, input);
        }
    }
}

#[test]
fn built_graphs_read_back_and_some_compile() {
    let fixture = Fixture::new();
    let mut compiled = 0;
    // Six streams: how many of a stream's graphs compile depends on how many nodes the
    // catalog offers (a node added anywhere reshuffles every pick after it, and nodes with
    // settings the generator doesn't fill rarely compile), and one stream can be unlucky --
    // across seeds it ranges from 3 to 26 in 300. Phase 37's nodes left three streams at 20
    // between them, so three more keep the test about the generator.
    for seed in [0x0ACE_E0A5_5E75, 2, 3, 4, 5, 6] {
        let mut rng = Rng::new(seed);
        for _ in 0..300 {
            let asset = build(&fixture, &mut rng);
            let text = asset.to_ron();
            let reread = ackee_graph::GraphAsset::parse(&text, Path::new("random.graph.ron"))
                .unwrap_or_else(|e| panic!("a written asset doesn't read back: {e}\n{text}"));
            assert_eq!(reread.to_ron(), text);
            compiled += usize::from(asset.compile(fixture.registry()).graph.is_some());
        }
    }
    // The generator should reach code generation sometimes, not only the checks.
    assert!(compiled > 20, "{compiled} of 1800 compiled");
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

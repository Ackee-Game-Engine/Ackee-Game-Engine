//! `ackee pcg` (Phase 79): listing the nodes, checking a graph and running it, on the CPU and
//! with `--verify` against the GPU.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/cli-pcg")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ackee(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("the ackee binary runs")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn succeeds(args: &[&str], cwd: &Path) -> String {
    let output = ackee(args, cwd);
    let said = text(&output);
    assert!(output.status.success(), "ackee {}: {said}", args.join(" "));
    said
}

fn hash(said: &str) -> &str {
    let at = said.find("hash ").expect("a hash") + 5;
    &said[at..at + 18]
}

#[test]
fn a_graph_is_checked_and_run_with_the_same_hash_every_time() {
    let dir = scratch("run");
    std::fs::write(
        dir.join("meadow.pcg.ron"),
        r#"(seed: 3, cell: 32.0, nodes: [
            (id: "grid", op: Grid(spacing: 3.0, jitter: 0.7)),
            (id: "n", op: Noise(attribute: "n", scale: 25.0), inputs: ["grid"]),
            (id: "d", op: Density(attribute: Some("n")), inputs: ["n"]),
            (id: "thin", op: Thin, inputs: ["d"]),
            (id: "turn", op: Transform(yaw: (0.0, 360.0), scale: (0.7, 1.3)), inputs: ["thin"]),
            (id: "spawn", op: Spawn(place: [Mesh("models/tuft.glb")]), inputs: ["turn"]),
        ])"#,
    )
    .unwrap();
    let nodes = succeeds(&["pcg", "nodes"], &dir);
    assert!(
        nodes.contains("Surface") && nodes.contains("Grid (GPU)"),
        "{nodes}"
    );
    let checked = succeeds(&["pcg", "check", "meadow.pcg.ron"], &dir);
    assert!(
        checked.contains("6 nodes (4 on the GPU, 1 spawning)"),
        "{checked}"
    );

    let run = |extra: &[&str]| {
        let mut args = vec!["pcg", "run", "meadow.pcg.ron", "--area", "0,0,128,96"];
        args.extend_from_slice(extra);
        succeeds(&args, &dir)
    };
    let first = run(&["--out", "out.txt"]);
    assert!(
        first.contains("in 12 cells") && first.contains("on the CPU"),
        "{first}"
    );
    let lines = std::fs::read_to_string(dir.join("out.txt")).unwrap();
    assert!(lines.lines().count() > 200);
    assert!(lines.lines().all(|l| l.contains("models/tuft.glb")));
    let again = run(&["--cpu"]);
    assert_eq!(hash(&first), hash(&again));
    let other = run(&["--seed", "4"]);
    assert_ne!(hash(&first), hash(&other));
    // `--verify` runs both; where there is no GPU it says it compared nothing.
    let verified = ackee(
        &[
            "pcg",
            "run",
            "meadow.pcg.ron",
            "--area",
            "0,0,128,96",
            "--verify",
        ],
        &dir,
    );
    let said = text(&verified);
    if verified.status.success() {
        assert!(said.contains("verified against the CPU"), "{said}");
        assert_eq!(hash(&said), hash(&first));
    } else {
        assert!(said.contains("compared nothing"), "{said}");
    }

    let bad = ackee(&["pcg", "run", "meadow.pcg.ron", "--area", "5,5,1,1"], &dir);
    assert!(!bad.status.success());
    let both = ackee(
        &[
            "pcg",
            "run",
            "meadow.pcg.ron",
            "--area",
            "0,0,1,1",
            "--gpu",
            "--cpu",
        ],
        &dir,
    );
    assert!(text(&both).contains("pass one"));
}

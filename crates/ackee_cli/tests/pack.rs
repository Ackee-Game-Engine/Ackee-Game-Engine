//! `ackee pack` (ADR 0165): a folder becomes a package of players' content, once it is sound.

use std::path::PathBuf;
use std::process::Command;

fn pack(args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .arg("pack")
        .args(args)
        .output()
        .expect("the ackee binary runs");
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

#[test]
fn a_folder_is_packed_when_the_rules_let_it() {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-scratch/pack");
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.join("hill.v2");
    std::fs::create_dir_all(&folder).unwrap();
    let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
    write("content.ron", r#"(title: "Hill", kind: "course")"#);
    write(
        "main.ron",
        r#"(children: [(prefab: Some("prefabs/gate.ron"))])"#,
    );
    let rules = dir.join("rules.ron");
    std::fs::write(
        &rules,
        r#"(counts: [(prefab: "prefabs/gate.ron", min: 1)])"#,
    )
    .unwrap();
    let (folder_arg, rules) = (folder.to_str().unwrap(), rules.to_str().unwrap());

    let (ok, said) = pack(&[folder_arg, "--rules", rules]);
    assert!(ok && said.contains("Hill"), "{said}");
    let file = dir.join("hill.v2.ackpak");
    let (ok, said) = pack(&[file.to_str().unwrap(), "--rules", rules]);
    assert!(ok, "{said}");

    // One that breaks a rule is refused, and the good one stays as it was.
    let before = std::fs::read(&file).unwrap();
    write("main.ron", r#"(children: [])"#);
    let (ok, said) = pack(&[folder_arg, "--rules", rules]);
    assert!(!ok && said.contains("needs 1"), "{said}");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        3,
        "nothing is left over"
    );
}

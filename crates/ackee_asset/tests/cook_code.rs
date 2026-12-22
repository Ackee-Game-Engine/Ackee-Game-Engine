//! `build.rs` hashes the crates that cook an image (`COOK_CODE`): every workspace crate this one
//! is built on has to be among them, or a change there would leave old textures in the cook's
//! cache as if they were its own.

use std::collections::BTreeSet;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The workspace crates `name` names under `[dependencies]`.
fn dependencies(name: &str) -> Vec<String> {
    let manifest = root().join("crates").join(name).join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    let mut inside = false;
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with('[') {
                inside = line.ends_with("dependencies]") && !line.contains("dev-dependencies");
            }
            let name = line.split(['.', '=', ' ']).next()?;
            (inside && name.starts_with("ackee_")).then(|| name.to_owned())
        })
        .collect()
}

#[test]
fn the_cook_code_covers_every_workspace_crate_it_is_built_on() {
    let build = include_str!("../build.rs");
    let mut seen = BTreeSet::from(["ackee_asset".to_owned()]);
    let mut next = vec!["ackee_asset".to_owned()];
    while let Some(name) = next.pop() {
        assert!(
            build.contains(&format!("\"crates/{name}\"")),
            "`{name}` is not among `build.rs`'s PARTS"
        );
        for dependency in dependencies(&name) {
            if seen.insert(dependency.clone()) {
                next.push(dependency);
            }
        }
    }
    assert!(seen.len() > 2, "the manifests were read: {seen:?}");
    assert_eq!(
        ackee_asset::COOK_CODE.map(str::len),
        Some(32),
        "hashed when built in the workspace"
    );
}

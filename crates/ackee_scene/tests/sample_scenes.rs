//! Every sample scene, its prefabs resolved, as one line each: its path, its entity count and
//! a hash of the resolved scene's text, against the list blessed when Phase 47a's prefab work
//! (edit mode, apply and revert, variants) went in -- none of it may change what an existing
//! scene resolves to. `ACKEE_BLESS=1` writes the list again.

use std::path::PathBuf;

use ackee_scene::format::SceneFile;

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

fn resolutions() -> String {
    let samples = samples();
    let mut scenes: Vec<PathBuf> = Vec::new();
    for dir in std::fs::read_dir(&samples).unwrap().flatten() {
        if !dir.file_name().to_string_lossy().ends_with("_assets") {
            continue;
        }
        for file in std::fs::read_dir(dir.path()).unwrap().flatten() {
            let path = file.path();
            if path.extension().is_some_and(|e| e == "ron") {
                scenes.push(path);
            }
        }
    }
    scenes.sort();
    let mut out = String::new();
    for path in scenes {
        // Input maps, presets and the like are `.ron` too, and are not scenes. A file that
        // names `entities` is meant to be one, and one that does not parse is a broken sample
        // (the night market's crowd closed its entity before its components and nothing said
        // so), not a file to pass over.
        let scene = match SceneFile::load(&path) {
            Ok(scene) => scene,
            Err(error) => {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                assert!(
                    !text.contains("entities:"),
                    "{} looks like a scene and does not load: {error}",
                    path.display()
                );
                continue;
            }
        };
        if scene.entities.is_empty() {
            continue;
        }
        let asset_root = path.parent().unwrap();
        let resolved = scene.resolve_prefabs(asset_root).unwrap();
        let mut count = 0;
        for entity in &resolved.entities {
            entity.visit(&mut |_| count += 1);
        }
        let text = ron::to_string(&resolved).unwrap();
        let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        });
        let relative = path
            .strip_prefix(&samples)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        out += &format!("{relative} {count} {hash:016x}\n");
    }
    out
}

#[test]
fn every_sample_scene_resolves_to_the_same_entities() {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/scene_resolutions.txt");
    let now = resolutions();
    if std::env::var_os("ACKEE_BLESS").is_some() {
        std::fs::write(&data, &now).unwrap();
    }
    // A Windows checkout may have turned the list's line endings into CRLF.
    let blessed = std::fs::read_to_string(&data)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        now, blessed,
        "a sample scene resolves differently (ACKEE_BLESS=1 to accept)"
    );
}

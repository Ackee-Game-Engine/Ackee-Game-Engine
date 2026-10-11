//! Phase 64: synths in real headless runs.
//!
//! The buggy sample's engine is a synth graph driven from gameplay: its revs and throttle set
//! every tick, a backfire fired on each gear change. Driven by the recorded drive twice, the run
//! reports the same synth hash; and the hash moves when the drive does, so it is the drive that
//! is heard, not a constant. A synth whose clock follows the music is rendered for the report
//! against the music the run played. And `ackee cook` builds each synth and decodes its samples,
//! failing on one that does not build.

mod support;

use std::collections::BTreeMap;

use ackee_engine::platform::InputRecording;

fn drive(frames: u64) -> String {
    let module = support::rust_module("buggy_rust");
    let assets = support::root().join("samples/terrain_assets");
    let dir = support::scratch("synths", "drive");
    support::simulate_scene(
        Some(&module),
        &[],
        &assets.join("buggy.ron"),
        Some(&assets.join("buggy_input.ron")),
        InputRecording::load(&assets.join("replays/drive.ron")).unwrap(),
        frames,
        &dir,
    )
    .to_json()
}

fn synths(report: &str) -> BTreeMap<String, String> {
    let start = report
        .find("\"synths\"")
        .unwrap_or_else(|| panic!("the report has synths:\n{report}"));
    report[start..]
        .lines()
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with('}'))
        .filter_map(|l| {
            let (k, v) = l.trim().trim_end_matches(',').split_once(": ")?;
            Some((k.trim_matches('"').to_owned(), v.to_owned()))
        })
        .collect()
}

#[test]
fn the_buggys_engine_synth_replays_to_the_same_samples() {
    let first = drive(300);
    let second = drive(300);
    let heard = synths(&first);
    assert_eq!(heard.len(), 1, "one engine is heard: {heard:?}");
    assert!(
        heard.keys().all(|k| k.ends_with("engine.synth.ron")),
        "{heard:?}"
    );
    assert_eq!(heard, synths(&second), "the drive is heard the same twice");
    let longer = synths(&drive(360));
    assert_ne!(heard, longer, "more drive is more engine");
}

/// A synth with a clock that follows the music: a click on every beat.
const METRONOME: &str = r#"(
    version: 1,
    kind: Synth,
    event_graphs: [
        (
            name: "Synth",
            nodes: [
                (id: 1, key: "synth.Clock", pos: (0.0, 0.0), pins: {"Bpm": 60.0}, settings: {"music": true}),
                (id: 2, key: "synth.Output", pos: (240.0, 0.0)),
            ],
            links: [
                (from: (1, "Trigger"), to: (2, "In")),
            ],
        ),
    ],
)"#;

/// Phase 64: the report renders a synth whose clock follows the music against the music the
/// run asked for, so the hash is the music's tempo and not the synth's own.
#[test]
fn a_music_locked_synth_is_reported_at_the_musics_tempo() {
    use ackee_engine::audio::{Quantize, write_wav};
    use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
    let hash = |music: Option<&str>| {
        let dir = support::scratch("synths", &format!("metronome_{}", music.unwrap_or("none")));
        std::fs::create_dir_all(dir.join("saves")).unwrap();
        std::fs::write(
            dir.join("level.ron"),
            r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
        )
        .unwrap();
        std::fs::write(dir.join("metronome.synth.ron"), METRONOME).unwrap();
        let samples: Vec<f32> = (0..22_050).map(|i| (i as f32 * 0.05).sin() * 0.2).collect();
        write_wav(&dir.join("pad.wav"), 22_050, &samples).unwrap();
        for (name, bpm) in [("slow", 60.0), ("fast", 180.0)] {
            std::fs::write(
                dir.join(format!("{name}.music.ron")),
                format!("(bpm: {bpm}, stems: [(path: \"pad.wav\")])"),
            )
            .unwrap();
        }
        let mut app = ackee_engine::App::new();
        app.add_plugin(GamePlugin {
            assets: GameAssets {
                root: dir.clone(),
                scene: dir.join("level.ron"),
                save_dir: dir.join("saves"),
            },
            input_map: None,
            audio_output: false,
            hot_reload: false,
            physics_layers: Default::default(),
            net: Default::default(),
        });
        let mut sim = app.into_simulation().unwrap();
        if let Some(music) = music {
            ackee_engine::audio::music_play(
                sim.world_mut(),
                &format!("{music}.music.ron"),
                Quantize::Now,
                0.0,
            );
        }
        sim.step().unwrap();
        ackee_engine::synths::play(sim.world_mut(), "metronome.synth.ron", 1.0, None)
            .expect("it builds");
        for _ in 0..180 {
            sim.step().unwrap();
        }
        GameReport::capture(sim.world())
            .synths
            .into_values()
            .next()
            .unwrap()
    };
    let (own, slow, fast) = (hash(None), hash(Some("slow")), hash(Some("fast")));
    // Three clicks a second from the fast music where the synth's own clock gives one.
    assert_ne!(own, fast, "the music's tempo is heard");
    assert_ne!(slow, fast);
}

/// `ackee cook` builds each synth (Phase 64): one that builds is packed beside its sample, and
/// one whose sample is missing fails the cook with the synth's name and the sample's.
#[test]
fn the_cook_builds_each_synth_and_refuses_one_that_does_not_build() {
    use ackee_engine::audio::write_wav;
    use ackee_engine::cook::{CookKind, CookOptions, cook_to_file};
    const PLAYER: &str = r#"(
    version: 1,
    kind: Synth,
    event_graphs: [
        (
            name: "Synth",
            nodes: [
                (id: 1, key: "synth.Sampler", pos: (0.0, 0.0), settings: {"sample": "SAMPLE", "autoplay": true}),
                (id: 2, key: "synth.Output", pos: (240.0, 0.0)),
            ],
            links: [
                (from: (1, "Out"), to: (2, "In")),
            ],
        ),
    ],
)"#;
    let scratch = support::scratch("synths", "cook");
    let assets = scratch.join("assets");
    let samples: Vec<f32> = (0..4_410).map(|i| (i as f32 * 0.3).sin() * 0.5).collect();
    write_wav(&assets.join("sounds/hit.wav"), 22_050, &samples).unwrap();
    std::fs::write(
        assets.join("hit.synth.ron"),
        PLAYER.replace("SAMPLE", "sounds/hit.wav"),
    )
    .unwrap();
    let options = CookOptions {
        root: assets.clone(),
        cache: None,
        ..Default::default()
    };
    let report = cook_to_file(&options, &scratch.join("game.ackpak")).unwrap();
    assert_eq!(report.count(CookKind::Synth), 1);
    let pack = ackee_engine::vfs::Pack::open(scratch.join("game.ackpak")).unwrap();
    assert!(pack.contains("hit.synth.ron") && pack.contains("sounds/hit.wav"));

    std::fs::write(
        assets.join("broken.synth.ron"),
        PLAYER.replace("SAMPLE", "sounds/missing.wav"),
    )
    .unwrap();
    let error = cook_to_file(&options, &scratch.join("broken.ackpak")).unwrap_err();
    assert!(
        error.contains("broken.synth.ron") && error.contains("sounds/missing.wav"),
        "{error}"
    );
}

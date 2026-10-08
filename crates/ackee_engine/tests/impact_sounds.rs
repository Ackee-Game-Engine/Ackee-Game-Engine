//! Impact sounds (Phase 40f) in a headless run: a crate dropped on the ground knocks once, on
//! the same tick every run, and gameplay hears no force event it did not ask for.

use std::path::PathBuf;

use ackee_engine::audio::write_wav;
use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::{App, Simulation};
use ackee_physics::Physics;

const SCENE: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (name: Some("Ground"), rigid_body: Some((kind: Fixed)),
     collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
    (name: Some("Crate"), transform: (translation: (0.0, 4.0, 0.0)),
     rigid_body: Some((mass: Some(20.0))),
     collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5)), restitution: 0.2))),
])"#;

fn start(name: &str) -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/impact_sounds")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
    let samples: Vec<f32> = (0..4_410).map(|i| (i as f32 * 0.3).sin() * 0.5).collect();
    write_wav(&dir.join("sounds/knock.wav"), 22_050, &samples).unwrap();
    std::fs::write(
        dir.join("knock.sound.ron"),
        r#"(variations: [(path: "sounds/knock.wav")], pitch: (0.9, 1.1))"#,
    )
    .unwrap();
    let mut app = App::new();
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
    let mut sim = app.into_simulation().expect("the scene starts");
    let section: ackee_project::AudioSection = toml::from_str(
        r#"
[[impact]]
materials = ["default", "*"]
container = "knock.sound.ron"
threshold = 100.0
min_interval = 0.5
"#,
    )
    .unwrap();
    ackee_engine::audio::configure_mix(sim.world_mut(), &section).unwrap();
    sim
}

/// The report's sound lines and the frame each first appeared on.
fn run(name: &str) -> Vec<(usize, String)> {
    let mut sim = start(name);
    let mut seen = Vec::new();
    for frame in 1..=150 {
        sim.step().unwrap();
        let physics = sim.world().resource::<Physics>().unwrap();
        assert!(
            physics.force_events().iter().all(|event| !event.asked),
            "no collider asked for force events"
        );
        let lines = GameReport::capture(sim.world()).sounds;
        for line in lines.into_iter().skip(seen.len()) {
            seen.push((frame, line));
        }
    }
    seen
}

#[test]
fn a_dropped_crate_knocks_on_the_same_frame_every_run() {
    let first = run("drop");
    assert!(!first.is_empty(), "the landing knocked");
    let (frame, line) = &first[0];
    assert!(
        line.starts_with("container 1 knock.sound.ron sfx sounds/knock.wav "),
        "{line}"
    );
    assert!(line.contains(" at "), "where the crate is: {line}");
    // A 3.5 m fall takes about 0.85 s: not before half a second, nor after a second.
    assert!((30..=60).contains(frame), "frame {frame}");
    // Rate-limited: a bounce within half a second of the landing makes no second knock.
    if let Some((second, _)) = first.get(1) {
        assert!(second - frame >= 30, "{first:?}");
    }
    assert_eq!(first, run("drop_again"), "the same frames and voices");
}

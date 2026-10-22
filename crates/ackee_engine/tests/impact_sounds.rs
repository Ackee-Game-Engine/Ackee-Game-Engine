//! Impact sounds (Phase 40f) in a headless run: a crate dropped on the ground knocks once, on
//! the same tick every run, and gameplay hears no force event it did not ask for; two crates
//! landing on one floor both knock; and a knock harder than a stricter rule's threshold is heard
//! though the contact began under it.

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

const SECTION: &str = r#"
[[impact]]
materials = ["default", "*"]
container = "knock.sound.ron"
threshold = 100.0
min_interval = 0.5
"#;

fn start(name: &str) -> Simulation {
    start_with(name, SCENE, SECTION)
}

fn start_with(name: &str, scene: &str, section: &str) -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/impact_sounds")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), scene).unwrap();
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
    let section: ackee_project::AudioSection = toml::from_str(section).unwrap();
    ackee_engine::audio::configure_mix(sim.world_mut(), &section).unwrap();
    sim
}

/// The report's sound lines and the frame each first appeared on.
fn run(name: &str) -> Vec<(usize, String)> {
    lines_of(start(name), 150, |_, _| {})
}

/// `frames` frames of a started run, `each` called before every frame, and the report's sound
/// lines with the frame each first appeared on.
fn lines_of(
    mut sim: Simulation,
    frames: usize,
    mut each: impl FnMut(usize, &mut Simulation),
) -> Vec<(usize, String)> {
    let mut seen = Vec::new();
    for frame in 1..=frames {
        each(frame, &mut sim);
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

/// Two crates landing a few frames apart on the same floor both knock: the floor does not move,
/// so it is never rate-limited, and the second crate's landing is a hit of its own.
#[test]
fn two_crates_landing_on_one_floor_both_knock() {
    const TWO: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (name: Some("Ground"), rigid_body: Some((kind: Fixed)),
     collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
    (name: Some("Left"), transform: (translation: (-2.0, 4.0, 0.0)),
     rigid_body: Some((mass: Some(20.0))),
     collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5)), restitution: 0.2))),
    (name: Some("Right"), transform: (translation: (2.0, 4.3, 0.0)),
     rigid_body: Some((mass: Some(20.0))),
     collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5)), restitution: 0.2))),
])"#;
    let lines = lines_of(start_with("two_crates", TWO, SECTION), 120, |_, _| {});
    let knocks: Vec<&(usize, String)> = lines
        .iter()
        .filter(|(_, line)| line.starts_with("container "))
        .collect();
    assert!(knocks.len() >= 2, "both landings knock: {lines:?}");
    let (first, second) = (knocks[0], knocks[1]);
    let x = |line: &str| -> f32 {
        let (_, at) = line.split_once(" at ").expect("a place");
        at.split(' ').next().unwrap().parse().unwrap()
    };
    assert!(x(&first.1) < -1.5, "the left crate first: {first:?}");
    assert!(x(&second.1) > 1.5, "then the right: {second:?}");
    // Fewer than `min_interval`'s thirty frames apart: the floor's knock did not hold it back.
    assert!(
        second.0 > first.0 && second.0 - first.0 < 30,
        "{first:?} then {second:?}"
    );
}

/// A contact that starts gently, over the lowest rule's threshold but under its own, and then
/// takes a hard knock, knocks then: what counts is crossing the pair's own rule's threshold.
#[test]
fn a_knock_over_a_stricter_threshold_is_heard_after_a_gentle_start() {
    // The crate starts resting on the ground: about 200 N on the contact from the first step,
    // over the glass rule's 10 (the lowest, so the physics reports it) and under its own 1,500.
    const RESTING: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (name: Some("Ground"), rigid_body: Some((kind: Fixed)),
     collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
    (name: Some("Crate"), transform: (translation: (0.0, 1.0, 0.0)),
     rigid_body: Some((mass: Some(20.0))),
     collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5))))),
])"#;
    const RULES: &str = r#"
[[impact]]
materials = ["glass.physmat.ron", "*"]
container = "knock.sound.ron"
threshold = 10.0

[[impact]]
materials = ["default", "*"]
container = "knock.sound.ron"
threshold = 1500.0
min_interval = 0.1
"#;
    let kick = 60;
    let lines = lines_of(
        start_with("strict_threshold", RESTING, RULES),
        90,
        |frame, sim| {
            if frame == kick {
                let world = sim.world_mut();
                let crate_entity = world
                    .query_ref::<(ackee_engine::ecs::Entity, &ackee_scene::Name)>()
                    .find(|(_, name)| name.0 == "Crate")
                    .map(|(entity, _)| entity)
                    .unwrap();
                // Driven into the ground at 6 m/s: a few thousand newtons for a step.
                world
                    .resource_mut::<Physics>()
                    .unwrap()
                    .set_linear_velocity(
                        crate_entity,
                        ackee_engine::core::math::Vec3::new(0.0, -6.0, 0.0),
                    );
            }
        },
    );
    let knocks: Vec<usize> = lines
        .iter()
        .filter(|(_, line)| line.starts_with("container "))
        .map(|(frame, _)| *frame)
        .collect();
    assert!(
        knocks.iter().all(|frame| *frame >= kick),
        "resting is not a knock: {lines:?}"
    );
    assert!(
        knocks.iter().any(|frame| (kick..kick + 4).contains(frame)),
        "the kick knocks: {lines:?}"
    );
}

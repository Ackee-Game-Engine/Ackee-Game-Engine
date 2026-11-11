//! Phase 45c: perception, in a real headless run.
//!
//! A watcher looks north down a yard with a wall in it. One target stands in the open, one
//! behind the wall and one behind the watcher; noises are made near and far, by gameplay and
//! by positional sounds; and a crowd of watchers and targets is run at one thread and at four.
//! No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::audio::{Bus, Spatial};
use ackee_engine::blackboard::{BlackboardValue, blackboard_get};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::perception::{Sense, perceived, perceives_entity, report_damage, report_noise};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::{App, Simulation};

const WATCHER: &str = r#"perception: Some((
    sight: Some((range: 20.0, angle: 120.0, eye_height: 1.6)),
    hearing: Some((sensitivity: 1.0)),
    damage: true,
    memory: 0.5,
    target_key: Some("target"),
    location_key: Some("last_sensed"),
)),
blackboard: Some((keys: [(name: "target", type: Entity), (name: "last_sensed", type: Vector)])),
perceivable: Some((team: "monsters", height: 1.6))"#;

fn assets(name: &str, entities: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/perception")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        format!(
            r#"(entities: [
                (name: Some("Camera"), camera: Some(())),
                (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
                 collider: Some((shape: Cuboid(half_extents: (40.0, 0.5, 40.0))))),
                {entities}
            ])"#
        ),
    )
    .unwrap();
    dir
}

fn run(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().expect("the scene starts")
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn target(name: &str, x: f32, z: f32) -> String {
    format!(
        r#"(name: Some("{name}"), transform: (translation: ({x}, 1.0, {z})),
            collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4))),
            perceivable: Some((team: "player", height: 0.6))),"#
    )
}

fn yard(name: &str) -> Simulation {
    let entities = format!(
        r#"(name: Some("Watcher"), transform: (translation: (0.0, 0.0, 0.0)), {WATCHER}),
           (name: Some("Wall"), transform: (translation: (3.0, 1.5, -4.0)),
            collider: Some((shape: Cuboid(half_extents: (1.0, 1.5, 0.25))))),
           {}
           {}
           {}"#,
        target("Open", 0.0, -8.0),
        target("Hidden", 6.0, -8.0),
        target("Behind", 0.0, 8.0),
    );
    run(&assets(name, &entities))
}

#[test]
fn a_target_behind_a_wall_is_not_seen() {
    let mut sim = yard("wall");
    for _ in 0..3 {
        sim.step().unwrap();
    }
    let world = sim.world();
    let watcher = named(world, "Watcher");
    let (open, hidden, behind) = (
        named(world, "Open"),
        named(world, "Hidden"),
        named(world, "Behind"),
    );
    assert_eq!(perceives_entity(world, watcher, open), Some(Sense::Sight));
    assert_eq!(
        perceives_entity(world, watcher, hidden),
        None,
        "the wall is in the way"
    );
    assert_eq!(
        perceives_entity(world, watcher, behind),
        None,
        "out of the cone"
    );
    assert_eq!(
        blackboard_get(world, watcher, "target"),
        Some(BlackboardValue::Entity(open.to_bits()))
    );
    assert_eq!(
        blackboard_get(world, watcher, "last_sensed"),
        Some(BlackboardValue::Vector([0.0, 1.0, -8.0]))
    );
}

#[test]
fn what_is_out_of_sight_is_remembered_for_a_while() {
    let mut sim = yard("memory");
    // Two steps: nothing is seen on the first, before the physics has taken in the scene.
    sim.step().unwrap();
    sim.step().unwrap();
    let open = named(sim.world(), "Open");
    let watcher = named(sim.world(), "Watcher");
    // Behind the watcher now: remembered for half a second (thirty steps), then forgotten.
    sim.world_mut()
        .insert(open, Transform::from_xyz(0.0, 1.0, 12.0))
        .unwrap();
    for _ in 0..20 {
        sim.step().unwrap();
    }
    assert_eq!(
        perceives_entity(sim.world(), watcher, open),
        Some(Sense::Sight)
    );
    for _ in 0..20 {
        sim.step().unwrap();
    }
    assert_eq!(perceives_entity(sim.world(), watcher, open), None);
    assert_eq!(
        blackboard_get(sim.world(), watcher, "target"),
        Some(BlackboardValue::Entity(0))
    );
}

#[test]
fn a_sound_beyond_its_loudness_radius_is_not_heard() {
    let entities = format!(
        r#"(name: Some("Watcher"), transform: (translation: (0.0, 0.0, 0.0)), {WATCHER}),
           {}"#,
        target("Noisy", 0.0, 9.0)
    );
    let mut sim = run(&assets("noise", &entities));
    sim.step().unwrap();
    let watcher = named(sim.world(), "Watcher");
    let noisy = named(sim.world(), "Noisy");
    let heard = |sim: &Simulation| perceives_entity(sim.world(), watcher, noisy);

    // Nine metres behind, as loud as eight: not heard. As loud as ten: heard.
    report_noise(sim.world_mut(), Vec3::new(0.0, 1.0, 9.0), 8.0, Some(noisy));
    sim.step().unwrap();
    assert_eq!(heard(&sim), None);
    report_noise(sim.world_mut(), Vec3::new(0.0, 1.0, 9.0), 10.0, Some(noisy));
    sim.step().unwrap();
    assert_eq!(heard(&sim), Some(Sense::Hearing));
    assert_eq!(
        blackboard_get(sim.world(), watcher, "target"),
        Some(BlackboardValue::Entity(noisy.to_bits()))
    );
    // Forgotten, then hurt: damage names who did it.
    for _ in 0..40 {
        sim.step().unwrap();
    }
    assert_eq!(heard(&sim), None);
    report_damage(sim.world_mut(), watcher, Some(noisy), 5.0);
    sim.step().unwrap();
    assert_eq!(heard(&sim), Some(Sense::Damage));
    for _ in 0..40 {
        sim.step().unwrap();
    }

    // A positional sound carries as far as it is heard at all: a noise from no one, which
    // moves only where the watcher last sensed something.
    let spatial = |max_distance| Spatial {
        max_distance,
        ..Spatial::default()
    };
    let far = Vec3::new(-7.0, 0.0, 0.0);
    ackee_engine::audio::play_at(
        sim.world_mut(),
        Bus::Sfx,
        "bang.wav",
        far,
        1.0,
        spatial(5.0),
        false,
    );
    sim.step().unwrap();
    sim.step().unwrap();
    assert!(
        perceived(sim.world(), watcher).is_empty(),
        "five metres do not reach seven"
    );
    ackee_engine::audio::play_at(
        sim.world_mut(),
        Bus::Sfx,
        "bang.wav",
        far,
        1.0,
        spatial(9.0),
        false,
    );
    sim.step().unwrap();
    sim.step().unwrap();
    let stimuli = perceived(sim.world(), watcher);
    assert_eq!(stimuli.len(), 1);
    assert_eq!(stimuli[0].source, None);
    assert_eq!(stimuli[0].sense, Sense::Hearing);
    assert_eq!(
        blackboard_get(sim.world(), watcher, "last_sensed"),
        Some(BlackboardValue::Vector([-7.0, 0.0, 0.0]))
    );
    assert_eq!(
        blackboard_get(sim.world(), watcher, "target"),
        Some(BlackboardValue::Entity(0))
    );
}

/// A crowd: watchers in a ring facing in, targets walking across, walls between. What every
/// watcher perceives, step by step, as text.
fn crowd() -> String {
    let mut entities = String::new();
    for i in 0..12 {
        let angle = std::f32::consts::TAU * i as f32 / 12.0;
        let (x, z) = (angle.cos() * 14.0, angle.sin() * 14.0);
        let yaw = x.atan2(z).to_degrees();
        entities += &format!(
            r#"(name: Some("Watcher {i}"), transform: (translation: ({x}, 0.0, {z}), rotation: (0.0, {yaw}, 0.0)), {WATCHER}),"#
        );
    }
    for i in 0..4 {
        let x = -6.0 + 4.0 * i as f32;
        entities += &format!(
            r#"(name: Some("Wall {i}"), transform: (translation: ({x}, 1.5, 2.0)),
                collider: Some((shape: Cuboid(half_extents: (1.0, 1.5, 0.25))))),"#
        );
    }
    for i in 0..8 {
        entities += &target(&format!("Runner {i}"), -9.0 + 2.5 * i as f32, -3.0);
    }
    let mut sim = run(&assets("crowd", &entities));
    let mut text = String::new();
    for step in 0..60 {
        let world = sim.world_mut();
        for i in 0..8 {
            let runner = named(world, &format!("Runner {i}"));
            let z = -3.0 + (step as f32 * 0.15 + i as f32).sin() * 8.0;
            world
                .insert(runner, Transform::from_xyz(-9.0 + 2.5 * i as f32, 1.0, z))
                .unwrap();
        }
        if step % 7 == 0 {
            report_noise(world, Vec3::new(step as f32 % 5.0, 0.0, 0.0), 9.0, None);
        }
        sim.step().unwrap();
        let world = sim.world();
        for i in 0..12 {
            let watcher = named(world, &format!("Watcher {i}"));
            for s in perceived(world, watcher) {
                text += &format!(
                    "{step} {i} {:?} {:?} {:.4} {:.4};",
                    s.source.map(|e| e.index()),
                    s.sense,
                    s.distance,
                    s.location.x
                );
            }
            text += &format!("{:?}\n", blackboard_get(world, watcher, "target"));
        }
    }
    text
}

#[test]
fn perception_is_the_same_at_one_thread_and_many() {
    let first = crowd();
    assert!(first.contains("Sight"), "the crowd saw something");
    if std::env::var_os("ACKEE_PERCEPTION_CHILD").is_some() {
        println!("PERCEPTION {}", first.replace('\n', "|"));
        return;
    }
    // `ackee_core::tasks` reads `ACKEE_THREADS` once per process.
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "perception_is_the_same_at_one_thread_and_many",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_PERCEPTION_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("PERCEPTION "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("PERCEPTION ").trim(),
            first.replace('\n', "|").trim(),
            "with ACKEE_THREADS={threads}"
        );
    }
}

/// Phase 45: a wall spawned mid-run is not seen through on its first tick. Perception runs
/// before the tick's physics step, so a wall made since the last one isn't in the world its
/// rays search yet; it blocks the sight line anyway.
#[test]
fn a_wall_spawned_mid_run_is_not_seen_through() {
    let mut sim = yard("spawned_wall");
    for _ in 0..3 {
        sim.step().unwrap();
    }
    let watcher = named(sim.world(), "Watcher");
    let behind = named(sim.world(), "Behind");
    assert_eq!(perceives_entity(sim.world(), watcher, behind), None);
    // In one tick: the target comes round in front of the watcher, and a wall goes up
    // between them.
    let world = sim.world_mut();
    world
        .insert(behind, Transform::from_xyz(-3.0, 1.0, -8.0))
        .unwrap();
    world.spawn_bundle((
        Transform::from_xyz(-1.5, 1.5, -4.0),
        ackee_engine::physics::Collider(ackee_engine::physics::ColliderDesc {
            shape: ackee_engine::physics::ShapeDesc::Cuboid {
                half_extents: [1.0, 1.5, 0.25],
            },
            ..Default::default()
        }),
    ));
    for step in 0..5 {
        sim.step().unwrap();
        assert_eq!(
            perceives_entity(sim.world(), watcher, behind),
            None,
            "the new wall is in the way from its first tick: step {step}"
        );
    }
    // Out from behind it, the target is seen.
    sim.world_mut()
        .insert(behind, Transform::from_xyz(-6.0, 1.0, -8.0))
        .unwrap();
    for _ in 0..2 {
        sim.step().unwrap();
    }
    assert_eq!(
        perceives_entity(sim.world(), watcher, behind),
        Some(Sense::Sight)
    );
}

/// Phase 87f: the touch and team senses. A guard standing on the intruder (a crate it fell
/// onto) feels it; its teammate, blind but near, knows of it from the guard, as a weaker sense;
/// a teammate too far away does not; and a touch gameplay reports is felt too.
#[test]
fn touch_is_felt_and_the_team_is_told() {
    let guard = |name: &str, x: f32, y: f32, body: &str| {
        format!(
            r#"(name: Some("{name}"), transform: (translation: ({x}, {y}, 0.0)), {body}
                collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4))),
                perception: Some((sight: None, damage: false, touch: true, team_sense: Some((radius: 6.0)), memory: 0.5)),
                perceivable: Some((team: "guards", height: 1.6))),"#
        )
    };
    let entities = format!(
        "{}{}{}{}",
        r#"(name: Some("Intruder"), transform: (translation: (0.0, 0.25, 0.0)),
            collider: Some((shape: Cuboid(half_extents: (1.0, 0.25, 1.0)))),
            perceivable: Some((team: "player", height: 0.25))),"#,
        guard(
            "Toucher",
            0.0,
            1.5,
            "rigid_body: Some((kind: Dynamic, lock_rotations: true)),"
        ),
        guard("Mate", 4.0, 1.0, ""),
        guard("Far", 30.0, 1.0, ""),
    );
    let run_once = |name: &str| {
        let mut sim = run(&assets(name, &entities));
        for _ in 0..30 {
            sim.step().unwrap();
        }
        let world = sim.world();
        let intruder = named(world, "Intruder");
        let senses = (
            perceives_entity(world, named(world, "Toucher"), intruder),
            perceives_entity(world, named(world, "Mate"), intruder),
            perceives_entity(world, named(world, "Far"), intruder),
        );
        // A reported touch on the far guard.
        let far = named(sim.world(), "Far");
        ackee_engine::perception::report_touch(sim.world_mut(), far, intruder);
        sim.step().unwrap();
        let reported = perceives_entity(sim.world(), far, intruder);
        // What the ABI answers (1.51 numbers the two senses).
        use ackee_script_host::AgentApi;
        let world = sim.world();
        let abi = [named(world, "Toucher"), named(world, "Mate"), far]
            .map(|e| ackee_engine::agent_api::EngineAgents.perception_sense(world, e, intruder));
        assert_eq!(
            abi,
            [
                ackee_script_host::ffi::ACKEE_SENSE_TOUCH,
                ackee_script_host::ffi::ACKEE_SENSE_TEAM,
                ackee_script_host::ffi::ACKEE_SENSE_TOUCH
            ]
        );
        (senses, reported)
    };
    let (senses, reported) = run_once("senses_a");
    assert_eq!(senses.0, Some(Sense::Touch), "standing on it");
    assert_eq!(senses.1, Some(Sense::Team), "told by the toucher");
    assert_eq!(senses.2, None, "too far to be told");
    assert_eq!(reported, Some(Sense::Touch));
    assert_eq!((senses, reported), run_once("senses_b"));
}

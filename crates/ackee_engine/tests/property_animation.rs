//! Property clips (Phase 42a) in a headless run: a door's hinge turns and a lamp's intensity
//! flickers on the fixed tick, each tick reading what the clip says at that time, and a track
//! naming a field that is not there is skipped while the rest play.

use std::path::PathBuf;

use ackee_core::math::Quat;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::property_animation::{PropertyAnimator, evaluate};
use ackee_engine::{App, Simulation};
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_scene::Transform;

const SCENE: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (name: Some("Door"),
     property_animation: Some((clip: "door.propclip.ron")),
     children: [
        (name: Some("Hinge")),
        (name: Some("Lamp"), point_light: Some((intensity: 100.0, range: 5.0))),
     ]),
])"#;

/// The hinge turns a quarter round in a second and back, smoothly; the lamp steps between two
/// brightnesses; one track names a field lamps no longer have.
const CLIP: &str = r#"(
    tracks: [
        (target: "Hinge", component: "Transform", field: "rotation", keys: [
            (time: 0.0, value: [0.0, 0.0, 0.0, 1.0], ease: Smooth),
            (time: 1.0, value: [0.0, 0.70710677, 0.0, 0.70710677], ease: Smooth),
            (time: 2.0, value: [0.0, 0.0, 0.0, 1.0]),
        ]),
        (target: "Lamp", component: "PointLight", field: "intensity", keys: [
            (time: 0.0, value: 100.0, ease: Step),
            (time: 0.5, value: 20.0, ease: Step),
            (time: 0.75, value: 100.0),
        ]),
        (target: "Lamp", component: "PointLight", field: "flicker", keys: [(time: 0.0, value: 1.0)]),
    ],
)"#;

fn start() -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/property_animation");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
    std::fs::write(dir.join("door.propclip.ron"), CLIP).unwrap();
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
    app.into_simulation().expect("the scene starts")
}

fn named(sim: &Simulation, name: &str) -> ackee_ecs::Entity {
    sim.world()
        .query_ref::<(ackee_ecs::Entity, &ackee_scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"))
}

#[test]
fn fields_follow_the_clip_tick_by_tick() {
    let mut sim = start();
    let (door, hinge, lamp) = (
        named(&sim, "Door"),
        named(&sim, "Hinge"),
        named(&sim, "Lamp"),
    );
    let clip = sim
        .world()
        .get::<PropertyAnimator>(door)
        .expect("playing")
        .clip
        .clone();
    let step = sim
        .world()
        .resource::<ackee_core::FixedTime>()
        .map(ackee_core::FixedTime::step_secs)
        .unwrap();
    let mut ticks = 0u32;
    while ticks < 150 {
        sim.step().unwrap();
        let animator = sim.world().get::<PropertyAnimator>(door).unwrap();
        let time = animator.time;
        ticks = (time / step).round() as u32;
        // The hinge reads what the clip says at the clip's time.
        let Some(PropertyValue::Quat(want)) = evaluate(&clip.tracks[0], time, &TypeDesc::Quat)
        else {
            panic!()
        };
        let got = sim.world().get::<Transform>(hinge).unwrap().rotation;
        assert!(
            got.abs_diff_eq(Quat::from_array(want), 1e-5),
            "tick {ticks}"
        );
        let intensity = sim
            .world()
            .get::<ackee_render::PointLight>(lamp)
            .unwrap()
            .intensity;
        let Some(PropertyValue::F32(want)) = evaluate(&clip.tracks[1], time, &TypeDesc::F32) else {
            panic!()
        };
        assert_eq!(intensity, want, "tick {ticks}");
        if !animator.playing {
            break;
        }
    }
    let animator = sim.world().get::<PropertyAnimator>(door).unwrap();
    assert!(
        !animator.playing,
        "a clip that does not loop stops at its end"
    );
    assert_eq!(animator.time, 2.0);
    // At the end: the hinge closed again and the lamp back up.
    let rotation = sim.world().get::<Transform>(hinge).unwrap().rotation;
    assert!(rotation.abs_diff_eq(Quat::IDENTITY, 1e-5));
    assert_eq!(
        sim.world()
            .get::<ackee_render::PointLight>(lamp)
            .unwrap()
            .intensity,
        100.0
    );
}

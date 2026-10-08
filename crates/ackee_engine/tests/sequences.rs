//! Sequences (Phase 42b), driven tick by tick on a world of their own: moments happen once
//! each, in track order, on the ticks whose step reaches them; a sequence stopped part way
//! leaves what its `stop` setting says; a camera blend hands over to the camera cut to.

use std::path::Path;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_engine::sequences::{self, play_desc, play_sequences};
use ackee_render::{Camera, PointLight};
use ackee_scene::format::SequenceDesc;
use ackee_scene::{EngineRequests, Name, Transform};

fn world() -> World {
    let mut world = World::new();
    world.insert_resource(ackee_core::FixedTime::default());
    world.insert_resource(ackee_engine::engine_components::engine_components());
    world.insert_resource(EngineRequests::default());
    world
}

fn sequence(text: &str) -> SequenceDesc {
    ron::from_str(text).unwrap_or_else(|e| panic!("{e}"))
}

fn sounds(world: &World) -> Vec<String> {
    world
        .resource::<EngineRequests>()
        .unwrap()
        .sounds
        .iter()
        .map(|(s, _)| s.clone())
        .collect()
}

#[test]
fn moments_happen_once_each_in_track_order_on_their_ticks() {
    let mut world = world();
    // At 60 ticks a second: 0 is reached by the first tick, 0.04 by the third, 0.09 by the
    // sixth. Two sounds at one time play in the order the track lists them.
    let desc = sequence(
        r#"(audio: [
            (time: 0.0, sound: "a.wav"),
            (time: 0.04, sound: "b.wav"),
            (time: 0.04, sound: "c.wav"),
            (time: 0.09, sound: "d.wav"),
        ])"#,
    );
    let handle = play_desc(&mut world, desc, Path::new("moments.sequence.ron"));
    let mut heard = Vec::new();
    for tick in 1..=8 {
        play_sequences(&mut world);
        let now = sounds(&world);
        heard.push((
            tick,
            now[heard
                .iter()
                .map(|(_, s): &(u32, Vec<String>)| s.len())
                .sum::<usize>()..]
                .to_vec(),
        ));
    }
    let by_tick: Vec<(u32, Vec<String>)> =
        heard.into_iter().filter(|(_, s)| !s.is_empty()).collect();
    assert_eq!(
        by_tick,
        [
            (1, vec!["a.wav".to_owned()]),
            (3, vec!["b.wav".to_owned(), "c.wav".to_owned()]),
            (6, vec!["d.wav".to_owned()]),
        ]
    );
    // It ended with its last key and is gone.
    assert_eq!(sequences::time(&world, handle), None);
    let finished = &world.resource::<sequences::Sequences>().unwrap().finished;
    assert_eq!(finished, &[handle]);
}

fn lamp(world: &mut World) -> Entity {
    world.spawn_bundle((
        Name("Lamp".into()),
        Transform::from_xyz(0.0, 2.0, 0.0),
        PointLight {
            intensity: 100.0,
            ..Default::default()
        },
    ))
}

const DIM: &str = r#"(
    stop: STOP,
    properties: [
        (target: "Lamp", component: "PointLight", field: "intensity", keys: [
            (time: 0.0, value: 100.0), (time: 1.0, value: 0.0),
        ]),
        (target: "Lamp", component: "Transform", field: "translation", keys: [
            (time: 0.0, value: [0.0, 2.0, 0.0]), (time: 1.0, value: [4.0, 2.0, 0.0]),
        ]),
    ],
)"#;

#[test]
fn stopped_part_way_it_keeps_or_restores() {
    for (stop, want_intensity, want_x) in [("Keep", 50.0, 2.0), ("Restore", 100.0, 0.0)] {
        let mut world = world();
        let lamp = lamp(&mut world);
        let desc = sequence(&DIM.replace("STOP", stop));
        let handle = play_desc(&mut world, desc, Path::new("dim.sequence.ron"));
        for _ in 0..30 {
            play_sequences(&mut world);
        }
        let time = sequences::time(&world, handle).unwrap();
        assert!((time - 0.5).abs() < 1e-4, "{time}");
        assert!(sequences::stop(&mut world, handle));
        let intensity = world.get::<PointLight>(lamp).unwrap().intensity;
        let x = world.get::<Transform>(lamp).unwrap().translation.x;
        assert!(
            (intensity - want_intensity).abs() < 0.01,
            "{stop}: {intensity}"
        );
        assert!((x - want_x).abs() < 1e-3, "{stop}: {x}");
        assert!(!sequences::stop(&mut world, handle), "stopped once");
    }
}

#[test]
fn a_camera_blend_hands_over_to_the_camera_cut_to() {
    let mut world = world();
    let camera = |world: &mut World, name: &str, x: f32, active: bool| {
        world.spawn_bundle((
            Name(name.into()),
            Transform::from_xyz(x, 1.0, 5.0),
            Camera {
                active,
                ..Default::default()
            },
        ))
    };
    let wide = camera(&mut world, "Wide", 0.0, true);
    let close = camera(&mut world, "Close", 10.0, false);
    let desc = sequence(
        r#"(stop: Restore, length: 1.0, camera: [(time: 0.1, camera: "Close", blend: 0.5)])"#,
    );
    let handle = play_desc(&mut world, desc, Path::new("cut.sequence.ron"));
    let active = |world: &World| -> Vec<String> {
        world
            .query_ref::<(&Name, &Camera)>()
            .filter(|(_, c)| c.active)
            .map(|(n, _)| n.0.clone())
            .collect()
    };
    let mut xs = Vec::new();
    for tick in 1..=48 {
        play_sequences(&mut world);
        // The cut is reached on tick 6 and the blend ends on tick 36 (0.1 + 0.5 s).
        if (7..=35).contains(&tick) {
            assert_eq!(active(&world), ["Sequence camera"], "tick {tick}");
            let x = world
                .query_ref::<(&Name, &Transform)>()
                .find(|(n, _)| n.0 == "Sequence camera")
                .unwrap()
                .1
                .translation
                .x;
            xs.push(x);
        }
    }
    assert!(
        xs.windows(2).all(|w| w[1] >= w[0]),
        "it moves toward the close camera"
    );
    assert!(xs[0] > 0.0 && *xs.last().unwrap() < 10.0 && *xs.last().unwrap() > 9.0);
    assert_eq!(
        active(&world),
        ["Close"],
        "handed over at the end of the blend"
    );
    assert_eq!(
        world
            .query_ref::<&Name>()
            .filter(|n| n.0 == "Sequence camera")
            .count(),
        0
    );
    // Restored when it stops: the wide camera again.
    for _ in 0..20 {
        play_sequences(&mut world);
    }
    assert_eq!(sequences::time(&world, handle), None, "ended");
    assert_eq!(active(&world), ["Wide"]);
    let _ = (wide, close, Vec3::ZERO);
}

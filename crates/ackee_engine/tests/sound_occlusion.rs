//! Walls and rooms between the listener and a sound (Phase 40b), in a headless run.

use std::path::PathBuf;

use ackee_engine::audio::{Audio, Bus, Rolloff, SoundHandle, Spatial, write_wav};
use ackee_engine::core::math::Vec3;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::sound_occlusion::SoundOcclusion;
use ackee_engine::{App, Simulation};
use ackee_physics::CollisionLayers;

/// A camera at the origin and, 5 m along +X, a wall on the `walls` layer 6 m wide and high.
const WALLED: &str = r#"(entities: [
    (name: Some("Camera"), camera: Some(())),
    (name: Some("Wall"), transform: (translation: (5.0, 0.0, 0.0)),
     rigid_body: Some((kind: Fixed)),
     collider: Some((shape: Cuboid(half_extents: (0.2, 3.0, 3.0)), layer: "walls"))),
])"#;

/// Two rooms along X joined by a door at x = 4.1, the camera in the first. `{open}` is the
/// door's state.
const ROOMS: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 1.0, 0.0)), camera: Some(())),
    (name: Some("Hall"), transform: (translation: (0.0, 1.5, 0.0)),
     room: Some((half_extents: (4.0, 1.5, 4.0)))),
    (name: Some("Store"), transform: (translation: (8.2, 1.5, 0.0)),
     room: Some((half_extents: (4.0, 1.5, 4.0)))),
    (name: Some("Door"), transform: (translation: (4.1, 1.0, 2.0), rotation: (0.0, 90.0, 0.0)),
     portal: Some((size: (1.0, 2.0), open: {open}))),
])"#;

fn start(name: &str, scene: &str) -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/sound_occlusion")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), scene).unwrap();
    let samples: Vec<f32> = (0..22_050).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    write_wav(&dir.join("sounds/hum.wav"), 22_050, &samples).unwrap();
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
        physics_layers: CollisionLayers::new(&["walls".to_owned()], &[]).unwrap(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().expect("the scene starts");
    let section: ackee_project::AudioSection = toml::from_str(
        "[occlusion]\nlayer = \"walls\"\nattenuation_db = -15\nlow_pass = 900\nseconds = 0.25\n",
    )
    .unwrap();
    ackee_engine::audio::configure_mix(sim.world_mut(), &section).unwrap();
    sim
}

const SPATIAL: Spatial = Spatial {
    min_distance: 1.0,
    max_distance: 60.0,
    rolloff: Rolloff::Linear,
};

fn hum(sim: &mut Simulation, at: Vec3) -> SoundHandle {
    ackee_engine::audio::play_at(
        sim.world_mut(),
        Bus::Sfx,
        "sounds/hum.wav",
        at,
        1.0,
        SPATIAL,
        true,
    )
}

fn gain(sim: &Simulation, handle: SoundHandle) -> f32 {
    sim.world()
        .resource::<Audio>()
        .unwrap()
        .spatial_mix(handle)
        .unwrap()
        .gain
}

fn occlusion(sim: &Simulation, handle: SoundHandle) -> f32 {
    sim.world()
        .resource::<SoundOcclusion>()
        .and_then(|state| state.amounts.get(&handle).copied())
        .unwrap_or(0.0)
}

#[test]
fn a_wall_between_listener_and_source_lowers_it_by_the_set_amount() {
    let mut sim = start("wall", WALLED);
    let behind = hum(&mut sim, Vec3::new(10.0, 0.0, 0.0));
    // The mirror image of `behind` across the camera, with nothing in the way: the same
    // distance and the same angle off the camera's axis, so panning and the rear cue treat the
    // two alike.
    let beside = hum(&mut sim, Vec3::new(-10.0, 0.0, 0.0));
    sim.step().unwrap();
    // A quarter of a second at sixty ticks: fifteen ticks to get all the way.
    for _ in 0..20 {
        sim.step().unwrap();
    }
    assert_eq!(occlusion(&sim, behind), 1.0);
    assert_eq!(occlusion(&sim, beside), 0.0, "nothing between");
    let level = |g: f32| 20.0 * g.log10();
    // The wall is the whole difference.
    let lowered = level(gain(&sim, behind)) - level(gain(&sim, beside));
    assert!((lowered + 15.0).abs() < 1e-3, "{lowered} dB");
}

#[test]
fn occlusion_eases_in_over_its_time() {
    let mut sim = start("ease", WALLED);
    // Heard in the clear first, then moved behind the wall.
    let moving = hum(&mut sim, Vec3::new(-10.0, 0.0, 0.0));
    for _ in 0..3 {
        sim.step().unwrap();
    }
    assert_eq!(occlusion(&sim, moving), 0.0);
    sim.world_mut()
        .resource_mut::<Audio>()
        .unwrap()
        .set_position(moving, Vec3::new(10.0, 0.0, 0.0));
    let mut seen = Vec::new();
    for _ in 0..16 {
        sim.step().unwrap();
        seen.push(occlusion(&sim, moving));
    }
    assert!(seen.windows(2).all(|w| w[1] >= w[0]), "{seen:?}");
    assert!(
        seen[0] > 0.0 && seen[0] < 0.2,
        "a tick's share first: {seen:?}"
    );
    assert_eq!(*seen.last().unwrap(), 1.0);
    // The turn behind the wall is a report line, naming the frame it happened on.
    let lines = ackee_engine::game::GameReport::capture(sim.world()).sounds;
    assert!(
        lines
            .iter()
            .any(|line| line == &format!("occlusion {moving} 1 frame 4")),
        "{lines:?}"
    );
}

/// A sound that starts behind a wall is muffled from its first tick, so a footstep there is
/// not heard in the clear for the quarter of a second occlusion takes to ease in.
#[test]
fn a_sound_that_starts_behind_a_wall_starts_muffled() {
    let mut sim = start("starts_behind", WALLED);
    let behind = hum(&mut sim, Vec3::new(10.0, 0.0, 0.0));
    let beside = hum(&mut sim, Vec3::new(-10.0, 0.0, 0.0));
    sim.step().unwrap();
    assert_eq!(
        occlusion(&sim, behind),
        0.0,
        "not played until the frame's end"
    );
    sim.step().unwrap();
    assert_eq!(occlusion(&sim, behind), 1.0);
    assert_eq!(occlusion(&sim, beside), 0.0);
    let lines = ackee_engine::game::GameReport::capture(sim.world()).sounds;
    let occluded: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("occlusion "))
        .collect();
    assert_eq!(
        occluded,
        [&format!("occlusion {behind} 1 frame 2")],
        "{lines:?}"
    );
}

#[test]
fn a_sound_in_the_next_room_is_heard_through_the_door() {
    let mut sim = start("rooms_open", &ROOMS.replace("{open}", "true"));
    let source = Vec3::new(9.0, 1.0, -2.0);
    let handle = hum(&mut sim, source);
    for _ in 0..20 {
        sim.step().unwrap();
    }
    let audio = sim.world().resource::<Audio>().unwrap();
    let sound = audio.spatial_sound(handle).unwrap();
    let route = sound.route.expect("through the door");
    assert!((route.via - Vec3::new(4.1, 1.0, 2.0)).length() < 1e-4);
    assert!(
        route.length > source.distance(Vec3::new(0.0, 1.0, 0.0)),
        "the long way round"
    );
    assert_eq!(
        sound.occlusion, 0.0,
        "nothing between the camera and the door"
    );

    let mut shut = start("rooms_shut", &ROOMS.replace("{open}", "false"));
    let handle = hum(&mut shut, source);
    for _ in 0..20 {
        shut.step().unwrap();
    }
    let audio = shut.world().resource::<Audio>().unwrap();
    let sound = audio.spatial_sound(handle).unwrap();
    assert_eq!(sound.route, None);
    assert_eq!(sound.occlusion, 1.0, "every way is shut");
}

/// The occlusion of a few sounds about the wall, over a second of ticks, as text.
fn walled_run() -> String {
    let mut sim = start("threads", WALLED);
    let handles: Vec<SoundHandle> = (0..6)
        .map(|i| hum(&mut sim, Vec3::new(8.0, 0.0, -4.0 + i as f32 * 1.6)))
        .collect();
    let mut text = String::new();
    for _ in 0..60 {
        sim.step().unwrap();
        for handle in &handles {
            text += &format!("{:.6} ", occlusion(&sim, *handle));
        }
    }
    text
}

#[test]
fn occlusion_is_the_same_at_one_thread_and_many() {
    let first = walled_run();
    if std::env::var_os("ACKEE_OCCLUSION_CHILD").is_some() {
        println!("OCCLUSION {first}");
        return;
    }
    // `ackee_core::tasks` reads `ACKEE_THREADS` once per process.
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "occlusion_is_the_same_at_one_thread_and_many",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_OCCLUSION_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("OCCLUSION "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("OCCLUSION ").trim(),
            first.trim(),
            "with ACKEE_THREADS={threads}"
        );
    }
}

//! Cinematics (Phase 81a): what a sequence is cut from, driven tick by tick on a world of its
//! own -- curve tracks keyed with tangents, sub-sequences played into their parent, shots that
//! cut to their cameras, fades over the frame and takes posing a character.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_engine::anim::pose_keys::Take;
use ackee_engine::animation::Animator;
use ackee_engine::asset::animation::{Joint, JointPose, Skeleton};
use ackee_engine::sequences::{ScreenFade, play_desc, play_sequences};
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

fn intensity(world: &World, lamp: Entity) -> f32 {
    world.get::<PointLight>(lamp).unwrap().intensity
}

/// A directory of its own under the target's temporary space, emptied of what a last run left.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("ackee_cinematics_tests")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_curve_track_writes_its_curve_into_a_field_and_one_number_of_a_vector() {
    let mut world = world();
    let lamp = lamp(&mut world);
    let desc = sequence(
        r#"(curves: [
            (target: "Lamp", component: "PointLight", field: "intensity", curve: [
                (time: 0.0, value: 100.0, mode: Flat),
                (time: 0.5, value: 20.0),
                (time: 1.0, value: 60.0, mode: Free, in_tangent: -40.0),
            ]),
            (target: "Lamp", component: "Transform", field: "translation", channel: Some(0),
             curve: [(time: 0.0, value: 0.0), (time: 1.0, value: 3.0, mode: Linear)]),
        ])"#,
    );
    let curves = desc.curves.clone();
    play_desc(&mut world, desc, Path::new("curves.sequence.ron"));
    let step = ackee_core::FixedTime::default().step_secs();
    let mut time = 0.0f32;
    for _ in 0..60 {
        play_sequences(&mut world);
        time += step;
        let now = time.min(1.0);
        // The curve's own value, bit for bit: the sequence evaluates the 80d curve itself.
        assert_eq!(
            intensity(&world, lamp).to_bits(),
            curves[0].curve.evaluate(now).to_bits()
        );
        let at = world.get::<Transform>(lamp).unwrap().translation;
        assert_eq!(at.x.to_bits(), curves[1].curve.evaluate(now).to_bits());
        // The other numbers of the vector are the entity's own.
        assert_eq!((at.y, at.z), (2.0, 0.0));
    }
    // Eased, not straight: a quarter of the way to the dip it is already past a straight
    // line's quarter (the flat start's tangent bends it), and the dip is reached exactly.
    assert_eq!(curves[0].curve.evaluate(0.5), 20.0);
}

#[test]
fn a_curve_track_keys_a_rotation_by_its_angles() {
    let mut world = world();
    let cube = world.spawn_bundle((Name("Cube".into()), Transform::default()));
    let desc = sequence(
        r#"(curves: [(target: "Cube", component: "Transform", field: "rotation", channel: Some(1),
            curve: [(time: 0.0, value: 0.0), (time: 0.5, value: 90.0, mode: Linear)])])"#,
    );
    play_desc(&mut world, desc, Path::new("turn.sequence.ron"));
    for _ in 0..30 {
        play_sequences(&mut world);
    }
    let rotation = world.get::<Transform>(cube).unwrap().rotation;
    let want = Quat::from_rotation_y(90f32.to_radians());
    assert!(rotation.angle_between(want) < 1e-3, "{rotation:?}");
}

#[test]
fn a_sub_sequence_plays_its_stretch_where_it_is_placed() {
    let dir = scratch("sub");
    // The child: a sound at 0.25 (before the stretch), 0.5 and 1.5 (inside), 2.5 (after), and
    // its lamp from 10 to 50 over its first two seconds.
    std::fs::write(
        dir.join("child.sequence.ron"),
        r#"(
            audio: [
                (time: 0.25, sound: "early.wav"),
                (time: 0.5, sound: "start.wav"),
                (time: 1.5, sound: "end.wav"),
                (time: 2.5, sound: "late.wav"),
            ],
            properties: [(target: "Lamp", component: "PointLight", field: "intensity", keys: [
                (time: 0.0, value: 10.0), (time: 2.0, value: 50.0),
            ])],
        )"#,
    )
    .unwrap();
    let mut world = world();
    let lamp = lamp(&mut world);
    // Seconds 0.5 to 1.5 of the child, from the parent's 1.0; the parent runs to 3.
    let desc = sequence(
        r#"(length: 3.0, subsequences: [(time: 1.0, sequence: "child.sequence.ron",
            start: 0.5, length: 1.0)])"#,
    );
    play_desc(&mut world, desc, &dir.join("parent.sequence.ron"));
    let mut heard = Vec::new();
    let mut seen = 0;
    let mut intensities = Vec::new();
    for tick in 1..=180u32 {
        play_sequences(&mut world);
        let sounds = &world.resource::<EngineRequests>().unwrap().sounds;
        for (sound, _) in &sounds[seen..] {
            heard.push((tick, sound.clone()));
        }
        seen = sounds.len();
        intensities.push(intensity(&world, lamp));
    }
    // The ticks whose step reaches 1.0 s and 2.0 s, by the sequence's own clock: the child's
    // 0.5 and 1.5.
    let step = ackee_core::FixedTime::default().step_secs();
    let mut clock = Vec::new();
    let mut time = 0.0f32;
    for _ in 0..180 {
        time += step;
        clock.push(time);
    }
    let reaching = |t: f32| clock.iter().position(|&c| c >= t).unwrap() as u32 + 1;
    assert_eq!(
        heard,
        [
            (reaching(1.0), "start.wav".to_owned()),
            (reaching(2.0), "end.wav".to_owned())
        ]
    );
    // Untouched before the stretch, the child's ramp inside it (its 0.5 s is 20), and held at
    // its end (its 1.5 s is 40) after.
    let first = reaching(1.0) as usize - 1;
    assert_eq!(intensities[first - 1], 100.0);
    // The first tick inside it is a little past 1.0 s: the ramp's value there.
    let at = clock[first] - 0.5;
    let want = 10.0 + 40.0 * at / 2.0;
    assert!(
        (intensities[first] - want).abs() < 1e-3,
        "{}",
        intensities[first]
    );
    assert!((intensities[89] - 30.0).abs() < 0.1, "{}", intensities[89]);
    assert_eq!(intensities[150], 40.0);
    assert_eq!(intensities[150], intensities[179]);
}

#[test]
fn a_sequence_inside_itself_is_refused() {
    let mut load = |path: &str| -> Result<SequenceDesc, String> {
        Ok(sequence(&format!(
            r#"(subsequences: [(time: 0.0, sequence: "{}")])"#,
            match path {
                "a" => "b",
                _ => "a",
            }
        )))
    };
    let top = sequence(r#"(subsequences: [(time: 0.0, sequence: "a")])"#);
    let error = top.flatten(&mut load).unwrap_err();
    assert!(error.contains("inside itself"), "{error}");
}

#[test]
fn shots_cut_to_their_cameras_and_name_the_time() {
    let mut world = world();
    let wide = world.spawn_bundle((
        Name("Wide".into()),
        Transform::default(),
        Camera {
            active: true,
            ..Default::default()
        },
    ));
    let close = world.spawn_bundle((
        Name("Close".into()),
        Transform::default(),
        Camera {
            active: false,
            ..Default::default()
        },
    ));
    let desc = sequence(
        r#"(shots: [
            (name: "Close up", start: 0.5, end: 1.0, camera: "Close"),
            (name: "Establishing", start: 0.0, end: 0.5, camera: "Wide"),
        ])"#,
    );
    assert_eq!(desc.shot_at(0.2).unwrap().name, "Establishing");
    assert_eq!(desc.shot_at(0.7).unwrap().name, "Close up");
    assert!(desc.shot_at(1.0).is_none());
    play_desc(&mut world, desc, Path::new("shots.sequence.ron"));
    let active = |world: &World| {
        (
            world.get::<Camera>(wide).unwrap().active,
            world.get::<Camera>(close).unwrap().active,
        )
    };
    for _ in 0..29 {
        play_sequences(&mut world);
    }
    assert_eq!(active(&world), (true, false));
    play_sequences(&mut world);
    assert_eq!(
        active(&world),
        (false, true),
        "cut on the tick reaching 0.5 s"
    );
}

#[test]
fn fades_move_from_where_the_last_left_them() {
    let desc = sequence(
        r#"(fades: [
            (time: 0.0, seconds: 1.0, to: 1.0),
            (time: 2.0, seconds: 0.5, to: 0.0, color: (1.0, 1.0, 1.0)),
        ])"#,
    );
    assert_eq!(desc.fade_at(0.0).0, 0.0);
    assert!((desc.fade_at(0.5).0 - 0.5).abs() < 1e-6);
    assert_eq!(desc.fade_at(1.5), (1.0, [0.0; 3]));
    assert!((desc.fade_at(2.25).0 - 0.5).abs() < 1e-6);
    assert_eq!(desc.fade_at(2.25).1, [1.0; 3]);
    assert_eq!(desc.fade_at(3.0).0, 0.0);

    // Played, the fade is the world's; `Restore` takes it away at the end, `Keep` leaves it.
    for (stop, left) in [("Keep", true), ("Restore", false)] {
        let mut world = world();
        let desc = sequence(&format!(
            "(stop: {stop}, fades: [(time: 0.0, seconds: 0.5, to: 1.0)])"
        ));
        play_desc(&mut world, desc, Path::new("fade.sequence.ron"));
        for _ in 0..15 {
            play_sequences(&mut world);
        }
        let fade = *world.resource::<ScreenFade>().unwrap();
        assert!((fade.amount - 0.5).abs() < 1e-4, "{fade:?}");
        for _ in 0..20 {
            play_sequences(&mut world);
        }
        assert_eq!(world.resource::<ScreenFade>().is_some(), left, "{stop}");
    }
}

fn arm_skeleton() -> Skeleton {
    let joint = |name: &str, parent: Option<usize>, y: f32| Joint {
        name: name.into(),
        parent,
        rest: JointPose {
            translation: Vec3::new(0.0, y, 0.0),
            ..Default::default()
        },
    };
    Skeleton {
        joints: vec![joint("shoulder", None, 1.5), joint("elbow", Some(0), 0.3)],
        inverse_bind: vec![Mat4::IDENTITY; 2],
        root: Mat4::IDENTITY,
    }
}

#[test]
fn a_take_poses_its_character_for_its_length_then_lets_go() {
    let dir = scratch("take");
    let take_text = r#"(length: 0.5, tracks: [
        (control: Joint("elbow"), x: [(time: 0.0, value: 0.0), (time: 0.5, value: 1.2)]),
    ])"#;
    std::fs::write(dir.join("wave.take.ron"), take_text).unwrap();
    let take = Take::parse(take_text, Path::new("wave.take.ron")).unwrap();
    let skeleton = arm_skeleton();
    let mut world = world();
    let arm = world.spawn_bundle((
        Name("Arm".into()),
        Transform::default(),
        Animator::new(Arc::new(skeleton.clone()), Arc::new(Vec::new())),
    ));
    let desc =
        sequence(r#"(length: 1.0, takes: [(time: 0.25, target: "Arm", take: "wave.take.ron")])"#);
    play_desc(&mut world, desc, &dir.join("wave.sequence.ron"));
    let step = ackee_core::FixedTime::default().step_secs();
    let mut time = 0.0f32;
    let mut posed_ticks = 0;
    for tick in 1..=60u32 {
        play_sequences(&mut world);
        time += step;
        let overrides = world.get::<Animator>(arm).unwrap().overrides().to_vec();
        if time < 0.25 {
            assert!(overrides.iter().all(Option::is_none), "tick {tick}");
        } else if time <= 0.75 {
            let want = take.pose_at(&skeleton, None, None, time - 0.25);
            let elbow = overrides[1].expect("posed");
            assert_eq!(elbow.pose.rotation, want[1].rotation, "tick {tick}");
            posed_ticks += 1;
        } else if time > 0.75 + step {
            assert!(
                overrides.iter().all(Option::is_none),
                "let go by tick {tick}"
            );
        }
    }
    assert!(posed_ticks >= 29, "{posed_ticks}");
}

/// A dolly shot (Phase 81b): a camera on a rail, moved along it by a sequence keying
/// `CineCamera.rail_position`, aimed at the hero and focused on him.
fn dolly(world: &mut World) -> (Entity, Entity) {
    use ackee_engine::cine_cameras::CineCamera;
    let hero = world.spawn_bundle((Name("Hero".into()), Transform::from_xyz(0.0, 1.0, 0.0)));
    let rig = ron::from_str(
        r#"(
            rail: Some((points: [(-4.0, 1.6, 6.0), (0.0, 1.6, 7.0), (4.0, 1.6, 6.0)])),
            look_at: Some((target: "Hero", offset: (0.0, 0.6, 0.0))),
            focus: Some((target: "Hero", offset: 0.0, lag: 0.2)),
        )"#,
    )
    .unwrap();
    let camera = world.spawn_bundle((
        Name("Dolly".into()),
        Transform::default(),
        Camera {
            physical: Some(Default::default()),
            ..Default::default()
        },
        CineCamera::new(rig),
    ));
    (hero, camera)
}

#[test]
fn a_sequence_moves_a_camera_along_its_rail_aimed_and_focused_on_its_target() {
    use ackee_engine::cine_cameras::{CineCamera, update_cine_cameras};
    let run = || {
        let mut world = world();
        let (hero, camera) = dolly(&mut world);
        let desc = sequence(
            r#"(curves: [(target: "Dolly", component: "CineCamera", field: "rail_position",
                curve: [(time: 0.0, value: 0.0, mode: Linear), (time: 1.0, value: 1.0, mode: Linear)])])"#,
        );
        play_desc(&mut world, desc, Path::new("dolly.sequence.ron"));
        let mut frames = Vec::new();
        // A second's ticks, and the one that reaches the end of the last key.
        for _ in 0..61 {
            play_sequences(&mut world);
            update_cine_cameras(&mut world);
            let pose = *world.get::<Transform>(camera).unwrap();
            let lens = world.get::<Camera>(camera).unwrap().physical.unwrap();
            let rig = world.get::<CineCamera>(camera).unwrap();
            frames.push((pose, lens.focus_distance, rig.controls.rail_position));
        }
        let hero_at = world.get::<Transform>(hero).unwrap().translation;
        (frames, hero_at)
    };
    let (frames, hero_at) = run();
    let rail = ackee_engine::cine_cameras::cine::RailDesc {
        points: vec![[-4.0, 1.6, 6.0], [0.0, 1.6, 7.0], [4.0, 1.6, 6.0]],
        closed: false,
    }
    .measure()
    .unwrap();
    for (pose, focus, position) in &frames {
        // Where the keyed share of the rail is, looking at the hero's head.
        let (want, _) = rail.sample(*position);
        assert!(pose.translation.distance(want) < 1e-5);
        let forward = pose.rotation * Vec3::NEG_Z;
        let to_head = (hero_at + Vec3::Y * 0.6 - pose.translation).normalize();
        assert!(forward.dot(to_head) > 0.9999, "{forward} {to_head}");
        assert!(*focus > 5.0 && *focus < 8.0, "{focus}");
    }
    // It ran the whole rail, from one end to the other.
    assert_eq!(frames.last().unwrap().2, 1.0);
    // And the same numbers again, bit for bit.
    let (again, _) = run();
    let bits = |f: &[(Transform, f32, f32)]| {
        f.iter()
            .map(|(t, focus, p)| {
                (
                    t.translation.to_array().map(f32::to_bits),
                    t.rotation.to_array().map(f32::to_bits),
                    focus.to_bits(),
                    p.to_bits(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(bits(&frames), bits(&again));
}

/// A run of "gameplay" (Phase 81d): a runner on a curving, turning, swelling path, and a cut
/// from one camera to another a third of the way through.
fn gameplay(world: &mut World, tick: u32) {
    let runner = ackee_engine::sequences::find_path(world, "Runner").unwrap();
    let t = tick as f32 / 60.0;
    if let Some(transform) = world.get_mut::<Transform>(runner) {
        transform.translation += Vec3::new(t.cos() * 0.05, (t * 3.0).sin() * 0.01, 0.031);
        transform.rotation =
            (transform.rotation * Quat::from_rotation_y(0.013 + t * 0.002)).normalize();
        transform.scale = Vec3::splat(1.0 + 0.1 * (t * 2.0).sin());
    }
    if tick == 20 {
        for (name, active) in [("Near", false), ("Far", true)] {
            let camera = ackee_engine::sequences::find_path(world, name).unwrap();
            world.get_mut::<Camera>(camera).unwrap().active = active;
        }
    }
}

fn take_world() -> World {
    let mut world = world();
    world.spawn_bundle((Name("Runner".into()), Transform::from_xyz(0.0, 0.0, 0.0)));
    world.spawn_bundle((Name("Still".into()), Transform::from_xyz(5.0, 0.0, 0.0)));
    for (name, active) in [("Near", true), ("Far", false)] {
        world.spawn_bundle((
            Name(name.into()),
            Transform::default(),
            Camera {
                active,
                ..Default::default()
            },
        ));
    }
    world
}

#[test]
fn a_recorded_take_plays_back_exactly() {
    use ackee_engine::take_recorder;
    let bits = |world: &World| {
        let runner = ackee_engine::sequences::find_path(world, "Runner").unwrap();
        let t = world.get::<Transform>(runner).unwrap();
        let far = ackee_engine::sequences::find_path(world, "Far").unwrap();
        (
            t.translation.to_array().map(f32::to_bits),
            t.rotation.to_array().map(f32::to_bits),
            t.scale.to_array().map(f32::to_bits),
            world.get::<Camera>(far).unwrap().active,
        )
    };
    // Recorded: the gameplay moves things, then the recorder keeps where they ended the tick.
    let mut recorded = take_world();
    take_recorder::start(&mut recorded, None);
    let mut truth = Vec::new();
    for tick in 1..=90 {
        gameplay(&mut recorded, tick);
        take_recorder::record_take(&mut recorded);
        truth.push(bits(&recorded));
    }
    let take = take_recorder::stop(&mut recorded).unwrap();
    assert_eq!(take.ticks, 90);
    // Written as a file and read back, as the player writes it.
    let dir = scratch("recorded");
    let path = dir.join("run.sequence.ron");
    std::fs::write(&path, take.to_ron()).unwrap();
    let desc = SequenceDesc::load(&path).unwrap();
    // A track for each part that moved, none for the entity that stood still, and the cut.
    let tracks: Vec<(&str, &str)> = desc
        .properties
        .iter()
        .map(|t| (t.target.as_str(), t.field.as_str()))
        .collect();
    assert_eq!(
        tracks,
        [
            ("Runner", "translation"),
            ("Runner", "rotation"),
            ("Runner", "scale")
        ]
    );
    assert_eq!(
        desc.camera
            .iter()
            .map(|c| c.camera.as_str())
            .collect::<Vec<_>>(),
        ["Near", "Far"]
    );
    // Played back on a world where no gameplay runs: the same bits on every tick.
    let mut played = take_world();
    play_desc(&mut played, desc, &path);
    for (tick, want) in truth.iter().enumerate() {
        play_sequences(&mut played);
        assert_eq!(bits(&played), *want, "tick {}", tick + 1);
    }
}

/// ABI 1.51 (Phase 81): what gameplay reaches through the engine's bridge -- a rig's keyable
/// numbers, its look-at and focus retargeted, the fade, and a take recorded into the save
/// directory.
#[test]
fn the_script_bridge_drives_rigs_reads_the_fade_and_records_takes() {
    use ackee_engine::action_api::EngineActions;
    use ackee_engine::cine_cameras::{CineCamera, update_cine_cameras};
    use ackee_engine::take_recorder;
    use ackee_script_host::ActionApi;
    use ackee_script_host::ffi::{ACKEE_CINE_CRANE_ARM, ACKEE_CINE_FOCUS_OFFSET, ACKEE_CINE_RAIL};
    let api = EngineActions;
    let mut world = world();
    let (hero, camera) = dolly(&mut world);
    let lamp = lamp(&mut world);
    // The keyable numbers, as a sequence's track keys them.
    assert_eq!(
        api.cine_camera_get(&world, camera, ACKEE_CINE_RAIL),
        Some(0.0)
    );
    assert!(api.cine_camera_set(&mut world, camera, ACKEE_CINE_RAIL, 0.5));
    assert!(api.cine_camera_set(&mut world, camera, ACKEE_CINE_CRANE_ARM, 2.0));
    assert!(!api.cine_camera_set(&mut world, camera, ACKEE_CINE_RAIL, f32::INFINITY));
    assert!(
        !api.cine_camera_set(&mut world, camera, 6, 1.0),
        "no such control"
    );
    assert!(
        !api.cine_camera_set(&mut world, lamp, ACKEE_CINE_RAIL, 0.5),
        "no rig"
    );
    assert_eq!(
        api.cine_camera_get(&world, camera, ACKEE_CINE_RAIL),
        Some(0.5)
    );
    assert_eq!(api.cine_camera_get(&world, camera, 6), None);
    assert_eq!(api.cine_camera_get(&world, lamp, ACKEE_CINE_RAIL), None);
    let rig = world.get::<CineCamera>(camera).unwrap();
    assert_eq!(
        (rig.controls.rail_position, rig.controls.crane_arm),
        (0.5, 2.0)
    );
    // Aimed at the lamp now, its offset kept; focused on it with a pull of a metre.
    assert!(api.cine_look_at(&mut world, camera, "Lamp", 0.0));
    assert!(api.cine_focus_on(&mut world, camera, "Lamp", 1.0, 0.0));
    assert!(!api.cine_look_at(&mut world, camera, "Lamp", -1.0));
    assert!(!api.cine_focus_on(&mut world, camera, "Lamp", f32::NAN, 0.0));
    assert!(!api.cine_look_at(&mut world, lamp, "Hero", 0.0), "no rig");
    let rig = world.get::<CineCamera>(camera).unwrap();
    let look = rig.desc.look_at.as_ref().unwrap();
    assert_eq!(
        (look.target.as_str(), look.offset),
        ("Lamp", [0.0, 0.6, 0.0])
    );
    assert_eq!(rig.desc.focus.as_ref().unwrap().target, "Lamp");
    assert_eq!(
        api.cine_camera_get(&world, camera, ACKEE_CINE_FOCUS_OFFSET),
        Some(1.0)
    );
    update_cine_cameras(&mut world);
    let pose = *world.get::<Transform>(camera).unwrap();
    let to_lamp = (Vec3::new(0.0, 2.6, 0.0) - pose.translation).normalize();
    assert!((pose.rotation * Vec3::NEG_Z).dot(to_lamp) > 0.9999);
    let focus = world
        .get::<Camera>(camera)
        .unwrap()
        .physical
        .unwrap()
        .focus_distance;
    // The lamp's depth along the view, and the metre's pull.
    let depth = (Vec3::new(0.0, 2.0, 0.0) - pose.translation).dot(pose.rotation * Vec3::NEG_Z);
    assert!((focus - (depth + 1.0)).abs() < 1e-3, "{focus} {depth}");
    // Turned off.
    assert!(api.cine_look_at(&mut world, camera, "", 0.0));
    assert!(api.cine_focus_on(&mut world, camera, "", 0.0, 0.0));
    let rig = world.get::<CineCamera>(camera).unwrap();
    assert!(rig.desc.look_at.is_none() && rig.desc.focus.is_none());

    // The fade a sequence lays over the frame.
    assert_eq!(api.screen_fade(&world), 0.0);
    play_desc(
        &mut world,
        sequence("(fades: [(time: 0.0, seconds: 1.0, to: 1.0)])"),
        Path::new("fade.sequence.ron"),
    );
    for _ in 0..30 {
        play_sequences(&mut world);
    }
    let fade = api.screen_fade(&world);
    assert_eq!(fade, world.resource::<ScreenFade>().unwrap().amount);
    assert!((fade - 0.5).abs() < 1e-3, "{fade}");

    // A take of the hero, written under the save directory.
    let dir = scratch("bridge");
    world.insert_resource(ackee_engine::game::GameAssets {
        root: dir.clone(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    assert!(
        !api.take_record_stop(&mut world, "takes/none.sequence.ron"),
        "none"
    );
    assert!(api.take_record_start(&mut world, Some(vec!["Hero".into()])));
    assert!(!api.take_record_start(&mut world, None), "one records");
    for tick in 1..=10 {
        world.get_mut::<Transform>(hero).unwrap().translation.x = tick as f32 * 0.1;
        take_recorder::record_take(&mut world);
    }
    for refused in [
        "../escape.sequence.ron",
        "/abs.sequence.ron",
        "takes/run.ron",
        "",
    ] {
        assert!(!api.take_record_stop(&mut world, refused), "{refused}");
    }
    assert!(
        world.resource::<take_recorder::TakeRecorder>().is_some(),
        "still recording"
    );
    assert!(api.take_record_stop(&mut world, "takes/run.sequence.ron"));
    assert!(world.resource::<take_recorder::TakeRecorder>().is_none());
    let desc = SequenceDesc::load(&dir.join("saves/takes/run.sequence.ron")).unwrap();
    assert_eq!(desc.properties.len(), 1);
    assert_eq!(desc.properties[0].target, "Hero");
    assert_eq!(desc.properties[0].keys.len(), 11, "the start and ten ticks");
    assert!(
        !api.take_record_stop(&mut world, "takes/run.sequence.ron"),
        "stopped"
    );
}

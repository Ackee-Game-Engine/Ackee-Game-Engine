//! Sequences (Phase 42b), driven tick by tick on a world of their own: moments happen once
//! each, in track order, on the ticks whose step reaches them; a sequence stopped part way
//! leaves what its `stop` setting says; a camera blend hands over to the camera cut to; events
//! call module and graph functions, which can stop or ask after their own sequence or another.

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
    let mut finished_on = Vec::new();
    for tick in 1..=8 {
        play_sequences(&mut world);
        let finished = &world.resource::<sequences::Sequences>().unwrap().finished;
        if !finished.is_empty() {
            finished_on.push((tick, finished.clone()));
        }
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
    // It ended with its last key and is gone; it was among the finished on that tick only, so
    // the list never grows.
    assert_eq!(sequences::time(&world, handle), None);
    assert_eq!(finished_on, [(6, vec![handle])]);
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

/// A graph component with three functions a sequence's events call: `look` asks after a
/// sequence's time, `halt` stops one, and `halt_other` stops one and then asks after it.
const CUE_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "own_time", type: "f32"),
        (name: "own_stopped", type: "bool"),
        (name: "other_stopped", type: "bool"),
        (name: "other_time", type: "f32"),
        (name: "looks", type: "i32"),
    ],
    functions: [
        (
            name: "look",
            inputs: [(name: "handle", type: "u32")],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "native.sequence_time"),
                (id: 3, key: "self.set.own_time"),
                (id: 4, key: "self.get.looks"),
                (id: 5, key: "math.Add.i32", pins: {"B": 1.0}),
                (id: 6, key: "self.set.looks"),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (1, "handle"), to: (2, "handle")),
                (from: (2, "Result"), to: (3, "Value")),
                (from: (3, "then"), to: (6, "exec")),
                (from: (4, "Value"), to: (5, "A")),
                (from: (5, "Result"), to: (6, "Value")),
            ],
        ),
        (
            name: "halt",
            inputs: [(name: "handle", type: "u32")],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "native.stop_sequence"),
                (id: 3, key: "self.set.own_stopped"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (1, "handle"), to: (2, "handle")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (2, "Result"), to: (3, "Value")),
            ],
        ),
        (
            name: "halt_other",
            inputs: [(name: "handle", type: "u32")],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "native.stop_sequence"),
                (id: 3, key: "self.set.other_stopped"),
                (id: 4, key: "native.sequence_time"),
                (id: 5, key: "self.set.other_time"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (1, "handle"), to: (2, "handle")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (2, "Result"), to: (3, "Value")),
                (from: (3, "then"), to: (5, "exec")),
                (from: (1, "handle"), to: (4, "handle")),
                (from: (4, "Result"), to: (5, "Value")),
            ],
        ),
    ],
)
"#;

/// The first sequence (handle 1): dims the lamp, calls a Rust module's function and the graph's,
/// stops the second sequence at 0.2 s and itself at 0.5 s. Nothing keyed after its own stop
/// happens: the look at the same moment, the look after it, and the sound.
const CUES: &str = r#"(
    stop: Restore,
    length: 1.0,
    properties: [
        (target: "Lamp", component: "PointLight", field: "intensity", keys: [
            (time: 0.0, value: 100.0), (time: 1.0, value: 0.0),
        ]),
    ],
    audio: [(time: 0.7, sound: "never.wav")],
    events: [
        (time: 0.05, target: "Bag", component: "probe_rust.Inventory", function: "add_item", args: ["key", 3.0]),
        (time: 0.1, target: "Cue", component: "cues.Cue", function: "look", args: [1.0]),
        (time: 0.2, target: "Cue", component: "cues.Cue", function: "halt_other", args: [2.0]),
        (time: 0.5, target: "Cue", component: "cues.Cue", function: "halt", args: [1.0]),
        (time: 0.5, target: "Cue", component: "cues.Cue", function: "look", args: [1.0]),
        (time: 0.6, target: "Cue", component: "cues.Cue", function: "look", args: [1.0]),
    ],
)"#;

/// The second sequence (handle 2), stopped by the first before its second sound.
const OTHER: &str = r#"(
    audio: [(time: 0.1, sound: "b.wav"), (time: 0.3, sound: "late.wav")],
)"#;

/// The Rust probe module, built as `ackee_script_host`'s own tests build it.
fn probe_rust() -> std::path::PathBuf {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = root.join("target/ackee-test-modules/a");
    let status = std::process::Command::new(env!("CARGO"))
        .args(["build", "-p", "probe_rust", "--target-dir"])
        .arg(&target)
        .env("ACKEE_PROBE_VARIANT", "a")
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(status.success(), "building probe_rust failed");
    target.join("debug").join(format!(
        "{}probe_rust{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ))
}

#[test]
fn events_call_gameplay_which_can_stop_and_ask_after_sequences() {
    use ackee_reflect::PropertyValue;
    use ackee_script_host::ScriptHost;

    let mut world = world();
    let lamp = lamp(&mut world);
    let mut host = ScriptHost::new();
    host.load_module(&mut world, probe_rust()).unwrap();
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/sequences/cues");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Cue.graph.ron"), CUE_GRAPH).unwrap();
    host.load_graph_module(&mut world, "cues", &dir)
        .unwrap_or_else(|e| panic!("{e}"));
    ackee_engine::action_api::install(&mut host);
    let bag = world.spawn_bundle((Name("Bag".into()), Transform::default()));
    host.add_script(&mut world, bag, "probe_rust.Inventory")
        .unwrap();
    let cue = world.spawn_bundle((Name("Cue".into()), Transform::default()));
    host.add_script(&mut world, cue, "cues.Cue").unwrap();
    let before = match host.call_function(&mut world, bag, "probe_rust.Inventory", "total", &[]) {
        Ok(Some(PropertyValue::I32(total))) => total,
        other => panic!("{other:?}"),
    };
    world.insert_resource(host);

    let cues = play_desc(&mut world, sequence(CUES), Path::new("cues.sequence.ron"));
    let other = play_desc(&mut world, sequence(OTHER), Path::new("other.sequence.ron"));
    assert_eq!((cues, other), (1, 2), "the handles the events name");
    let mut stopped_on = None;
    for tick in 1..=60 {
        play_sequences(&mut world);
        if stopped_on.is_none() && sequences::time(&world, cues).is_none() {
            stopped_on = Some(tick);
        }
    }
    // 0.5 s is reached by tick 30 (or 31, as the step's sum rounds).
    assert!(matches!(stopped_on, Some(30 | 31)), "{stopped_on:?}");
    assert_eq!(sequences::time(&world, other), None);
    assert_eq!(sounds(&world), ["b.wav"], "the second stopped before 0.3 s");
    let intensity = world.get::<PointLight>(lamp).unwrap().intensity;
    assert_eq!(
        intensity, 100.0,
        "the first stopped itself and restored the lamp"
    );

    let mut host = world.remove_resource::<ScriptHost>().unwrap();
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, cue, "cues.Cue", name)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    assert_eq!(
        get(&host, &world, "looks"),
        PropertyValue::I32(1),
        "nothing after the stop ran"
    );
    let PropertyValue::F32(own_time) = get(&host, &world, "own_time") else {
        panic!()
    };
    let step = 1.0 / 60.0;
    assert!(
        own_time >= 0.1 - 1e-5 && own_time <= 0.1 + step,
        "its own event saw the time the tick moved it to: {own_time}"
    );
    assert_eq!(
        get(&host, &world, "other_stopped"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        get(&host, &world, "other_time"),
        PropertyValue::F32(-1.0),
        "a stopped sequence has no time, at once"
    );
    assert_eq!(get(&host, &world, "own_stopped"), PropertyValue::Bool(true));
    let total = host
        .call_function(&mut world, bag, "probe_rust.Inventory", "total", &[])
        .unwrap();
    assert_eq!(
        total,
        Some(PropertyValue::I32(before + 3)),
        "the module's function ran, with its arguments"
    );
    host.unload_all(&mut world);
}

// ----- ABI 1.51 (Phase 81): pause, seek, bind and one shot ---------------------------------------

fn intensity(world: &World, lamp: Entity) -> f32 {
    world.get::<PointLight>(lamp).unwrap().intensity
}

/// A lamp dimmed from 100 to 0 over a second, with sounds at 0, 0.3, 0.5 and 0.6 s.
const DIM_WITH_SOUNDS: &str = r#"(
    properties: [
        (target: "Lamp", component: "PointLight", field: "intensity", keys: [
            (time: 0.0, value: 100.0), (time: 1.0, value: 0.0),
        ]),
    ],
    audio: [
        (time: 0.0, sound: "a.wav"),
        (time: 0.3, sound: "b.wav"),
        (time: 0.5, sound: "c.wav"),
        (time: 0.6, sound: "d.wav"),
    ],
)"#;

#[test]
fn a_paused_sequence_holds_where_it_is_and_goes_on_from_there() {
    let run = |pause_on: Option<u32>| {
        let mut world = world();
        let lamp = lamp(&mut world);
        let handle = play_desc(
            &mut world,
            sequence(DIM_WITH_SOUNDS),
            Path::new("dim.sequence.ron"),
        );
        let mut held = Vec::new();
        for tick in 1..=40 {
            if Some(tick) == pause_on {
                assert!(sequences::pause(&mut world, handle, true));
                assert!(sequences::pause(&mut world, handle, true), "still playing");
            }
            if pause_on.is_some_and(|on| tick == on + 10) {
                assert!(sequences::pause(&mut world, handle, false));
            }
            play_sequences(&mut world);
            if pause_on.is_some_and(|on| (on..on + 10).contains(&tick)) {
                held.push((
                    intensity(&world, lamp).to_bits(),
                    sequences::time(&world, handle).unwrap().to_bits(),
                    sounds(&world).len(),
                ));
            }
        }
        let time = sequences::time(&world, handle).unwrap();
        (intensity(&world, lamp), time, sounds(&world), held)
    };
    // Paused on tick 10 for ten ticks: held there, the lamp, the clock and the sounds still.
    let (paused_intensity, paused_time, paused_sounds, held) = run(Some(10));
    assert_eq!(held.len(), 10);
    assert!(held.windows(2).all(|w| w[0] == w[1]), "{held:?}");
    // Let go, it goes on from there: 30 ticks moved it as 30 ticks move one never paused, bit
    // for bit.
    let (intensity_30, time_30, sounds_30, _) = {
        let mut world = world();
        let lamp = lamp(&mut world);
        let handle = play_desc(
            &mut world,
            sequence(DIM_WITH_SOUNDS),
            Path::new("dim.sequence.ron"),
        );
        for _ in 0..30 {
            play_sequences(&mut world);
        }
        let time = sequences::time(&world, handle).unwrap();
        (intensity(&world, lamp), time, sounds(&world), ())
    };
    assert_eq!(paused_time.to_bits(), time_30.to_bits());
    assert_eq!(paused_intensity.to_bits(), intensity_30.to_bits());
    assert_eq!(paused_sounds, sounds_30);
    let (never_paused, ..) = run(None);
    assert!(
        never_paused < paused_intensity,
        "it went on without the pause"
    );
    // A handle not playing is refused.
    let mut world = world();
    assert!(!sequences::pause(&mut world, 7, true));
}

#[test]
fn a_sequence_paused_before_its_first_tick_does_not_start_until_let_go() {
    let mut world = world();
    let lamp = lamp(&mut world);
    let handle = play_desc(
        &mut world,
        sequence(DIM_WITH_SOUNDS),
        Path::new("dim.sequence.ron"),
    );
    assert!(sequences::pause(&mut world, handle, true));
    for _ in 0..5 {
        play_sequences(&mut world);
    }
    assert!(sounds(&world).is_empty(), "not started");
    assert_eq!(sequences::time(&world, handle), Some(0.0));
    assert!(sequences::pause(&mut world, handle, false));
    play_sequences(&mut world);
    assert_eq!(sounds(&world), ["a.wav"], "its first tick, now");
    assert!(intensity(&world, lamp) < 100.0);
}

#[test]
fn a_seek_writes_the_time_sought_on_the_next_tick_without_the_moments_between() {
    let mut world = world();
    let lamp = lamp(&mut world);
    let handle = play_desc(
        &mut world,
        sequence(DIM_WITH_SOUNDS),
        Path::new("dim.sequence.ron"),
    );
    play_sequences(&mut world);
    assert_eq!(sounds(&world), ["a.wav"]);
    // Refused: not finite, below 0, a handle not playing.
    assert!(!sequences::seek(&mut world, handle, f32::NAN));
    assert!(!sequences::seek(&mut world, handle, -0.5));
    assert!(!sequences::seek(&mut world, 99, 0.5));
    assert!(sequences::seek(&mut world, handle, 0.5));
    assert_eq!(
        sequences::time(&world, handle),
        Some(0.5),
        "the time sought, at once"
    );
    play_sequences(&mut world);
    // Written at 0.5 exactly; the sound at 0.5 plays, the one at 0.3 skipped over does not.
    assert_eq!(intensity(&world, lamp), 50.0);
    assert_eq!(sequences::time(&world, handle), Some(0.5));
    assert_eq!(sounds(&world), ["a.wav", "c.wav"]);
    // From there it goes on (0.6 is reached by the seventh tick's sum), and the sound at 0.5 is
    // not heard again.
    for _ in 0..7 {
        play_sequences(&mut world);
    }
    assert_eq!(sounds(&world), ["a.wav", "c.wav", "d.wav"]);
    // Paused, a seek is still written on the next tick, and it stays paused there.
    assert!(sequences::pause(&mut world, handle, true));
    assert!(sequences::seek(&mut world, handle, 0.25));
    play_sequences(&mut world);
    assert_eq!(intensity(&world, lamp), 75.0);
    play_sequences(&mut world);
    assert_eq!(sequences::time(&world, handle), Some(0.25), "held");
    assert_eq!(sounds(&world).len(), 3, "no moment at 0.25");
    // Back to the start: the keys at 0 happen again, once.
    assert!(sequences::seek(&mut world, handle, 0.0));
    assert!(sequences::pause(&mut world, handle, false));
    play_sequences(&mut world);
    play_sequences(&mut world);
    assert_eq!(sounds(&world), ["a.wav", "c.wav", "d.wav", "a.wav"]);
    // Past the end is the end: it ends on the next tick.
    assert!(sequences::seek(&mut world, handle, 30.0));
    assert_eq!(sequences::time(&world, handle), Some(1.0));
    play_sequences(&mut world);
    assert_eq!(intensity(&world, lamp), 0.0);
    assert_eq!(
        world.resource::<sequences::Sequences>().unwrap().finished,
        [handle]
    );
    assert_eq!(sequences::time(&world, handle), None);
    assert!(!sequences::seek(&mut world, handle, 0.5), "ended");
}

#[test]
fn a_bound_path_plays_on_the_entity_bound_to_it() {
    use ackee_scene::hierarchy;
    let mut world = world();
    let lamp = lamp(&mut world);
    let stand_in = world.spawn_bundle((
        Name("Stand-in".into()),
        Transform::from_xyz(9.0, 2.0, 0.0),
        PointLight {
            intensity: 100.0,
            ..Default::default()
        },
    ));
    // A child of each by the same name, for the track naming a path under the bound one.
    let shade = |world: &mut World, parent: Entity| {
        let shade = world.spawn_bundle((Name("Shade".into()), Transform::default()));
        hierarchy::set_parent(world, shade, Some(parent), false).unwrap();
        shade
    };
    let lamp_shade = shade(&mut world, lamp);
    let stand_in_shade = shade(&mut world, stand_in);
    let desc = sequence(
        r#"(properties: [
            (target: "Lamp", component: "PointLight", field: "intensity", keys: [
                (time: 0.0, value: 100.0), (time: 1.0, value: 0.0),
            ]),
            (target: "Lamp/Shade", component: "Transform", field: "translation", keys: [
                (time: 0.0, value: [0.0, 0.0, 0.0]), (time: 1.0, value: [0.0, 2.0, 0.0]),
            ]),
        ])"#,
    );
    let handle = play_desc(&mut world, desc, Path::new("bound.sequence.ron"));
    let dead = world.spawn_bundle((Name("Gone".into()),));
    world.despawn(dead);
    // Refused: a path none of its tracks names, a dead entity, a handle not playing.
    assert!(!sequences::bind(&mut world, handle, "Nobody", stand_in));
    assert!(!sequences::bind(&mut world, handle, "Lam", stand_in));
    assert!(!sequences::bind(&mut world, handle, "Lamp", dead));
    assert!(!sequences::bind(&mut world, 99, "Lamp", stand_in));
    assert!(sequences::bind(&mut world, handle, "/Lamp/", stand_in));
    for _ in 0..30 {
        play_sequences(&mut world);
    }
    // The stand-in and its shade move; the lamp and its shade are left as they were.
    assert_eq!(intensity(&world, lamp), 100.0);
    assert!((intensity(&world, stand_in) - 50.0).abs() < 0.01);
    assert_eq!(
        world.get::<Transform>(lamp_shade).unwrap().translation.y,
        0.0
    );
    let y = world
        .get::<Transform>(stand_in_shade)
        .unwrap()
        .translation
        .y;
    assert!((y - 1.0).abs() < 1e-3, "{y}");
    // Started: too late to bind.
    assert!(!sequences::bind(&mut world, handle, "Lamp", lamp));
    // The report reads what the sequence drives: the stand-in's number.
    let report = sequences::report(&world, Path::new(""));
    let reported = report["bound.sequence.ron Lamp PointLight.intensity"];
    assert!((reported - 50.0).abs() < 0.01, "{reported}");
}

/// Three shots, each from its camera, and a sound on each quarter second.
const SHOTS: &str = r#"(
    properties: [
        (target: "Lamp", component: "PointLight", field: "intensity", keys: [
            (time: 0.0, value: 150.0), (time: 1.5, value: 0.0),
        ]),
    ],
    audio: [
        (time: 0.25, sound: "a.wav"),
        (time: 0.5, sound: "b.wav"),
        (time: 0.75, sound: "c.wav"),
        (time: 1.0, sound: "d.wav"),
    ],
    shots: [
        (name: "wide", start: 0.0, end: 0.5, camera: "Wide"),
        (name: "close", start: 0.5, end: 1.0, camera: "Close"),
        (name: "back", start: 1.0, end: 1.5, camera: "Back"),
    ],
)"#;

#[test]
fn a_shot_plays_alone_from_its_start_to_its_end() {
    let mut world = world();
    let lamp = lamp(&mut world);
    for (name, active) in [("Wide", true), ("Close", false), ("Back", false)] {
        world.spawn_bundle((
            Name(name.into()),
            Transform::default(),
            Camera {
                active,
                ..Default::default()
            },
        ));
    }
    let dir = std::env::temp_dir()
        .join("ackee_sequences_tests")
        .join(format!("shots-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shots.sequence.ron");
    std::fs::write(&path, SHOTS).unwrap();
    let path = path.to_string_lossy().into_owned();
    assert!(sequences::play_shot(&mut world, &path, "missing").is_err());
    assert!(sequences::play_shot(&mut world, "nowhere.sequence.ron", "close").is_err());
    assert!(
        world
            .resource::<sequences::Sequences>()
            .is_none_or(|s| s.playing.is_empty()),
        "nothing started"
    );
    let handle = sequences::play_shot(&mut world, &path, "close").unwrap();
    assert_eq!(
        sequences::time(&world, handle),
        Some(0.5),
        "from the shot's start"
    );
    let active = |world: &World| -> Vec<String> {
        world
            .query_ref::<(&Name, &Camera)>()
            .filter(|(_, c)| c.active)
            .map(|(n, _)| n.0.clone())
            .collect()
    };
    let mut ticks = 0;
    while sequences::time(&world, handle).is_some() {
        play_sequences(&mut world);
        ticks += 1;
        if ticks == 1 {
            // Its first tick reaches the moments at its start: the cut and the sound.
            assert_eq!(active(&world), ["Close"]);
            assert_eq!(sounds(&world), ["b.wav"]);
        }
        assert!(ticks <= 31, "it ends at the shot's end");
    }
    assert!((30..=31).contains(&ticks), "{ticks}");
    // The shot's moments and none after: the next shot's cut and sound at its end are not made.
    assert_eq!(sounds(&world), ["b.wav", "c.wav"]);
    assert_eq!(active(&world), ["Close"]);
    // Its tracks end written at the shot's end, 1 s of 1.5.
    assert_eq!(intensity(&world, lamp), 50.0);
    let _ = std::fs::remove_dir_all(&dir);
}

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

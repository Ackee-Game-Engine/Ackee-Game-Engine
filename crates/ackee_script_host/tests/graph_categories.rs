//! Phase 36d: the engine nodes by category, behaving as the SDKs' calls do.
//!
//! Each category gets a probe graph -- a component whose `probe` function runs a chain of the
//! category's nodes and keeps what they answered in variables -- and the test checks what it
//! read and what it did to the world. The debug shapes are held to the Rust probe's: the same
//! box, sphere, capsule, circle and arrow drawn from a graph and from `probe_rust.Concierge`
//! are the same lines to the bit. The coverage test and the generated reference say that every
//! call has a node; these say that the nodes do what the calls do.

mod common;

use std::path::PathBuf;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::{DebugLines, Transform};
use ackee_script_host::ScriptHost;

/// One step of a probe graph's `probe` function.
enum Step<'a> {
    /// An impure node: called in turn, its pins set from constants.
    Call(&'a str, &'a str),
    /// An impure node whose output `out` is kept in the variable `var`.
    CallKeep(&'a str, &'a str, &'a str, &'a str),
    /// A pure node whose output `out` is kept in the variable `var`.
    Read(&'a str, &'a str, &'a str, &'a str),
    /// A node with pins set from constants and from variables (`with`: pin, variable), its
    /// outputs kept in variables (`keep`: output, variable); in the chain when `exec`.
    Node {
        key: &'a str,
        pins: &'a str,
        with: &'a [(&'a str, &'a str)],
        keep: &'a [(&'a str, &'a str)],
        exec: bool,
    },
}

/// A component graph with `variables` (name, type) and a `probe` function running `steps` in
/// order.
fn probe_graph(variables: &[(&str, &str)], steps: &[Step<'_>]) -> String {
    let mut nodes = vec![r#"(id: 1, key: "function.Entry")"#.to_owned()];
    let mut links = Vec::new();
    let mut last = (1, "then");
    let mut id = 1;
    let chain = |links: &mut Vec<String>, last: &mut (usize, &str), node: usize| {
        links.push(format!(
            r#"(from: ({}, "{}"), to: ({node}, "exec"))"#,
            last.0, last.1
        ));
        *last = (node, "then");
    };
    for step in steps {
        id += 1;
        match step {
            Step::Call(key, pins) => {
                nodes.push(format!(r#"(id: {id}, key: "{key}", pins: {{{pins}}})"#));
                chain(&mut links, &mut last, id);
            }
            Step::CallKeep(key, pins, out, var) | Step::Read(key, pins, out, var) => {
                let node = id;
                nodes.push(format!(r#"(id: {node}, key: "{key}", pins: {{{pins}}})"#));
                if matches!(step, Step::CallKeep(..)) {
                    chain(&mut links, &mut last, node);
                }
                id += 1;
                nodes.push(format!(r#"(id: {id}, key: "self.set.{var}")"#));
                links.push(format!(r#"(from: ({node}, "{out}"), to: ({id}, "Value"))"#));
                chain(&mut links, &mut last, id);
            }
            Step::Node {
                key,
                pins,
                with,
                keep,
                exec,
            } => {
                let node = id;
                nodes.push(format!(r#"(id: {node}, key: "{key}", pins: {{{pins}}})"#));
                if *exec {
                    chain(&mut links, &mut last, node);
                }
                for (pin, var) in *with {
                    id += 1;
                    nodes.push(format!(r#"(id: {id}, key: "self.get.{var}")"#));
                    links.push(format!(r#"(from: ({id}, "Value"), to: ({node}, "{pin}"))"#));
                }
                for (out, var) in *keep {
                    id += 1;
                    nodes.push(format!(r#"(id: {id}, key: "self.set.{var}")"#));
                    links.push(format!(r#"(from: ({node}, "{out}"), to: ({id}, "Value"))"#));
                    chain(&mut links, &mut last, id);
                }
            }
        }
    }
    let variables: Vec<String> = variables
        .iter()
        .map(|(name, ty)| format!(r#"(name: "{name}", type: "{ty}")"#))
        .collect();
    format!(
        "(\n    version: 1,\n    kind: Component,\n    variables: [{}],\n    functions: [\n        (\n            name: \"probe\",\n            nodes: [\n                {}\n            ],\n            links: [\n                {}\n            ],\n        ),\n    ],\n)\n",
        variables.join(", "),
        nodes.join(",\n                "),
        links.join(",\n                "),
    )
}

/// A fresh directory holding `files` as graph assets, loaded as the module `probes` beside the
/// Rust probe module.
fn setup(test: &str, files: &[(&str, String)]) -> (World, ScriptHost) {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, common::probe_rust("a"))
        .unwrap();
    let dir: PathBuf = common::workspace_root()
        .join("target")
        .join("ackee-test-graphs")
        .join(format!("categories-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(format!("{name}.graph.ron")), text).unwrap();
    }
    host.load_graph_module(&mut world, "probes", &dir)
        .unwrap_or_else(|e| panic!("{e}"));
    (world, host)
}

/// Runs a probe graph's `probe` on `entity`.
fn probe(host: &mut ScriptHost, world: &mut World, entity: Entity, ty: &str) {
    host.call_function(world, entity, ty, "probe", &[])
        .unwrap_or_else(|e| panic!("{ty}.probe: {e}"));
}

/// A probe graph's variable, by name.
fn var(host: &ScriptHost, world: &World, entity: Entity, ty: &str, name: &str) -> PropertyValue {
    host.get_property(world, entity, ty, name)
        .unwrap_or_else(|| panic!("{ty}.{name} missing"))
}

// ----- Debug ---------------------------------------------------------------------------------

/// The shapes `probe_rust.Concierge`'s `draw` draws, as graph nodes with the same arguments.
fn shapes_graph() -> String {
    probe_graph(
        &[],
        &[
            Step::Call(
                "native.debug_line",
                r#""from": [0.0, 0.0, 0.0], "to": [1.0, 2.0, 3.0], "color": [1.0, 0.0, 0.0, 1.0], "on_top": true"#,
            ),
            Step::Call(
                "native.debug_box",
                r#""center": [1.0, 0.5, -1.0], "half_extents": [0.5, 0.25, 1.5], "rotation": [0.0, 0.38268343, 0.0, 0.9238795], "color": [1.0, 0.0, 0.0, 1.0], "on_top": false"#,
            ),
            Step::Call(
                "native.debug_sphere",
                r#""center": [0.0, 1.0, 0.0], "radius": 0.75, "color": [1.0, 1.0, 1.0, 1.0], "on_top": false"#,
            ),
            Step::Call(
                "native.debug_capsule",
                r#""a": [0.3, 0.0, 0.1], "b": [0.7, 1.8, -0.2], "radius": 0.4, "color": [1.0, 1.0, 1.0, 1.0], "on_top": true"#,
            ),
            Step::Call(
                "native.debug_arrow",
                r#""from": [-1.0, 0.2, 0.0], "to": [2.0, 1.1, 0.7], "color": [0.2, 0.9, 0.2, 0.5], "on_top": false"#,
            ),
        ],
    )
}

fn lines(world: &mut World) -> Vec<String> {
    let lines = std::mem::take(&mut world.resource_mut::<DebugLines>().unwrap().lines);
    lines
        .iter()
        .map(|l| {
            let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            format!(
                "{:?} {:?} {:?} {}",
                bits(&l.from),
                bits(&l.to),
                bits(&l.color),
                l.on_top
            )
        })
        .collect()
}

#[test]
fn debug_shape_nodes_draw_the_sdks_lines_to_the_bit() {
    let (mut world, mut host) = setup("debug", &[("Shapes", shapes_graph())]);
    world.insert_resource(DebugLines::default());
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probe_rust.Concierge")
        .unwrap();
    host.add_script(&mut world, entity, "probes.Shapes")
        .unwrap();
    host.call_function(&mut world, entity, "probe_rust.Concierge", "draw", &[])
        .unwrap();
    let from_rust = lines(&mut world);
    probe(&mut host, &mut world, entity, "probes.Shapes");
    let from_graph = lines(&mut world);
    // A line, a box (12), a sphere (72), a capsule (100) and an arrow (5).
    assert_eq!(from_rust.len(), 1 + 12 + 72 + 100 + 5);
    assert_eq!(from_graph, from_rust);
    // And a circle on its own, in the plane it is given.
    let circle = probe_graph(
        &[],
        &[Step::Call(
            "native.debug_circle",
            r#""center": [0.0, 1.0, 0.0], "u": [1.0, 0.0, 0.0], "v": [0.0, 0.0, 1.0], "radius": 2.0, "color": [1.0, 1.0, 1.0, 1.0], "on_top": false"#,
        )],
    );
    let (mut world, mut host) = setup("circle", &[("Circle", circle)]);
    world.insert_resource(DebugLines::default());
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probes.Circle")
        .unwrap();
    probe(&mut host, &mut world, entity, "probes.Circle");
    let drawn = &world.resource::<DebugLines>().unwrap().lines;
    assert_eq!(drawn.len(), 24);
    for line in drawn {
        let [x, y, z] = line.from;
        assert!(((x * x + z * z).sqrt() - 2.0).abs() < 1e-5 && y == 1.0);
    }
}

// ----- Physics -------------------------------------------------------------------------------

#[test]
fn physics_nodes_move_and_ask_after_bodies() {
    use ackee_physics::{Collider, ColliderDesc, Physics, RigidBody, RigidBodyDesc, ShapeDesc};
    let graph = probe_graph(
        &[
            ("velocity", "vec3"),
            ("spin", "vec3"),
            ("pushed", "vec3"),
            ("near", "array<entity>"),
            ("everything", "u32"),
        ],
        &[
            Step::Call("native.set_velocity", r#""velocity": [1.0, 0.0, 0.0]"#),
            Step::Read("native.velocity", "", "Result", "velocity"),
            Step::Call(
                "native.set_angular_velocity",
                r#""velocity": [0.0, 2.0, 0.0]"#,
            ),
            Step::Read("native.angular_velocity", "", "Result", "spin"),
            Step::Call("native.apply_impulse", r#""impulse": [0.0, 0.0, 3.0]"#),
            Step::Read("native.velocity", "", "Result", "pushed"),
            Step::Read(
                "native.overlap_sphere",
                r#""center": [0.0, 1.0, 0.0], "radius": 1.0, "mask": 0"#,
                "Result",
                "near",
            ),
            Step::Read(
                "native.layer_mask",
                r#""layer": "default""#,
                "Result",
                "everything",
            ),
        ],
    );
    let (mut world, mut host) = setup("physics", &[("Mover", graph)]);
    world.insert_resource(Physics::default());
    let body = world.spawn_bundle((
        Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [0.5, 0.5, 0.5],
            },
            density: 1.0,
            ..Default::default()
        }),
    ));
    // The physics world takes the body on its first step.
    let mut physics = world.remove_resource::<Physics>().unwrap();
    physics.step(&mut world, std::time::Duration::from_secs_f32(1.0 / 60.0));
    world.insert_resource(physics);
    host.add_script(&mut world, body, "probes.Mover").unwrap();
    probe(&mut host, &mut world, body, "probes.Mover");
    assert_eq!(
        var(&host, &world, body, "probes.Mover", "velocity"),
        PropertyValue::Vec3([1.0, 0.0, 0.0])
    );
    assert_eq!(
        var(&host, &world, body, "probes.Mover", "spin"),
        PropertyValue::Vec3([0.0, 2.0, 0.0])
    );
    // A cube of a cubic metre at density 1 weighs a kilogram: 3 N·s add 3 m/s.
    let PropertyValue::Vec3(pushed) = var(&host, &world, body, "probes.Mover", "pushed") else {
        panic!()
    };
    assert!(
        (pushed[2] - 3.0).abs() < 1e-4 && pushed[0] == 1.0,
        "{pushed:?}"
    );
    assert_eq!(
        var(&host, &world, body, "probes.Mover", "near"),
        PropertyValue::Array(vec![PropertyValue::Entity(body.to_bits())]),
        "the sphere overlaps the body"
    );
    assert_ne!(
        var(&host, &world, body, "probes.Mover", "everything"),
        PropertyValue::U32(0)
    );
}

// ----- Time ----------------------------------------------------------------------------------

#[test]
fn clock_nodes_pause_and_scale_the_game() {
    let graph = probe_graph(
        &[("paused", "bool"), ("scale", "f32"), ("real", "f32")],
        &[
            Step::Call("native.set_paused", r#""paused": true"#),
            Step::Read("native.paused", "", "Result", "paused"),
            Step::Call("native.set_time_scale", r#""scale": 0.5"#),
            Step::Read("native.time_scale", "", "Result", "scale"),
            Step::Read("native.real_delta", "", "Result", "real"),
        ],
    );
    let (mut world, mut host) = setup("clock", &[("Clock", graph)]);
    let mut time = ackee_core::Time::default();
    time.update_with_delta(std::time::Duration::from_millis(20));
    world.insert_resource(time);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probes.Clock").unwrap();
    probe(&mut host, &mut world, entity, "probes.Clock");
    assert_eq!(
        var(&host, &world, entity, "probes.Clock", "paused"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Clock", "scale"),
        PropertyValue::F32(0.5)
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Clock", "real"),
        PropertyValue::F32(0.02)
    );
    let time = world.resource::<ackee_core::Time>().unwrap();
    assert!(time.paused() && time.scale() == 0.5, "the game's clock");
    // In a networked session the clock is the server's: the node is an error.
    world.insert_resource(ackee_net::NetRole::Client);
    assert!(
        host.call_function(&mut world, entity, "probes.Clock", "probe", &[])
            .is_err(),
        "a client cannot pause the game"
    );
}

// ----- Input ---------------------------------------------------------------------------------

#[test]
fn keyboard_and_mouse_nodes_read_the_input() {
    use ackee_platform::{Input, KeyCode, MouseButton};
    let graph = probe_graph(
        &[
            ("w", "bool"),
            ("s", "bool"),
            ("left", "bool"),
            ("delta", "vec2"),
        ],
        &[
            Step::Read(
                "native.key_down",
                &format!(r#""key": {}.0"#, ackee_script_api::ACKEE_KEY_W),
                "Result",
                "w",
            ),
            Step::Read(
                "native.key_down",
                &format!(r#""key": {}.0"#, ackee_script_api::ACKEE_KEY_S),
                "Result",
                "s",
            ),
            Step::Read(
                "native.mouse_down",
                &format!(r#""button": {}.0"#, ackee_script_api::ACKEE_MOUSE_LEFT),
                "Result",
                "left",
            ),
            Step::Read("native.mouse_delta", "", "Result", "delta"),
        ],
    );
    let (mut world, mut host) = setup("input", &[("Keys", graph)]);
    let mut input = Input::default();
    input.set_key(KeyCode::KeyW, true);
    input.set_mouse_button(MouseButton::Left, true);
    input.add_mouse_motion(ackee_core::math::Vec2::new(3.0, -2.0));
    world.insert_resource(input);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probes.Keys").unwrap();
    probe(&mut host, &mut world, entity, "probes.Keys");
    assert_eq!(
        var(&host, &world, entity, "probes.Keys", "w"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Keys", "s"),
        PropertyValue::Bool(false)
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Keys", "left"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Keys", "delta"),
        PropertyValue::Vec2([3.0, -2.0])
    );
}

// ----- Sprites, particles and the camera -----------------------------------------------------

#[test]
fn sprite_particle_and_camera_nodes_set_their_components() {
    use ackee_render::{Camera, ParticleEmitter};
    let graph = probe_graph(
        &[],
        &[
            Step::Call("native.set_particles_emitting", r#""emitting": false"#),
            Step::Call("native.set_exposure_compensation", r#""stops": 1.5"#),
            Step::Call("native.set_camera_focus_distance", r#""metres": 4.0"#),
        ],
    );
    let (mut world, mut host) = setup("components", &[("Setter", graph)]);
    let entity = world.spawn_bundle((
        Transform::default(),
        ParticleEmitter::new(
            ackee_scene::format::ParticlesDesc {
                emitting: true,
                ..Default::default()
            },
            None,
            1,
        ),
        Camera {
            physical: Some(ackee_render::PhysicalCamera::default()),
            ..Default::default()
        },
    ));
    assert!(world.get::<ParticleEmitter>(entity).unwrap().emitting);
    host.add_script(&mut world, entity, "probes.Setter")
        .unwrap();
    probe(&mut host, &mut world, entity, "probes.Setter");
    assert!(!world.get::<ParticleEmitter>(entity).unwrap().emitting);
    let camera = world.get::<Camera>(entity).unwrap().physical.unwrap();
    assert_eq!(camera.exposure_compensation, 1.5);
    assert_eq!(camera.focus_distance, 4.0);
}

// ----- Networking, terrain and saves without them --------------------------------------------

#[test]
fn networking_terrain_and_save_nodes_answer_for_a_world_without_them() {
    let graph = probe_graph(
        &[
            ("mode", "i32"),
            ("owner", "u32"),
            ("found_ground", "bool"),
            ("found_save", "bool"),
        ],
        &[
            Step::Read("native.net_mode", "", "Result", "mode"),
            Step::Read("native.net_owner", "", "Result", "owner"),
            Step::Read(
                "native.terrain_height",
                r#""location": [0.0, 0.0, 0.0]"#,
                "found",
                "found_ground",
            ),
            Step::Read(
                "native.save_peek",
                r#""slot": "nothing", "name": "score""#,
                "found",
                "found_save",
            ),
        ],
    );
    let (mut world, mut host) = setup("standalone", &[("Alone", graph)]);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probes.Alone").unwrap();
    probe(&mut host, &mut world, entity, "probes.Alone");
    assert_eq!(
        var(&host, &world, entity, "probes.Alone", "mode"),
        PropertyValue::I32(ackee_script_api::ACKEE_NET_STANDALONE as i32)
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Alone", "owner"),
        PropertyValue::U32(ackee_script_api::ACKEE_NET_NO_OWNER),
        "nobody owns an entity outside a session"
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Alone", "found_ground"),
        PropertyValue::Bool(false)
    );
    assert_eq!(
        var(&host, &world, entity, "probes.Alone", "found_save"),
        PropertyValue::Bool(false)
    );
}

// ----- Audio ---------------------------------------------------------------------------------

#[test]
fn a_positional_sound_node_asks_for_the_sound_where_it_is() {
    let graph = probe_graph(
        &[("handle", "u32")],
        &[Step::CallKeep(
            "native.sound_play_at",
            r#""path": "sounds/door.wav", "position": [1.0, 2.0, 3.0], "volume": 0.5, "min_distance": 1.0, "max_distance": 20.0, "rolloff": 0, "bus": 0, "looping": false"#,
            "Result",
            "handle",
        )],
    );
    let (mut world, mut host) = setup("audio", &[("Speaker", graph)]);
    world.insert_resource(ackee_audio::Audio::silent());
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probes.Speaker")
        .unwrap();
    probe(&mut host, &mut world, entity, "probes.Speaker");
    assert_ne!(
        var(&host, &world, entity, "probes.Speaker", "handle"),
        PropertyValue::U32(0)
    );
    let requests = world.resource::<ackee_scene::EngineRequests>().unwrap();
    let asked = requests.audio.iter().any(|request| {
        matches!(
            request,
            ackee_scene::AudioRequest::PlayAt { path, position, volume, looping: false, .. }
                if path == "sounds/door.wav" && *position == [1.0, 2.0, 3.0] && *volume == 0.5
        )
    });
    assert!(
        asked,
        "the sound was asked for where the node said: {:?}",
        requests.audio
    );
}

// ----- ABI 1.49: the follow-ups ----------------------------------------------------------------

/// Every ABI 1.49 node, run on the graph's own entity as the crowd and the canvas, with the
/// engine's own bridges for host migration and the lens drops and a recording one for crowds:
/// the same answers and the same world the Rust and C++ probes leave (`check_follow_ups`).
#[test]
fn follow_up_nodes_do_what_the_sdks_calls_do() {
    let graph = probe_graph(
        &[
            ("took", "bool"),
            ("on", "bool"),
            ("reason", "string"),
            ("deleted", "bool"),
            ("lens", "bool"),
            ("before", "i32"),
            ("bound", "bool"),
            ("after", "i32"),
            ("depth", "bool"),
            ("near", "f32"),
            ("bands_set", "bool"),
            ("impostor", "bool"),
            ("cleared", "bool"),
            ("particles", "i32"),
            ("hash", "u64"),
        ],
        &[
            Step::CallKeep(
                "native.set_host_migration",
                r#""on": true"#,
                "Result",
                "took",
            ),
            Step::Read("native.host_migration", "", "Result", "on"),
            Step::Read("native.platform_services_reason", "", "Result", "reason"),
            Step::CallKeep(
                "native.delete_save",
                r#""slot": "slot1""#,
                "Result",
                "deleted",
            ),
            Step::Call("native.sky_image_weight", r#""weight": 0.25"#),
            Step::Call(
                "native.sky_night",
                r#""milky_way": 2.0, "moon_phase": true"#,
            ),
            Step::Call(
                "native.set_bus_eq",
                r#""bus": 3, "band": 1, "frequency": 3000.0, "gain_db": -6.0, "q": 1.4, "seconds": 0.5"#,
            ),
            Step::Call(
                "native.set_sound_eq",
                r#""sound": 7, "band": 2, "frequency": 8000.0, "gain_db": 3.0, "q": 0.7, "seconds": 0.0"#,
            ),
            Step::Call("native.set_lens_drops", r#""enabled": false"#),
            Step::Read("native.lens_drops", "", "Result", "lens"),
            Step::Read(
                "native.input_bindings",
                r#""context": "", "action": "Jump""#,
                "count",
                "before",
            ),
            Step::CallKeep(
                "native.set_input_bindings",
                r#""context": "", "action": "Jump", "kinds": [0, 4], "codes": [44, 1], "directions": [0, 1], "thresholds": [0.0, 0.25]"#,
                "Result",
                "bound",
            ),
            Step::Read(
                "native.input_bindings",
                r#""context": "", "action": "Jump""#,
                "count",
                "after",
            ),
            Step::Call(
                "native.ui_accessible",
                r#""role": 3, "label": "Volume: 80%", "focused": true"#,
            ),
            Step::CallKeep(
                "native.set_world_canvas_depth_test",
                r#""depth_test": true"#,
                "Result",
                "depth",
            ),
            Step::Read("native.crowd_bands", "", "near_distance", "near"),
            Step::CallKeep(
                "native.set_crowd_bands",
                r#""near_distance": 10.0, "mid_distance": 40.0, "cull_distance": 0.0"#,
                "Result",
                "bands_set",
            ),
            Step::CallKeep(
                "native.set_impostor",
                r#""distance": 60.0, "fade": 6.0, "frames": 8, "resolution": 128, "hemisphere": true, "shadows": true"#,
                "Result",
                "impostor",
            ),
            Step::CallKeep("native.clear_impostor", "", "Result", "cleared"),
            Step::Read("native.particle_count", "", "Result", "particles"),
            Step::Read("native.particle_state_hash", "", "Result", "hash"),
        ],
    );
    let (mut world, mut host) = setup("follow_ups", &[("FollowUps", graph)]);
    let ty = "probes.FollowUps";
    let entity = world.spawn_bundle(Transform::default());
    world
        .insert(entity, ackee_scene::ui::WorldCanvas::default())
        .unwrap();
    let calls = common::follow_ups_world(&mut host, &mut world, entity, ty);
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    let expected = [
        ("took", PropertyValue::Bool(false)),
        ("on", PropertyValue::Bool(true)),
        (
            "reason",
            PropertyValue::String("no store for this test".to_owned()),
        ),
        ("deleted", PropertyValue::Bool(true)),
        ("lens", PropertyValue::Bool(false)),
        ("before", PropertyValue::I32(1)),
        ("bound", PropertyValue::Bool(true)),
        ("after", PropertyValue::I32(2)),
        ("depth", PropertyValue::Bool(true)),
        ("near", PropertyValue::F32(20.0)),
        ("bands_set", PropertyValue::Bool(true)),
        ("impostor", PropertyValue::Bool(true)),
        ("cleared", PropertyValue::Bool(true)),
        ("particles", PropertyValue::I32(42)),
        ("hash", PropertyValue::U64(0x1234_5678_9abc_def0)),
    ];
    for (name, value) in expected {
        assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
    }
    common::check_follow_ups_world(&mut host, &mut world, entity, ty, &calls);
}

// ----- ABI 1.50: DLC ---------------------------------------------------------------------------

/// Every ABI 1.50 node against the recording store `common::check_dlc` gives the Rust and C++
/// probes: DLC 1001 owned and 1002 installing, the store's page for 1002 opened into the cart,
/// and the install taken once. The same answers and the same record as `Stall` and `CppStall`.
#[test]
fn dlc_nodes_do_what_the_sdks_calls_do() {
    use ackee_platform_services::{RecordingServices, Services};
    let graph = probe_graph(
        &[
            ("owned", "bool"),
            ("other", "bool"),
            ("opened", "bool"),
            ("installed", "u32"),
            ("none_left", "u32"),
        ],
        &[
            Step::Read("native.dlc_owned", r#""app_id": 1001"#, "Result", "owned"),
            Step::Read("native.dlc_owned", r#""app_id": 1002"#, "Result", "other"),
            Step::CallKeep(
                "native.open_store",
                r#""app_id": 1002, "add_to_cart": true"#,
                "Result",
                "opened",
            ),
            Step::CallKeep("native.take_dlc_installed", "", "Result", "installed"),
            Step::CallKeep("native.take_dlc_installed", "", "Result", "none_left"),
        ],
    );
    let (mut world, mut host) = setup("dlc", &[("Stall", graph)]);
    let mut store = RecordingServices::new(&[]);
    store.dlc.insert(1001);
    store.dlc_installs.push(1002);
    world.insert_resource(Services::new(Box::new(store)).with_fake_dlc(None));
    let ty = "probes.Stall";
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    let expected = [
        ("owned", PropertyValue::Bool(true)),
        ("other", PropertyValue::Bool(false)),
        ("opened", PropertyValue::Bool(true)),
        ("installed", PropertyValue::U32(1002)),
        ("none_left", PropertyValue::U32(0)),
    ];
    for (name, value) in expected {
        assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
    }
    let services = world.resource::<Services>().unwrap();
    assert_eq!(
        services.dlc,
        std::collections::BTreeMap::from([(1001, true), (1002, true)]),
        "asked about and installed"
    );
    assert_eq!(services.store_opens, [(1002, true)]);
    let calls = format!("{:?}", services.backend);
    assert!(calls.contains("\"store 1002 cart\""), "{calls}");
}

// ----- ABI 1.51 ------------------------------------------------------------------------------

/// The ABI 1.51 2D nodes against the world `common::check_two_d_extras` gives the Rust and C++
/// probes: the same two events, and the light shaped as `Flipbook` and `CppFlipbook` shape it.
#[test]
fn two_d_extras_nodes_do_what_the_sdks_calls_do() {
    let graph = probe_graph(
        &[
            ("names", "array<string>"),
            ("kinds", "array<i32>"),
            ("shaped", "bool"),
            ("refused", "bool"),
        ],
        &[
            Step::Read("native.skeleton_2d_events", "", "names", "names"),
            Step::Read("native.skeleton_2d_events", "", "kinds", "kinds"),
            Step::CallKeep(
                "native.set_light_2d_shape",
                r#""height": 2.5, "softness": 0.75, "penetration": 0.125"#,
                "Result",
                "shaped",
            ),
            Step::CallKeep(
                "native.set_light_2d_shape",
                r#""height": 1.0, "softness": -1.0, "penetration": 0.0"#,
                "Result",
                "refused",
            ),
        ],
    );
    let (mut world, mut host) = setup("two_d_extras", &[("Flipbook", graph)]);
    let ty = "probes.Flipbook";
    let entity = common::two_d_extras_world(&mut world);
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    let names = PropertyValue::Array(vec![
        PropertyValue::String("step".into()),
        PropertyValue::String(common::LONG_EVENT.into()),
    ]);
    assert_eq!(var(&host, &world, entity, ty, "names"), names);
    let kinds = PropertyValue::Array(vec![PropertyValue::I32(0), PropertyValue::I32(1)]);
    assert_eq!(var(&host, &world, entity, ty, "kinds"), kinds);
    assert_eq!(
        var(&host, &world, entity, ty, "shaped"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        var(&host, &world, entity, ty, "refused"),
        PropertyValue::Bool(false)
    );
    common::check_two_d_extras_world(&world, entity);
}

/// The ABI 1.51 weather surface nodes and `weather_for` against the world
/// `common::check_weather_surfaces` gives the probes, held to the same answers as `Wader`.
#[test]
fn weather_surface_nodes_do_what_the_sdks_calls_do() {
    let graph = probe_graph(
        &[
            ("resistance_path", "f32"),
            ("resistance_drift", "f32"),
            ("depth_path", "f32"),
            ("mud", "f32"),
            ("felt", "bool"),
            ("felt_temperature", "f32"),
        ],
        &[
            Step::Read(
                "native.deep_snow_resistance",
                r#""location": [5.0, 0.0, 0.0]"#,
                "Result",
                "resistance_path",
            ),
            Step::Read(
                "native.deep_snow_resistance",
                r#""location": [5.0, 0.0, 3.0]"#,
                "Result",
                "resistance_drift",
            ),
            Step::Read(
                "native.deep_snow_at",
                r#""location": [5.0, 0.0, 0.0]"#,
                "Result",
                "depth_path",
            ),
            Step::Read(
                "native.mud_at",
                r#""location": [4.0, 0.0, -10.0]"#,
                "Result",
                "mud",
            ),
            Step::Read("native.weather_for", "", "found", "felt"),
            Step::Read("native.weather_for", "", "temperature", "felt_temperature"),
        ],
    );
    let (mut world, mut host) = setup("weather_surfaces", &[("Wader", graph)]);
    let ty = "probes.Wader";
    let entity = common::weather_surfaces_world(&mut host, &mut world);
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    for (name, value) in common::weather_surfaces_answers(&world) {
        if matches!(name, "has" | "bare_feels") {
            continue;
        }
        assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
    }
}

/// The ABI 1.51 far field nodes against the world `common::check_far_field` gives the probes,
/// held to the same answers as `Cartographer` and leaving the same switch behind.
#[test]
fn far_field_nodes_do_what_the_sdks_calls_do() {
    let at = |x: f32, z: f32| format!(r#""position": [{x:.1}, 0.0, {z:.1}]"#);
    let cell = |layer: &str, x: f32, z: f32| format!(r#""layer": "{layer}", {}"#, at(x, z));
    let (home, loading, idle, no_cell, no_layer) = (
        cell("main", -246.0, 10.0),
        cell("main", 44.0, 10.0),
        cell("main", -246.0, 300.0),
        cell("main", -556.0, 10.0),
        cell("far", -246.0, 10.0),
    );
    let (ready, not_ready) = (at(-246.0, 10.0), at(44.0, 10.0));
    let graph = probe_graph(
        &[
            ("night_before", "i32"),
            ("switched", "bool"),
            ("night_after", "i32"),
            ("day", "i32"),
            ("nowhere_switched", "bool"),
            ("nowhere", "i32"),
            ("in_world", "i32"),
            ("loading", "i32"),
            ("idle", "i32"),
            ("no_cell", "i32"),
            ("no_layer", "i32"),
            ("ready", "bool"),
            ("not_ready", "bool"),
            ("held", "bool"),
        ],
        &[
            Step::Read(
                "native.data_layer",
                r#""name": "night""#,
                "Result",
                "night_before",
            ),
            Step::CallKeep(
                "native.set_data_layer",
                r#""name": "night", "on": true"#,
                "Result",
                "switched",
            ),
            Step::Read(
                "native.data_layer",
                r#""name": "night""#,
                "Result",
                "night_after",
            ),
            Step::Read("native.data_layer", r#""name": "day""#, "Result", "day"),
            Step::CallKeep(
                "native.set_data_layer",
                r#""name": "nowhere", "on": true"#,
                "Result",
                "nowhere_switched",
            ),
            Step::Read(
                "native.data_layer",
                r#""name": "nowhere""#,
                "Result",
                "nowhere",
            ),
            Step::Read("native.grid_cell_state", &home, "Result", "in_world"),
            Step::Read("native.grid_cell_state", &loading, "Result", "loading"),
            Step::Read("native.grid_cell_state", &idle, "Result", "idle"),
            Step::Read("native.grid_cell_state", &no_cell, "Result", "no_cell"),
            Step::Read("native.grid_cell_state", &no_layer, "Result", "no_layer"),
            Step::Read("native.world_ready_at", &ready, "Result", "ready"),
            Step::Read("native.world_ready_at", &not_ready, "Result", "not_ready"),
            Step::Read("native.world_streaming_held", "", "Result", "held"),
        ],
    );
    let (mut world, mut host) = setup("far_field", &[("Cartographer", graph)]);
    let ty = "probes.Cartographer";
    let entity = common::far_field_world(&mut host, &mut world);
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    for (name, value) in common::far_field_answers() {
        if name == "has" {
            continue;
        }
        assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
    }
    common::check_far_field_world(&mut world);
}

/// The ABI 1.51 per-entity material nodes against the world `common::check_entity_materials`
/// gives the probes, held to `Painter`'s answers and leaving the same component behind.
#[test]
fn entity_material_nodes_do_what_the_sdks_calls_do() {
    let graph = probe_graph(
        &[
            ("set", "bool"),
            ("read", "vec4"),
            ("found", "bool"),
            ("missing", "bool"),
            ("refused_empty", "bool"),
            ("cleared", "bool"),
            ("gone", "bool"),
        ],
        &[
            Step::CallKeep(
                "native.set_entity_material_parameter",
                r#""name": "glow", "value": [1.0, 0.5, 0.25, 1.0]"#,
                "Result",
                "set",
            ),
            Step::Read(
                "native.entity_material_parameter",
                r#""name": "glow""#,
                "value",
                "read",
            ),
            Step::Read(
                "native.entity_material_parameter",
                r#""name": "glow""#,
                "found",
                "found",
            ),
            Step::Read(
                "native.entity_material_parameter",
                r#""name": "never""#,
                "found",
                "missing",
            ),
            Step::CallKeep(
                "native.set_entity_material_parameter",
                r#""name": "", "value": [1.0, 1.0, 1.0, 1.0]"#,
                "Result",
                "refused_empty",
            ),
        ],
    );
    let wipe = probe_graph(
        &[("cleared", "bool"), ("gone", "bool")],
        &[
            Step::CallKeep(
                "native.clear_entity_material_parameters",
                "",
                "Result",
                "cleared",
            ),
            Step::Read(
                "native.entity_material_parameter",
                r#""name": "glow""#,
                "found",
                "gone",
            ),
        ],
    );
    let (mut world, mut host) = setup("entity_materials", &[("Painter", graph), ("Wiper", wipe)]);
    let entity = common::entity_materials_world(&mut host, &mut world);
    let ty = "probes.Painter";
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    let expected = [
        ("set", PropertyValue::Bool(true)),
        ("read", PropertyValue::Vec4([1.0, 0.5, 0.25, 1.0])),
        ("found", PropertyValue::Bool(true)),
        ("missing", PropertyValue::Bool(false)),
        ("refused_empty", PropertyValue::Bool(false)),
    ];
    for (name, value) in expected {
        assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
    }
    common::check_entity_materials_painted(&world, entity);
    let ty = "probes.Wiper";
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    assert_eq!(
        var(&host, &world, entity, ty, "cleared"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        var(&host, &world, entity, ty, "gone"),
        PropertyValue::Bool(false)
    );
    common::check_entity_materials_wiped(&world, entity);
}

/// The ABI 1.51 data channel nodes against the world `common::check_fx_channels` gives the
/// probes: the same writes, the same counts before and after the frame drains the channel, and
/// the same burst.
#[test]
fn fx_channel_nodes_do_what_the_sdks_calls_do() {
    let stats = [
        ("count_written", "written"),
        ("count_taken", "taken"),
        ("count_culled", "culled"),
        ("count_over_budget", "over_budget"),
        ("count_particles", "particles"),
    ];
    let reads: Vec<Step<'_>> = stats
        .iter()
        .map(|(var, out)| Step::Read("native.channel_stats", r#""channel": "impacts""#, out, var))
        .collect();
    let mut steps = vec![
        Step::CallKeep(
            "native.write_to_channel",
            r#""channel": "impacts", "position": [1.0, 0.0, 2.0], "normal": [0.0, 1.0, 0.0], "strength": 1.0"#,
            "Result",
            "written",
        ),
        Step::CallKeep(
            "native.write_to_channel",
            r#""channel": "impacts", "position": [500.0, 0.0, 0.0], "normal": [0.0, 1.0, 0.0], "strength": 0.5"#,
            "Result",
            "far",
        ),
        Step::CallKeep(
            "native.write_to_channel",
            r#""channel": "nowhere", "position": [0.0, 0.0, 0.0], "normal": [0.0, 1.0, 0.0], "strength": 1.0"#,
            "Result",
            "nowhere",
        ),
        Step::Read(
            "native.channel_stats",
            r#""channel": "nowhere""#,
            "found",
            "no_stats",
        ),
    ];
    let mut variables = vec![
        ("written", "bool"),
        ("far", "bool"),
        ("nowhere", "bool"),
        ("no_stats", "bool"),
    ];
    variables.extend(stats.iter().map(|(var, _)| (*var, "u64")));
    let read_variables: Vec<(&str, &str)> = stats.iter().map(|(var, _)| (*var, "u64")).collect();
    let reader = probe_graph(&read_variables, &reads);
    steps.extend(reads);
    let graph = probe_graph(&variables, &steps);
    let (mut world, mut host) = setup("fx_channels", &[("Sparker", graph), ("Reader", reader)]);
    let (entity, pool) = common::fx_channels_world(&mut host, &mut world);
    let ty = "probes.Sparker";
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    let as_u64 = |value: PropertyValue| match value {
        PropertyValue::I64(v) => PropertyValue::U64(v as u64),
        other => other,
    };
    for (name, value) in common::fx_channels_written() {
        match name {
            "has" | "refused" => continue,
            "no_stats" => {
                assert_eq!(
                    var(&host, &world, entity, ty, name),
                    PropertyValue::Bool(false),
                    "{name}"
                )
            }
            _ => assert_eq!(
                var(&host, &world, entity, ty, name),
                as_u64(value),
                "{name}"
            ),
        }
    }
    assert_eq!(
        var(&host, &world, entity, ty, "far"),
        PropertyValue::Bool(true)
    );
    common::drain_fx_channels(&mut world, pool);
    let ty = "probes.Reader";
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    for (name, value) in common::fx_channels_drained() {
        assert_eq!(
            var(&host, &world, entity, ty, name),
            as_u64(value),
            "{name}"
        );
    }
}

/// The ABI 1.51 text nodes against the world `common::check_text_extras` gives the probes:
/// the same composition, keys, clipboard, candidate window, styled text and language (the
/// widget kit is the SDKs' own and has no node).
#[test]
fn text_extras_nodes_do_what_the_sdks_calls_do() {
    let copied = format!(r#""text": "{}""#, common::COPIED);
    let styled = concat!(
        r#""font": 0, "position": [40.0, 60.0], "size": 24.0, "max_width": 300.0, "#,
        r#""color": [1.0, 0.5, 0.25, 1.0], "align": 1, "text": "Styled 日本", "#,
        r#""distance_field": true, "justify": false, "ellipsis": true, "max_lines": 2, "#,
        r#""letter_spacing": 1.5, "line_height": 1.25, "outline_width": 2.0, "#,
        r#""outline_color": [0.0, 0.0, 0.0, 1.0], "shadow_offset": [2.0, 3.0], "#,
        r#""shadow_softness": 1.5, "shadow_color": [0.0, 0.0, 0.0, 0.5]"#
    );
    let graph = probe_graph(
        &[
            ("composing", "string"),
            ("composing_caret", "u32"),
            ("pressed_home", "bool"),
            ("pressed_end", "bool"),
            ("pressed_delete", "bool"),
            ("pasted", "string"),
            ("switched", "bool"),
            ("empty_switched", "bool"),
            ("locale", "string"),
        ],
        &[
            Step::Read("native.composition", "", "text", "composing"),
            Step::Read("native.composition", "", "caret", "composing_caret"),
            Step::Read(
                "native.key_pressed",
                r#""key": 57"#,
                "Result",
                "pressed_home",
            ),
            Step::Read(
                "native.key_pressed",
                r#""key": 58"#,
                "Result",
                "pressed_end",
            ),
            Step::Read(
                "native.key_pressed",
                r#""key": 59"#,
                "Result",
                "pressed_delete",
            ),
            Step::Call("native.set_ime_area", r#""area": [10.0, 20.0, 2.0, 17.0]"#),
            Step::Call("native.set_clipboard", &copied),
            Step::Read("native.clipboard", "", "Result", "pasted"),
            Step::Call("native.ui_text_styled", styled),
            Step::CallKeep(
                "native.set_locale",
                r#""locale": "de""#,
                "Result",
                "switched",
            ),
            Step::CallKeep(
                "native.set_locale",
                r#""locale": """#,
                "Result",
                "empty_switched",
            ),
            Step::Read("native.locale", "", "Result", "locale"),
        ],
    );
    let (mut world, mut host) = setup("text_extras", &[("Scribe", graph)]);
    let ty = "probes.Scribe";
    let entity = common::text_extras_world(&mut host, &mut world);
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    for (name, value) in common::text_extras_written() {
        let value = match (name, value) {
            ("has", _) => continue,
            ("refused", PropertyValue::Bool(refused)) => {
                assert_eq!(
                    var(&host, &world, entity, ty, "empty_switched"),
                    PropertyValue::Bool(!refused)
                );
                continue;
            }
            (_, PropertyValue::I64(v)) => PropertyValue::U32(v as u32),
            (_, value) => value,
        };
        assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
    }
    common::check_text_extras_world(&world);
}

/// The ABI 1.51 online nodes against the world `common::check_online` gives the probes: the
/// same board rows, the same refusal, an empty range refused, and a lobby search through the
/// node's one filter.
#[test]
fn online_nodes_do_what_the_sdks_calls_do() {
    let graph = probe_graph(
        &[
            ("none_before", "i32"),
            ("requested", "bool"),
            ("count", "i32"),
            ("first_rank", "u32"),
            ("first_name", "string"),
            ("first_score", "i64"),
            ("long_name", "string"),
            ("empty_range", "bool"),
            ("friends", "i32"),
            ("friend_name", "string"),
            ("found", "i32"),
            ("lobby_id", "u64"),
            ("lobby_members", "u32"),
            ("lobby_max", "u32"),
            ("lobby_name", "string"),
            ("lobby_missing", "string"),
            ("last_id", "u64"),
            ("past_end", "bool"),
            ("refusal", "string"),
        ],
        &[
            Step::Read(
                "native.score_count",
                r#""board": "ghost""#,
                "Result",
                "none_before",
            ),
            Step::CallKeep(
                "native.request_scores",
                r#""board": "arena", "range": 0, "first_or_before": 2, "last_or_after": 4"#,
                "Result",
                "requested",
            ),
            Step::Read(
                "native.score_count",
                r#""board": "arena""#,
                "Result",
                "count",
            ),
            Step::Read(
                "native.score_at",
                r#""board": "arena", "index": 0"#,
                "rank",
                "first_rank",
            ),
            Step::Read(
                "native.score_at",
                r#""board": "arena", "index": 0"#,
                "name",
                "first_name",
            ),
            Step::Read(
                "native.score_at",
                r#""board": "arena", "index": 0"#,
                "score",
                "first_score",
            ),
            Step::Read(
                "native.score_at",
                r#""board": "arena", "index": 2"#,
                "name",
                "long_name",
            ),
            Step::CallKeep(
                "native.request_scores",
                r#""board": "arena", "range": 0, "first_or_before": 3, "last_or_after": 1"#,
                "Result",
                "empty_range",
            ),
            Step::Call(
                "native.request_scores",
                r#""board": "arena", "range": 2, "first_or_before": 0, "last_or_after": 0"#,
            ),
            Step::Read(
                "native.score_count",
                r#""board": "arena""#,
                "Result",
                "friends",
            ),
            Step::Read(
                "native.score_at",
                r#""board": "arena", "index": 0"#,
                "name",
                "friend_name",
            ),
            Step::CallKeep(
                "native.search_lobbies",
                r#""key": "level", "comparison": 2, "is_number": true, "text": "", "number": 5, "open_slots": 1, "distance": 3, "max_results": 10"#,
                "Result",
                "found",
            ),
            Step::Read(
                "native.lobby_result",
                r#""index": 0, "key": "name""#,
                "id",
                "lobby_id",
            ),
            Step::Read(
                "native.lobby_result",
                r#""index": 0, "key": "name""#,
                "members",
                "lobby_members",
            ),
            Step::Read(
                "native.lobby_result",
                r#""index": 0, "key": "name""#,
                "max_members",
                "lobby_max",
            ),
            Step::Read(
                "native.lobby_result",
                r#""index": 0, "key": "name""#,
                "value",
                "lobby_name",
            ),
            Step::Read(
                "native.lobby_result",
                r#""index": 0, "key": "missing""#,
                "value",
                "lobby_missing",
            ),
            Step::Read(
                "native.lobby_result",
                r#""index": 2, "key": "name""#,
                "id",
                "last_id",
            ),
            Step::Read(
                "native.lobby_result",
                r#""index": 3, "key": "name""#,
                "found",
                "past_end",
            ),
            Step::Read("native.net_refusal", "", "Result", "refusal"),
        ],
    );
    let (mut world, mut host) = setup("online", &[("Ranker", graph)]);
    let ty = "probes.Ranker";
    let entity = common::online_world(&mut host, &mut world);
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    use PropertyValue::{Bool, I32, I64, String, U32, U64};
    let want = [
        ("none_before", I32(-1)),
        ("requested", Bool(true)),
        ("count", I32(3)),
        ("first_rank", U32(2)),
        ("first_name", String("player".into())),
        ("first_score", I64(70)),
        ("long_name", String(common::LONG_PLAYER.into())),
        ("empty_range", Bool(false)),
        ("friends", I32(2)),
        ("friend_name", String("carol".into())),
        // Level 5 or more with a place free: Alpha, Gamma and Epsilon (Delta is full).
        ("found", I32(3)),
        ("lobby_id", U64(1)),
        ("lobby_members", U32(1)),
        ("lobby_max", U32(4)),
        ("lobby_name", String("Alpha".into())),
        ("lobby_missing", String(std::string::String::new())),
        ("last_id", U64(5)),
        ("past_end", Bool(false)),
        ("refusal", String(common::REFUSED.into())),
    ];
    for (name, value) in want {
        assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
    }
    // The probes' answers, where the graph asked the same.
    for (name, value) in common::online_answers() {
        if name == "refusal" {
            assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
        }
    }
}

/// ABI 1.51 instruments: the console nodes register and read the probes' variables and command
/// as `probe_rust.Operator` does, take the lines the console ran, and an "On Console Command"
/// event fires on the tick after a line is typed, with its arguments.
#[test]
fn instrument_nodes_do_what_the_sdks_calls_do() {
    let register = |name: &str, kind: u32, default: &str, min: f64, max: f64, extra: &str| {
        format!(
            r#""name": "{name}", "kind": {kind}, "default_value": "{default}", "min": {min:?}, "max": {max:?}{extra}"#
        )
    };
    let gravity = register(
        "probe.gravity",
        3,
        "9.5",
        0.0,
        100.0,
        r#", "help": "how fast things fall", "shipping": true"#,
    );
    let regs = [
        gravity.clone(),
        register(
            "probe.god",
            0,
            "false",
            0.0,
            0.0,
            r#", "help": "nothing hurts", "cheat": true"#,
        ),
        register(
            "probe.mode",
            5,
            "normal",
            0.0,
            0.0,
            r#", "help": "how hard", "choices": "easy|normal|hard", "shipping": true"#,
        ),
        register(
            "probe.lives",
            2,
            "3",
            1.0,
            9.0,
            r#", "help": "lives at the start""#,
        ),
        register("probe.bad", 2, "12", 1.0, 9.0, ""),
        gravity.clone(),
        gravity.replace(r#""default_value": "9.5""#, r#""default_value": "1""#),
    ];
    let vars = [
        "reg_gravity",
        "reg_god",
        "reg_mode",
        "reg_lives",
        "reg_bad",
        "same_again",
        "other_def",
    ];
    let mut configure: Vec<Step<'_>> = regs
        .iter()
        .zip(vars)
        .map(|(pins, var)| {
            Step::CallKeep(
                "native.register_console_variable",
                pins.as_str(),
                "Result",
                var,
            )
        })
        .collect();
    configure.extend([
        Step::Read(
            "native.console_variable",
            r#""name": "probe.gravity""#,
            "number",
            "gravity",
        ),
        Step::Read(
            "native.console_variable",
            r#""name": "probe.god""#,
            "on",
            "god",
        ),
        Step::Read(
            "native.console_variable",
            r#""name": "probe.mode""#,
            "text",
            "mode",
        ),
        Step::Read(
            "native.console_variable",
            r#""name": "probe.lives""#,
            "text",
            "lives_text",
        ),
        Step::Read(
            "native.console_variable",
            r#""name": "probe.none""#,
            "found",
            "none_found",
        ),
        Step::Read(
            "native.console_variables_generation",
            "",
            "Result",
            "before",
        ),
        Step::CallKeep(
            "native.set_console_variable",
            r#""name": "probe.lives", "value": "5""#,
            "Result",
            "set_ok",
        ),
        Step::CallKeep(
            "native.set_console_variable",
            r#""name": "probe.lives", "value": "12""#,
            "Result",
            "set_refused",
        ),
        Step::Read(
            "native.console_variable",
            r#""name": "probe.lives""#,
            "number",
            "lives_after",
        ),
        Step::Read(
            "native.console_variables_generation",
            "",
            "Result",
            "after",
        ),
        Step::CallKeep(
            "native.register_console_command",
            r#""name": "probe.give", "usage": "<item> [count]", "help": "gives the player something", "cheat": true"#,
            "Result",
            "command_ok",
        ),
        Step::CallKeep(
            "native.register_console_command",
            r#""name": "help""#,
            "Result",
            "built_in",
        ),
        Step::CallKeep(
            "native.take_console_command",
            r#""name": "probe.give""#,
            "found",
            "waiting",
        ),
        Step::Call("native.console_print", r#""line": "probe ready""#),
    ]);
    let mut variables: Vec<(&str, &str)> = vars.iter().map(|v| (*v, "bool")).collect();
    variables.extend([
        ("gravity", "f64"),
        ("god", "bool"),
        ("mode", "string"),
        ("lives_text", "string"),
        ("none_found", "bool"),
        ("before", "u64"),
        ("set_ok", "bool"),
        ("set_refused", "bool"),
        ("lives_after", "f64"),
        ("after", "u64"),
        ("command_ok", "bool"),
        ("built_in", "bool"),
        ("waiting", "bool"),
    ]);
    let configure = probe_graph(&variables, &configure);
    let listen = probe_graph(
        &[
            ("first", "string"),
            ("second", "string"),
            ("third", "bool"),
            ("mode_now", "string"),
            ("god_now", "bool"),
            ("heard", "string"),
        ],
        &[
            Step::CallKeep(
                "native.take_console_command",
                r#""name": "probe.give""#,
                "args",
                "first",
            ),
            Step::CallKeep(
                "native.take_console_command",
                r#""name": "probe.give""#,
                "args",
                "second",
            ),
            Step::CallKeep(
                "native.take_console_command",
                r#""name": "probe.give""#,
                "found",
                "third",
            ),
            Step::Read(
                "native.console_variable",
                r#""name": "probe.mode""#,
                "text",
                "mode_now",
            ),
            Step::Read(
                "native.console_variable",
                r#""name": "probe.god""#,
                "on",
                "god_now",
            ),
            Step::Call("native.console_print", r#""line": "gave sword 3""#),
        ],
    )
    // The event: a line typed for `probe.give` keeps its arguments in `heard`.
    .replace(
        "    functions: [",
        r#"    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.ConsoleCommand", settings: {"command": "probe.give"}),
                (id: 2, key: "self.set.heard"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (1, "Args"), to: (2, "Value")),
            ],
        ),
    ],
    functions: ["#,
    );
    let _lock = common::instruments_lock();
    let (mut world, mut host) = setup(
        "instruments",
        &[("Operator", configure), ("Listener", listen)],
    );
    let entity = common::instruments_world(&mut world);
    let ty = "probes.Operator";
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    use PropertyValue::{Bool, F64, String, U64};
    for name in [
        "reg_gravity",
        "reg_god",
        "reg_mode",
        "reg_lives",
        "same_again",
    ] {
        assert_eq!(var(&host, &world, entity, ty, name), Bool(true), "{name}");
    }
    for name in [
        "reg_bad",
        "other_def",
        "set_refused",
        "built_in",
        "waiting",
        "none_found",
    ] {
        assert_eq!(var(&host, &world, entity, ty, name), Bool(false), "{name}");
    }
    let (U64(before), U64(after)) = (
        var(&host, &world, entity, ty, "before"),
        var(&host, &world, entity, ty, "after"),
    ) else {
        panic!("the generations are u64");
    };
    assert!(after > before, "the generation moved");
    // The probes' answers, where the graph asked the same.
    for (name, value) in common::configure_answers() {
        if [
            "gravity",
            "god",
            "mode",
            "lives_text",
            "set_ok",
            "lives_after",
            "command_ok",
        ]
        .contains(&name)
        {
            assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
        }
    }
    assert_eq!(var(&host, &world, entity, ty, "gravity"), F64(9.5));

    common::type_console_lines(&mut world);
    let ty = "probes.Listener";
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    assert_eq!(
        var(&host, &world, entity, ty, "second"),
        String(common::LONG_ARGS.into())
    );
    assert_eq!(var(&host, &world, entity, ty, "third"), Bool(false));
    for (name, value) in common::listen_answers() {
        if ["first", "mode_now", "god_now"].contains(&name) {
            assert_eq!(var(&host, &world, entity, ty, name), value, "{name}");
        }
    }
    // A line typed now fires the event on the next tick, once.
    assert_eq!(
        var(&host, &world, entity, ty, "heard"),
        String(std::string::String::new())
    );
    ackee_engine::dev_console::run_line(&mut world, "probe.give shield 2").unwrap();
    host.update(&mut world, 1.0 / 60.0);
    assert_eq!(
        var(&host, &world, entity, ty, "heard"),
        String("shield 2".into())
    );
    common::check_console_printed(&mut world);
}

/// ABI 1.51 servers: graph variables flagged `owner_only`, `skip_owner` and `initial_only`
/// replicate as the SDKs' properties do, and the server nodes group, sleep, spectate, record,
/// save, play, seek and stop through the same check as `probe_rust.Broadcaster`
/// (`common::check_servers`), a graph type for each of its six steps.
#[test]
fn server_nodes_do_what_the_sdks_calls_do() {
    let serve = probe_graph(
        &[
            ("grouped", "bool"),
            ("groups", "u64"),
            ("client_grouped", "bool"),
            ("stranger", "bool"),
            ("slept", "bool"),
            ("flushed", "bool"),
            ("woke", "bool"),
            ("flush_awake", "bool"),
            ("spectating", "bool"),
            ("recording", "bool"),
            ("record_again", "bool"),
            ("server_violation", "string"),
        ],
        &[
            Step::Call("self.set.secret", r#""Value": 7"#),
            Step::Call("self.set.score", r#""Value": 11"#),
            Step::Call("self.set.motd", r#""Value": 3"#),
            Step::CallKeep("native.set_net_groups", r#""groups": 5"#, "Result", "grouped"),
            Step::Read("native.net_groups", "", "Result", "groups"),
            Step::CallKeep(
                "native.set_client_groups",
                r#""client": 1, "groups": 4"#,
                "Result",
                "client_grouped",
            ),
            Step::CallKeep(
                "native.set_client_groups",
                r#""client": 99, "groups": 1"#,
                "Result",
                "stranger",
            ),
            Step::CallKeep("native.set_dormant", r#""dormant": true"#, "Result", "slept"),
            Step::CallKeep("native.flush_dormancy", "", "Result", "flushed"),
            Step::CallKeep("native.set_dormant", r#""dormant": false"#, "Result", "woke"),
            Step::CallKeep("native.flush_dormancy", "", "Result", "flush_awake"),
            Step::CallKeep(
                "native.set_spectator",
                r#""client": 1, "on": true"#,
                "Result",
                "spectating",
            ),
            Step::CallKeep(
                "native.start_net_recording",
                r#""keyframe_ticks": 30, "window_ticks": 0"#,
                "Result",
                "recording",
            ),
            Step::CallKeep(
                "native.start_net_recording",
                r#""keyframe_ticks": 30, "window_ticks": 0"#,
                "Result",
                "record_again",
            ),
            Step::Read("native.anti_cheat_violation", "", "Result", "server_violation"),
        ],
    )
    .replace(
        "variables: [",
        r#"variables: [(name: "secret", type: "i32", flags: [replicated, owner_only]), (name: "score", type: "i32", flags: [replicated, skip_owner]), (name: "motd", type: "i32", flags: [replicated, initial_only]), "#,
    );
    let save = probe_graph(
        &[
            ("save_escape", "bool"),
            ("saved", "bool"),
            ("save_again", "bool"),
        ],
        &[
            Step::CallKeep(
                "native.save_net_recording",
                r#""path": "../escape.acknrep""#,
                "Result",
                "save_escape",
            ),
            Step::CallKeep(
                "native.save_net_recording",
                r#""path": "replays/probe.acknrep""#,
                "Result",
                "saved",
            ),
            Step::CallKeep(
                "native.save_net_recording",
                r#""path": "replays/again.acknrep""#,
                "Result",
                "save_again",
            ),
        ],
    );
    let watch = probe_graph(
        &[
            ("play_missing", "bool"),
            ("playing", "bool"),
            ("play_twice", "bool"),
            ("playing_at_once", "bool"),
        ],
        &[
            Step::CallKeep(
                "native.play_net_replay",
                r#""path": "replays/none.acknrep""#,
                "Result",
                "play_missing",
            ),
            Step::CallKeep(
                "native.play_net_replay",
                r#""path": "replays/probe.acknrep""#,
                "Result",
                "playing",
            ),
            Step::CallKeep(
                "native.play_net_replay",
                r#""path": "replays/probe.acknrep""#,
                "Result",
                "play_twice",
            ),
            Step::Read("native.net_replay_state", "", "playing", "playing_at_once"),
        ],
    );
    let scrub = probe_graph(
        &[
            ("first", "u64"),
            ("last", "u64"),
            ("keyframes", "u32"),
            ("start_tick", "u64"),
            ("seek_ok", "bool"),
            ("seek_tick", "u64"),
            ("violation", "string"),
        ],
        &[
            Step::Read("native.net_replay_state", "", "first", "first"),
            Step::Read("native.net_replay_state", "", "last", "last"),
            Step::Read("native.net_replay_state", "", "keyframes", "keyframes"),
            Step::Read("native.net_replay_state", "", "tick", "start_tick"),
            Step::CallKeep(
                "native.seek_net_replay",
                r#""tick": 100"#,
                "Result",
                "seek_ok",
            ),
            Step::Call("native.set_net_replay_speed", r#""speed": 0.0"#),
            Step::Read("native.net_replay_state", "", "tick", "seek_tick"),
            Step::Read("native.anti_cheat_violation", "", "Result", "violation"),
        ],
    );
    let finish = probe_graph(&[], &[Step::Call("native.stop_net_replay", "")]);
    let after = probe_graph(
        &[("playing_after", "bool"), ("seek_after", "bool")],
        &[
            Step::Read("native.net_replay_state", "", "playing", "playing_after"),
            Step::CallKeep(
                "native.seek_net_replay",
                r#""tick": 5"#,
                "Result",
                "seek_after",
            ),
        ],
    );
    let dir: PathBuf = common::workspace_root()
        .join("target")
        .join("ackee-test-graphs")
        .join(format!("categories-servers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in [
        ("Server", &serve),
        ("Saver", &save),
        ("Watcher", &watch),
        ("Scrubber", &scrub),
        ("Finisher", &finish),
        ("After", &after),
    ] {
        std::fs::write(dir.join(format!("{name}.graph.ron")), text).unwrap();
    }
    let probe_rust = common::probe_rust("a");
    let load = |app: &mut ackee_engine::App| {
        app.load_module(&probe_rust).unwrap();
        app.load_graph_module("probes", &dir)
            .unwrap_or_else(|e| panic!("{e}"));
    };
    common::check_servers(
        "graph",
        &load,
        common::ServersProbe {
            serve: ("probes.Server", "probe"),
            save: ("probes.Saver", "probe"),
            watch: ("probes.Watcher", "probe"),
            scrub: ("probes.Scrubber", "probe"),
            finish: ("probes.Finisher", "probe"),
            after: ("probes.After", "probe"),
        },
    );
}

// ----- ABI 1.51: game rules (Phases 87a-87f) -----------------------------------------------------

/// A node of a game rules probe graph: `key` with constant `pins`, pins read from variables
/// (`with`), outputs kept (`keep`), in the chain when `exec`.
fn rules_node<'a>(
    key: &'a str,
    pins: &'a str,
    with: &'a [(&'a str, &'a str)],
    keep: &'a [(&'a str, &'a str)],
    exec: bool,
) -> Step<'a> {
    Step::Node {
        key,
        pins,
        with,
        keep,
        exec,
    }
}

/// ABI 1.51: the game rules nodes make the calls `probe_rust.Referee` makes, in three graphs on
/// the probe's entity (`begin`, `middle` and `finish` as `RulesBegin`, `RulesMiddle` and
/// `RulesFinish`), in the same world through the same frame, and answer the same.
#[test]
fn game_rules_nodes_do_what_the_sdks_calls_do() {
    use PropertyValue::{Array, Bool, Entity as E, String as S, U32};
    let strike = format!(r#""path": "{}""#, common::RULES_STRIKE);
    let dash = format!(r#""path": "{}""#, common::RULES_DASH);
    let activate_strike = format!(r#"{strike}, "predicted": false"#);
    let activate_dash = format!(r#"{dash}, "predicted": true"#);
    let hero = format!(
        r#""name": "run.hero", "kind": 4, "text": "{}""#,
        common::rules_long_text()
    );
    let ent = |v: &'static str| -> &'static [(&'static str, &'static str)] {
        match v {
            "stranger" => &[("entity", "stranger")],
            _ => &[],
        }
    };
    let none: &[(&str, &str)] = &[];
    let begin = probe_graph(
        &[
            ("stranger", "entity"),
            ("camera", "entity"),
            ("rig", "entity"),
            ("told", "entity"),
            ("toucher", "entity"),
            ("names", "array<string>"),
            ("values", "array<string>"),
            ("wrong_values", "array<string>"),
            ("started", "bool"),
            ("state_before", "string"),
            ("stranger_sent", "bool"),
            ("granted", "bool"),
            ("granted_again", "bool"),
            ("granted_missing", "bool"),
            ("granted_dash", "bool"),
            ("strike_id", "u64"),
            ("activate_again", "i32"),
            ("active_strike", "bool"),
            ("early_finish", "u32"),
            ("evented", "bool"),
            ("finished", "u32"),
            ("active_after", "bool"),
            ("cooling", "i32"),
            ("dash_id", "u64"),
            ("cancelled_missing", "bool"),
            ("revoked", "bool"),
            ("revoked_again", "bool"),
            ("event_stranger", "bool"),
            ("viewed", "bool"),
            ("viewed_stranger", "bool"),
            ("shaken", "bool"),
            ("modifier", "u64"),
            ("removed", "bool"),
            ("removed_missing", "bool"),
            ("turned", "bool"),
            ("turned_stranger", "bool"),
            ("phase_before", "u32"),
            ("ada", "u32"),
            ("bo", "u32"),
            ("bo_name", "string"),
            ("bo_team", "string"),
            ("scored_waiting", "bool"),
            ("possessed", "bool"),
            ("pawn", "entity"),
            ("no_pawn", "entity"),
            ("killed", "bool"),
            ("killed_again", "bool"),
            ("bo_deaths", "u32"),
            ("bo_alive", "bool"),
            ("ada_kills", "u32"),
            ("player_found", "bool"),
            ("kept_coins", "i64"),
            ("kept_hard", "bool"),
            ("kept_speed", "f64"),
            ("kept_hero", "string"),
            ("forgot", "bool"),
            ("forgot_again", "bool"),
            ("coins_found", "bool"),
            ("saved", "bool"),
            ("saved_wrong", "bool"),
            ("written_at", "u32"),
            ("record_names", "array<string>"),
            ("record_values", "array<string>"),
            ("slot_found", "bool"),
            ("sense_team", "i32"),
            ("sense_touch", "i32"),
        ],
        &[
            rules_node(
                "native.start_state_machine",
                r#""path": "ai/guard.states.ron""#,
                none,
                &[("Result", "started")],
                true,
            ),
            Step::Read("native.current_state", "", "Result", "state_before"),
            rules_node(
                "native.send_state_event",
                r#""event": "alert""#,
                ent("stranger"),
                &[("Result", "stranger_sent")],
                true,
            ),
            Step::CallKeep("native.grant_ability", &strike, "Result", "granted"),
            Step::CallKeep("native.grant_ability", &strike, "Result", "granted_again"),
            Step::CallKeep(
                "native.grant_ability",
                r#""path": "abilities/none.ability.ron""#,
                "Result",
                "granted_missing",
            ),
            Step::CallKeep("native.grant_ability", &dash, "Result", "granted_dash"),
            Step::CallKeep(
                "native.activate_ability",
                &activate_strike,
                "id",
                "strike_id",
            ),
            Step::CallKeep(
                "native.activate_ability",
                &activate_strike,
                "result",
                "activate_again",
            ),
            Step::Read("native.ability_active", &strike, "Result", "active_strike"),
            Step::CallKeep(
                "native.finish_ability_task",
                r#""name": "Aim", "succeeded": true"#,
                "Result",
                "early_finish",
            ),
            Step::CallKeep(
                "native.send_ability_event",
                r#""event": "Hit""#,
                "Result",
                "evented",
            ),
            Step::CallKeep(
                "native.finish_ability_task",
                r#""name": "Aim", "succeeded": true"#,
                "Result",
                "finished",
            ),
            Step::Read("native.ability_active", &strike, "Result", "active_after"),
            Step::CallKeep(
                "native.activate_ability",
                &activate_strike,
                "result",
                "cooling",
            ),
            Step::CallKeep("native.activate_ability", &activate_dash, "id", "dash_id"),
            Step::CallKeep(
                "native.cancel_ability",
                &strike,
                "Result",
                "cancelled_missing",
            ),
            Step::CallKeep("native.revoke_ability", &dash, "Result", "revoked"),
            Step::CallKeep("native.revoke_ability", &dash, "Result", "revoked_again"),
            rules_node(
                "native.send_ability_event",
                r#""event": "Hit""#,
                ent("stranger"),
                &[("Result", "event_stranger")],
                true,
            ),
            rules_node(
                "native.set_view_target",
                r#""seconds": 0.5, "curve": 2"#,
                &[("camera", "camera"), ("rig", "rig")],
                &[("Result", "viewed")],
                true,
            ),
            rules_node(
                "native.set_view_target",
                r#""seconds": 0.0, "curve": 0"#,
                &[("camera", "camera"), ("rig", "stranger")],
                &[("Result", "viewed_stranger")],
                true,
            ),
            Step::CallKeep(
                "native.shake_camera",
                r#""duration": 0.5, "frequency": 0.0, "position": [0.0, 0.2, 0.0], "rotation": [2.0, 1.0, 0.0], "blend_out": 0.25, "seed": 77, "scale": 1.5"#,
                "Result",
                "shaken",
            ),
            Step::CallKeep(
                "native.add_camera_modifier",
                r#""fov": 10.0, "offset": [0.0, 0.0, -0.5], "duration": 1.0, "blend_in": 0.1, "blend_out": 0.2"#,
                "Result",
                "modifier",
            ),
            rules_node(
                "native.remove_camera_modifier",
                "",
                &[("id", "modifier")],
                &[("Result", "removed")],
                true,
            ),
            Step::CallKeep(
                "native.remove_camera_modifier",
                r#""id": 99"#,
                "Result",
                "removed_missing",
            ),
            rules_node(
                "native.turn_camera_rig",
                r#""yaw": 30.0, "pitch": -10.0"#,
                &[("rig", "rig")],
                &[("Result", "turned")],
                true,
            ),
            rules_node(
                "native.turn_camera_rig",
                r#""yaw": 30.0, "pitch": -10.0"#,
                &[("rig", "stranger")],
                &[("Result", "turned_stranger")],
                true,
            ),
            Step::Read("native.match_phase", "", "Result", "phase_before"),
            Step::CallKeep("native.join_match", r#""name": "Ada""#, "Result", "ada"),
            Step::CallKeep("native.join_match", r#""name": "Bo""#, "Result", "bo"),
            rules_node(
                "native.match_player",
                r#""player": 1"#,
                none,
                &[("name", "bo_name"), ("team", "bo_team")],
                false,
            ),
            Step::CallKeep(
                "native.add_score",
                r#""player": 0, "points": 5"#,
                "Result",
                "scored_waiting",
            ),
            Step::CallKeep("native.possess", r#""player": 0"#, "Result", "possessed"),
            Step::Read("native.pawn_of", r#""player": 0"#, "Result", "pawn"),
            Step::Read("native.pawn_of", r#""player": 7"#, "Result", "no_pawn"),
            Step::CallKeep(
                "native.player_killed",
                r#""victim": 1, "by": 0"#,
                "Result",
                "killed",
            ),
            Step::CallKeep(
                "native.player_killed",
                r#""victim": 1, "by": 0"#,
                "Result",
                "killed_again",
            ),
            rules_node(
                "native.match_player",
                r#""player": 1"#,
                none,
                &[("deaths", "bo_deaths"), ("alive", "bo_alive")],
                false,
            ),
            Step::Read(
                "native.match_player",
                r#""player": 0"#,
                "kills",
                "ada_kills",
            ),
            Step::Read(
                "native.match_player",
                r#""player": 9"#,
                "found",
                "player_found",
            ),
            Step::Call(
                "native.set_persisted",
                r#""name": "run.coins", "kind": 2, "integer": 42"#,
            ),
            Step::Call(
                "native.set_persisted",
                r#""name": "run.hard", "kind": 1, "boolean": true"#,
            ),
            Step::Call(
                "native.set_persisted",
                r#""name": "run.speed", "kind": 3, "number": 2.5"#,
            ),
            Step::Call("native.set_persisted", &hero),
            Step::Read(
                "native.persisted",
                r#""name": "run.coins""#,
                "integer",
                "kept_coins",
            ),
            Step::Read(
                "native.persisted",
                r#""name": "run.hard""#,
                "boolean",
                "kept_hard",
            ),
            Step::Read(
                "native.persisted",
                r#""name": "run.speed""#,
                "number",
                "kept_speed",
            ),
            Step::Read(
                "native.persisted",
                r#""name": "run.hero""#,
                "text",
                "kept_hero",
            ),
            Step::CallKeep(
                "native.set_persisted",
                r#""name": "run.coins", "kind": 0"#,
                "Result",
                "forgot",
            ),
            Step::CallKeep(
                "native.set_persisted",
                r#""name": "run.coins", "kind": 0"#,
                "Result",
                "forgot_again",
            ),
            Step::Read(
                "native.persisted",
                r#""name": "run.coins""#,
                "found",
                "coins_found",
            ),
            rules_node(
                "native.save_record",
                r#""schema": "progress.schema.ron", "slot": "slot1""#,
                &[("names", "names"), ("values", "values")],
                &[("Result", "saved")],
                true,
            ),
            rules_node(
                "native.save_record",
                r#""schema": "progress.schema.ron", "slot": "slot2""#,
                &[("names", "names"), ("values", "wrong_values")],
                &[("Result", "saved_wrong")],
                true,
            ),
            rules_node(
                "native.load_record",
                r#""schema": "progress.schema.ron", "slot": "slot1""#,
                none,
                &[
                    ("written_at", "written_at"),
                    ("names", "record_names"),
                    ("values", "record_values"),
                ],
                true,
            ),
            Step::CallKeep(
                "native.load_record",
                r#""schema": "progress.schema.ron", "slot": "missing""#,
                "found",
                "slot_found",
            ),
            rules_node(
                "native.perception_sense",
                "",
                &[("source", "told")],
                &[("Result", "sense_team")],
                false,
            ),
            rules_node(
                "native.perception_sense",
                "",
                &[("source", "toucher")],
                &[("Result", "sense_touch")],
                false,
            ),
        ],
    );
    let mut middle_vars = vec![
        ("state_first", "string"),
        ("sent", "bool"),
        ("scored", "bool"),
        ("phase_playing", "u32"),
        ("ada_score", "i32"),
    ];
    let cue_vars: Vec<[String; 5]> = (0..5)
        .map(|i| ["found", "ability", "serial", "cue", "predicted"].map(|f| format!("cue{i}_{f}")))
        .collect();
    for vars in &cue_vars {
        for (name, ty) in vars.iter().zip(["bool", "string", "u32", "string", "bool"]) {
            middle_vars.push((name.as_str(), ty));
        }
    }
    let cue_keeps: Vec<[(&str, &str); 5]> = cue_vars
        .iter()
        .map(|v| {
            [
                ("found", v[0].as_str()),
                ("ability", v[1].as_str()),
                ("serial", v[2].as_str()),
                ("cue", v[3].as_str()),
                ("predicted", v[4].as_str()),
            ]
        })
        .collect();
    let mut middle_steps = vec![
        Step::Read("native.current_state", "", "Result", "state_first"),
        Step::CallKeep(
            "native.send_state_event",
            r#""event": "alert""#,
            "Result",
            "sent",
        ),
    ];
    for keep in &cue_keeps {
        middle_steps.push(rules_node("native.take_ability_cue", "", none, keep, true));
    }
    middle_steps.extend([
        Step::CallKeep(
            "native.add_score",
            r#""player": 0, "points": 5"#,
            "Result",
            "scored",
        ),
        Step::Read("native.match_phase", "", "Result", "phase_playing"),
        Step::Read(
            "native.match_player",
            r#""player": 0"#,
            "score",
            "ada_score",
        ),
    ]);
    let middle = probe_graph(&middle_vars, &middle_steps);
    let finish = probe_graph(
        &[
            ("stranger", "entity"),
            ("state_after", "string"),
            ("stranger_state", "string"),
        ],
        &[
            Step::Read("native.current_state", "", "Result", "state_after"),
            rules_node(
                "native.current_state",
                "",
                ent("stranger"),
                &[("Result", "stranger_state")],
                false,
            ),
        ],
    );
    let (mut world, mut host) = setup(
        "game_rules",
        &[
            ("RulesBegin", begin),
            ("RulesMiddle", middle),
            ("RulesFinish", finish),
        ],
    );
    let entities = common::game_rules_world(&mut host, &mut world, "graph");
    let me = entities.me;
    for ty in [
        "probes.RulesBegin",
        "probes.RulesMiddle",
        "probes.RulesFinish",
    ] {
        host.add_script(&mut world, me, ty).unwrap();
    }
    common::give_rules_entities(&host, &mut world, &entities, "probes.RulesBegin");
    let set = |host: &ScriptHost, world: &mut World, ty: &str, name: &str, value: PropertyValue| {
        host.set_property(world, me, ty, name, value)
            .unwrap_or_else(|e| panic!("{ty}.{name}: {e}"));
    };
    set(
        &host,
        &mut world,
        "probes.RulesFinish",
        "stranger",
        E(entities.stranger.to_bits()),
    );
    let texts = |items: &[&str]| Array(items.iter().map(|t| S((*t).to_owned())).collect());
    let hero = common::rules_hero();
    let names = ["hero", "hard", "coins", "speed", "visited"];
    set(
        &host,
        &mut world,
        "probes.RulesBegin",
        "names",
        texts(&names),
    );
    set(
        &host,
        &mut world,
        "probes.RulesBegin",
        "values",
        texts(&[&hero, "true", "42", "2.25", "docks\nmill"]),
    );
    set(
        &host,
        &mut world,
        "probes.RulesBegin",
        "wrong_values",
        texts(&["Bo", "true", "1.5", "2.25", "docks\nmill"]),
    );

    // Begin: the same answers as the SDKs' `begin`, read through the graph's variables.
    probe(&mut host, &mut world, me, "probes.RulesBegin");
    let read =
        |host: &ScriptHost, world: &World, ty: &str, name: &str| var(host, world, me, ty, name);
    let begin_var = |name: &str| read(&host, &world, "probes.RulesBegin", name);
    let record_values = match begin_var("record_values") {
        Array(values) => values,
        other => panic!("record_values: {other:?}"),
    };
    let record_names = begin_var("record_names");
    assert_eq!(
        record_names,
        texts(&["coins", "visited", "speed", "hard", "hero"]),
        "the schema's order"
    );
    let value = |i: usize| match &record_values[i] {
        S(v) => v.clone(),
        other => panic!("{other:?}"),
    };
    for (name, want) in common::game_rules_begin_answers() {
        let got = match name {
            "has" => Bool(true),
            "pawn_is_me" => Bool(begin_var("pawn") == E(me.to_bits())),
            "no_pawn" => Bool(begin_var("no_pawn") == E(0)),
            "no_player" => Bool(begin_var("player_found") == Bool(false)),
            "coins_gone" => Bool(begin_var("coins_found") == Bool(false)),
            "no_slot" => Bool(begin_var("slot_found") == Bool(false)),
            "record_fields" => PropertyValue::I32(record_values.len() as i32),
            "record_coins" => PropertyValue::I64(value(0).parse().unwrap()),
            "record_visited" => S(value(1).replace('\n', "|")),
            "record_speed" => PropertyValue::F64(value(2).parse().unwrap()),
            "record_hard" => Bool(value(3).parse().unwrap()),
            "record_hero" => S(value(4)),
            "sense_team" | "sense_touch" => match begin_var(name) {
                PropertyValue::I32(v) => U32(v as u32),
                other => other,
            },
            _ => begin_var(name),
        };
        assert_eq!(got, want, "RulesBegin: {name}");
    }
    common::check_game_rules_begun(&mut world, &entities);

    // Middle: the cues as the SDKs keep them, then the rest.
    probe(&mut host, &mut world, me, "probes.RulesMiddle");
    let middle_var = |name: &str| read(&host, &world, "probes.RulesMiddle", name);
    let mut cues = String::new();
    let mut count = 0;
    for vars in &cue_vars {
        if middle_var(&vars[0]) != Bool(true) {
            continue;
        }
        let text = |name: &str| match middle_var(name) {
            S(v) => v,
            other => panic!("{other:?}"),
        };
        let serial = match middle_var(&vars[2]) {
            U32(v) => v,
            other => panic!("{other:?}"),
        };
        let predicted = middle_var(&vars[4]) == Bool(true);
        cues.push_str(&format!(
            "{}#{serial}#{}#{predicted};",
            text(&vars[1]),
            text(&vars[3])
        ));
        count += 1;
    }
    for (name, want) in common::game_rules_middle_answers() {
        let got = match name {
            "cues" => S(cues.clone()),
            "cue_count" => PropertyValue::I32(count),
            _ => middle_var(name),
        };
        assert_eq!(got, want, "RulesMiddle: {name}");
    }
    ackee_engine::state_machines::update_state_machines(&mut world);

    // Finish.
    probe(&mut host, &mut world, me, "probes.RulesFinish");
    for (name, want) in common::game_rules_finish_answers() {
        let got = match name {
            "stranger_state" => Bool(
                read(&host, &world, "probes.RulesFinish", "stranger_state") == S(String::new()),
            ),
            _ => read(&host, &world, "probes.RulesFinish", name),
        };
        assert_eq!(got, want, "RulesFinish: {name}");
    }
}

// ----- ABI 1.51: the mix desk (Phase 83) ------------------------------------------------------

/// The ABI 1.51 mix desk nodes against the world `common::check_mix_desk` gives the probes: the
/// same calls (bar the refused NaN volume, which a graph's pins cannot hold), the same answers,
/// the same requests in the same order, and the same done by the engine with them.
#[test]
fn mix_desk_nodes_do_what_the_sdks_calls_do() {
    let curve = common::mix_desk_curve();
    let hum_pins = format!(
        r#""path": "sounds/hum.ogg", "position": [0.0, 0.0, -4.0], "volume": 0.5, "min_distance": 1.0, "max_distance": 50.0, "rolloff": {}, "bus": 2, "looping": true"#,
        16 + u32::from(curve)
    );
    let steps = vec![
        Step::CallKeep(
            "native.set_control_bus",
            r#""name": "duck", "value": 0.5"#,
            "Result",
            "set",
        ),
        Step::CallKeep(
            "native.set_control_bus",
            r#""name": "swell", "value": 0.5"#,
            "Result",
            "set_wrong",
        ),
        Step::CallKeep(
            "native.gate_control_bus",
            r#""name": "swell", "on": true"#,
            "Result",
            "gated",
        ),
        Step::CallKeep(
            "native.gate_control_bus",
            r#""name": "duck", "on": true"#,
            "Result",
            "gate_wrong",
        ),
        Step::Read(
            "native.control_bus_value",
            r#""name": "duck""#,
            "value",
            "duck",
        ),
        Step::Read(
            "native.control_bus_value",
            r#""name": "nothing""#,
            "found",
            "control_found",
        ),
        Step::CallKeep(
            "native.play_on_beat",
            r#""bus": 1, "path": "sounds/hit.wav", "volume": 0.8, "quantize": 2"#,
            "Result",
            "beat",
        ),
        Step::Read(
            "native.find_audio_curve",
            r#""name": "probe_muffled""#,
            "rolloff",
            "curve",
        ),
        Step::Read(
            "native.find_audio_curve",
            r#""name": "no_such_curve""#,
            "found",
            "curve_found",
        ),
        Step::CallKeep("native.sound_play_at", &hum_pins, "Result", "hum"),
        Step::CallKeep(
            "native.sound_play_at",
            r#""path": "sounds/click.wav", "position": [0.0, 0.0, 0.0], "volume": 1.0, "min_distance": 2.0, "max_distance": 20.0, "rolloff": 2, "bus": 2, "looping": false"#,
            "Result",
            "click",
        ),
        Step::Node {
            key: "native.set_sound_shape",
            pins: r#""kind": 2, "half_extents": [1.0, 2.0, 3.0]"#,
            with: &[("sound", "hum")],
            keep: &[("Result", "shaped")],
            exec: true,
        },
        Step::CallKeep(
            "native.set_sound_shape",
            r#""sound": 0, "kind": 1, "radius": 1.0"#,
            "Result",
            "shape_taken",
        ),
        Step::Call("native.set_headphones", r#""on": true"#),
        Step::Read("native.headphones", "", "Result", "binaural"),
        Step::CallKeep(
            "native.post_middleware_event",
            r#""event": "event:/Hum", "on_entity": true"#,
            "Result",
            "posted",
        ),
        Step::CallKeep(
            "native.post_middleware_event",
            r#""event": "event:/Music""#,
            "Result",
            "global",
        ),
        Step::CallKeep(
            "native.post_middleware_event",
            r#""event": """#,
            "Result",
            "nothing_posted",
        ),
        Step::Call(
            "native.set_middleware_parameter",
            r#""name": "Speed", "value": 0.25, "on_entity": true"#,
        ),
        Step::Node {
            key: "native.stop_middleware_event",
            pins: r#""fade": 0.5"#,
            with: &[("playing", "posted")],
            keep: &[],
            exec: true,
        },
    ];
    let variables = [
        ("set", "bool"),
        ("set_wrong", "bool"),
        ("gated", "bool"),
        ("gate_wrong", "bool"),
        ("duck", "f32"),
        ("control_found", "bool"),
        ("beat", "u32"),
        ("curve", "u32"),
        ("curve_found", "bool"),
        ("hum", "u32"),
        ("click", "u32"),
        ("shaped", "bool"),
        ("shape_taken", "bool"),
        ("binaural", "bool"),
        ("posted", "u32"),
        ("global", "u32"),
        ("nothing_posted", "u32"),
    ];
    let graph = probe_graph(&variables, &steps);
    let (mut world, mut host) = setup("mix_desk", &[("MixDesk", graph)]);
    let entity = common::mix_desk_world(&mut world);
    let ty = "probes.MixDesk";
    host.add_script(&mut world, entity, ty).unwrap();
    probe(&mut host, &mut world, entity, ty);
    for (name, want) in common::mix_desk_answers(curve) {
        let got = match name {
            "has" | "beat_refused" => continue,
            "no_control" => PropertyValue::Bool(
                var(&host, &world, entity, ty, "control_found") == PropertyValue::Bool(false),
            ),
            "no_curve" => PropertyValue::Bool(
                var(&host, &world, entity, ty, "curve_found") == PropertyValue::Bool(false),
            ),
            "shape_refused" => PropertyValue::Bool(
                var(&host, &world, entity, ty, "shape_taken") == PropertyValue::Bool(false),
            ),
            "no_post" => PropertyValue::Bool(
                var(&host, &world, entity, ty, "nothing_posted") == PropertyValue::U32(0),
            ),
            _ => var(&host, &world, entity, ty, name),
        };
        assert_eq!(got, want, "{name}");
    }
    assert_eq!(
        world
            .resource::<ackee_scene::EngineRequests>()
            .unwrap()
            .audio,
        common::mix_desk_requests(entity, curve)
    );
    common::apply_mix_desk(&mut world, entity, curve);
}

// ----- ABI 1.51: splines (Phase 78b) ----------------------------------------------------------

/// The ABI 1.51 spline nodes against the world `common::check_splines` gives the probes: the
/// same questions of the road and the rock, the same answers.
#[test]
fn spline_nodes_do_what_the_sdks_calls_do() {
    let mut steps = vec![
        Step::Read("native.spline_length", "", "Result", "unused"),
        Step::Node {
            key: "native.spline_length",
            pins: "",
            with: &[("entity", "road")],
            keep: &[("Result", "length")],
            exec: false,
        },
        Step::Node {
            key: "native.spline_length",
            pins: "",
            with: &[("entity", "rock")],
            keep: &[("Result", "rock_length")],
            exec: false,
        },
    ];
    const FRAME: [[(&str, &str); 1]; 4] = [
        [("position", "at")],
        [("forward", "forward")],
        [("right", "right")],
        [("up", "up")],
    ];
    for keep in &FRAME {
        steps.push(Step::Node {
            key: "native.spline_at_distance",
            pins: r#""distance": 5.0"#,
            with: &[("entity", "road")],
            keep,
            exec: false,
        });
    }
    steps.extend([
        Step::Node {
            key: "native.spline_at_distance",
            pins: r#""distance": -3.0"#,
            with: &[("entity", "road")],
            keep: &[("position", "start")],
            exec: false,
        },
        Step::Node {
            key: "native.spline_at_distance",
            pins: r#""distance": 1.0"#,
            with: &[("entity", "rock")],
            keep: &[("found", "rock_frame")],
            exec: false,
        },
        Step::Node {
            key: "native.nearest_on_spline",
            pins: r#""point": [12.0, 0.0, -5.0]"#,
            with: &[("entity", "road")],
            keep: &[("Result", "nearest")],
            exec: false,
        },
        Step::Node {
            key: "native.nearest_on_spline",
            pins: r#""point": [0.0, 0.0, 0.0]"#,
            with: &[("entity", "rock")],
            keep: &[("Result", "rock_nearest")],
            exec: false,
        },
    ]);
    let variables = [
        ("road", "entity"),
        ("rock", "entity"),
        ("unused", "f32"),
        ("length", "f32"),
        ("rock_length", "f32"),
        ("at", "vec3"),
        ("forward", "vec3"),
        ("right", "vec3"),
        ("up", "vec3"),
        ("start", "vec3"),
        ("rock_frame", "bool"),
        ("nearest", "f32"),
        ("rock_nearest", "f32"),
    ];
    let graph = probe_graph(&variables, &steps);
    let (mut world, mut host) = setup("splines", &[("Rambler", graph)]);
    let (road, rock) = common::splines_world(&mut host, &mut world);
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    let ty = "probes.Rambler";
    host.add_script(&mut world, me, ty).unwrap();
    for (name, entity) in [("road", road), ("rock", rock)] {
        host.set_property(
            &mut world,
            me,
            ty,
            name,
            PropertyValue::Entity(entity.to_bits()),
        )
        .unwrap();
    }
    probe(&mut host, &mut world, me, ty);
    assert_eq!(
        var(&host, &world, me, ty, "unused"),
        PropertyValue::F32(-1.0),
        "the caller itself has no spline"
    );
    for (name, want) in common::splines_answers(&world, road) {
        let got = match name {
            "has" | "nan_refused" => continue,
            "no_length" => PropertyValue::Bool(
                var(&host, &world, me, ty, "rock_length") == PropertyValue::F32(-1.0),
            ),
            "no_frame" => PropertyValue::Bool(
                var(&host, &world, me, ty, "rock_frame") == PropertyValue::Bool(false),
            ),
            "no_nearest" => PropertyValue::Bool(
                var(&host, &world, me, ty, "rock_nearest") == PropertyValue::F32(-1.0),
            ),
            _ => var(&host, &world, me, ty, name),
        };
        assert_eq!(got, want, "{name}");
    }
}

// ----- ABI 1.51: animators, procedural volumes, spawning with values ----------------------------

/// A node step reading or calling `key` on the variable `on`'s entity, with constant pins.
fn on_entity<'a>(
    key: &'a str,
    pins: &'a str,
    on: &'a [(&'a str, &'a str)],
    keep: &'a [(&'a str, &'a str)],
    exec: bool,
) -> Step<'a> {
    Step::Node {
        key,
        pins,
        with: on,
        keep,
        exec,
    }
}

#[test]
fn animator_nodes_do_what_the_sdks_calls_do() {
    const HERO: &[(&str, &str)] = &[("entity", "hero")];
    const ROCK: &[(&str, &str)] = &[("entity", "rock")];
    const MATCHER: &[(&str, &str)] = &[("entity", "matcher")];
    let observe = [
        on_entity(
            "native.animation_curve",
            r#""name": "Glow""#,
            HERO,
            &[("value", "glow")],
            false,
        ),
        on_entity(
            "native.animation_curve",
            r#""name": "Nothing""#,
            HERO,
            &[("found", "curve_nothing")],
            false,
        ),
        on_entity(
            "native.animation_curve",
            r#""name": "Glow""#,
            ROCK,
            &[("found", "curve_rock")],
            false,
        ),
        on_entity(
            "native.notify_state_active",
            r#""state": "Trail""#,
            HERO,
            &[("Result", "trail_open")],
            false,
        ),
        on_entity(
            "native.notify_state_active",
            r#""state": "Hit""#,
            HERO,
            &[("Result", "hit_open")],
            false,
        ),
        on_entity(
            "native.link_animation_layer",
            r#""layer": "Guarded""#,
            HERO,
            &[("Result", "linked")],
            true,
        ),
        on_entity(
            "native.link_animation_layer",
            r#""layer": "NoSuchLayer""#,
            HERO,
            &[("Result", "link_bad")],
            true,
        ),
        on_entity(
            "native.unlink_animation_layer",
            r#""layer": "Guarded""#,
            HERO,
            &[("Result", "unlinked")],
            true,
        ),
        on_entity(
            "native.unlink_animation_layer",
            r#""layer": "Guarded""#,
            HERO,
            &[("Result", "unlink_again")],
            true,
        ),
        on_entity(
            "native.set_warp_target",
            r#""name": "Vault", "position": [1.0, 0.0, -3.0], "seconds": 0.75"#,
            HERO,
            &[("Result", "warped")],
            true,
        ),
        on_entity(
            "native.set_warp_target",
            r#""name": "Ledge", "position": [0.0, 0.0, 0.0], "seconds": 0.0"#,
            HERO,
            &[("Result", "warp_zero")],
            true,
        ),
        on_entity(
            "native.set_warp_target",
            r#""name": "Vault", "position": [0.0, 0.0, 0.0], "seconds": 1.0"#,
            ROCK,
            &[("Result", "warp_rock")],
            true,
        ),
        on_entity(
            "native.clear_warp",
            r#""name": "Vault""#,
            HERO,
            &[("Result", "cleared")],
            true,
        ),
        on_entity(
            "native.clear_warp",
            r#""name": "Vault""#,
            HERO,
            &[("Result", "clear_again")],
            true,
        ),
        on_entity(
            "native.has_clip",
            r#""clip": "Swing""#,
            HERO,
            &[("Result", "has_swing")],
            false,
        ),
        on_entity(
            "native.has_clip",
            r#""clip": "Fly""#,
            HERO,
            &[("Result", "has_fly")],
            false,
        ),
        on_entity(
            "native.has_clip",
            r#""clip": "Swing""#,
            ROCK,
            &[("Result", "rock_clip")],
            false,
        ),
        on_entity(
            "native.motion_match_state",
            "",
            MATCHER,
            &[("found", "first_match")],
            false,
        ),
    ];
    let read = [
        on_entity(
            "native.motion_match_state",
            "",
            MATCHER,
            &[
                ("found", "matched"),
                ("clip", "match_clip"),
                ("time", "match_time"),
                ("cost", "match_cost"),
                ("searched", "match_searched"),
                ("switched", "match_switched"),
            ],
            false,
        ),
        on_entity(
            "native.motion_match_state",
            "",
            HERO,
            &[("found", "hero_match")],
            false,
        ),
    ];
    let entities = [
        ("hero", "entity"),
        ("matcher", "entity"),
        ("rock", "entity"),
    ];
    let mut observed: Vec<(&str, &str)> = entities.to_vec();
    observed.extend([
        ("glow", "f32"),
        ("curve_nothing", "bool"),
        ("curve_rock", "bool"),
        ("trail_open", "bool"),
        ("hit_open", "bool"),
        ("linked", "bool"),
        ("link_bad", "bool"),
        ("unlinked", "bool"),
        ("unlink_again", "bool"),
        ("warped", "bool"),
        ("warp_zero", "bool"),
        ("warp_rock", "bool"),
        ("cleared", "bool"),
        ("clear_again", "bool"),
        ("has_swing", "bool"),
        ("has_fly", "bool"),
        ("rock_clip", "bool"),
        ("first_match", "bool"),
    ]);
    let mut matched: Vec<(&str, &str)> = entities.to_vec();
    matched.extend([
        ("matched", "bool"),
        ("match_clip", "string"),
        ("match_time", "f32"),
        ("match_cost", "f32"),
        ("match_searched", "bool"),
        ("match_switched", "bool"),
        ("hero_match", "bool"),
    ]);
    let (mut world, mut host) = setup(
        "animators",
        &[
            ("Choreographer", probe_graph(&observed, &observe)),
            ("MatchReader", probe_graph(&matched, &read)),
        ],
    );
    let (hero, matcher, rock) = common::animators_world(&mut host, &mut world);
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    for ty in ["probes.Choreographer", "probes.MatchReader"] {
        host.add_script(&mut world, me, ty).unwrap();
        for (name, entity) in [("hero", hero), ("matcher", matcher), ("rock", rock)] {
            host.set_property(
                &mut world,
                me,
                ty,
                name,
                PropertyValue::Entity(entity.to_bits()),
            )
            .unwrap();
        }
    }
    let ty = "probes.Choreographer";
    let want = common::observe_answers(&world, hero);
    probe(&mut host, &mut world, me, ty);
    for (name, want) in want {
        let (var_name, flip) = match name {
            "has" | "warp_refused" => continue,
            "no_curve" => ("curve_nothing", true),
            "rock_no_curve" => ("curve_rock", true),
            "link_refused" => ("link_bad", true),
            "unlink_refused" => ("unlink_again", true),
            "clear_refused" => ("clear_again", true),
            "no_fly" => ("has_fly", true),
            "rock_no_clip" => ("rock_clip", true),
            other => (other, false),
        };
        let mut got = var(&host, &world, me, ty, var_name);
        if flip && let PropertyValue::Bool(b) = got {
            got = PropertyValue::Bool(!b);
        }
        assert_eq!(got, want, "{name}");
    }
    for refused in ["warp_zero", "warp_rock"] {
        assert_eq!(
            var(&host, &world, me, ty, refused),
            PropertyValue::Bool(false),
            "{refused}"
        );
    }
    ackee_engine::animation_graph::update_animation_graphs(&mut world);
    let ty = "probes.MatchReader";
    let want = common::match_answers(&world, matcher);
    probe(&mut host, &mut world, me, ty);
    for (name, want) in want {
        let got = match name {
            "hero_no_match" => PropertyValue::Bool(
                var(&host, &world, me, ty, "hero_match") == PropertyValue::Bool(false),
            ),
            _ => var(&host, &world, me, ty, name),
        };
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn procedural_nodes_do_what_the_sdks_calls_do() {
    use PropertyValue::{Array, Bool, I32, U64};
    const MEADOW: &[(&str, &str)] = &[("entity", "meadow")];
    const WALKER: &[(&str, &str)] = &[("entity", "walker")];
    let ask = [
        Step::Node {
            key: "native.request_procedural_cells",
            pins: "",
            with: &[("entity", "meadow"), ("xs", "xs"), ("zs", "zs")],
            keep: &[("Result", "asked")],
            exec: true,
        },
        Step::Node {
            key: "native.request_procedural_cells",
            pins: "",
            with: &[("entity", "walker"), ("xs", "xs"), ("zs", "zs")],
            keep: &[("Result", "walker_asked")],
            exec: true,
        },
    ];
    let look = [
        on_entity(
            "native.procedural_cells",
            "",
            MEADOW,
            &[("xs", "cell_xs"), ("zs", "cell_zs"), ("hashes", "hashes")],
            false,
        ),
        on_entity(
            "native.procedural_cells",
            "",
            WALKER,
            &[("xs", "walker_cells")],
            false,
        ),
        on_entity(
            "native.procedural_instances_near",
            r#""center": [8.0, 0.0, 8.0], "radius": 6.0"#,
            MEADOW,
            &[("Result", "near")],
            false,
        ),
        on_entity(
            "native.procedural_point_key",
            "",
            &[("entity", "nearest")],
            &[("Result", "key")],
            false,
        ),
        on_entity(
            "native.procedural_point_key",
            "",
            WALKER,
            &[("Result", "walker_key")],
            false,
        ),
        Step::Node {
            key: "native.remove_procedural_instance",
            pins: "",
            with: &[("entity", "meadow"), ("key", "key")],
            keep: &[("Result", "removed")],
            exec: true,
        },
        Step::Node {
            key: "native.remove_procedural_instance",
            pins: "",
            with: &[("entity", "walker"), ("key", "key")],
            keep: &[("Result", "walker_removed")],
            exec: true,
        },
        on_entity(
            "native.follow_streaming_sources",
            "",
            MEADOW,
            &[("Result", "followed")],
            true,
        ),
        on_entity(
            "native.follow_streaming_sources",
            "",
            WALKER,
            &[("Result", "walker_followed")],
            true,
        ),
    ];
    let entities = [
        ("meadow", "entity"),
        ("walker", "entity"),
        ("nearest", "entity"),
    ];
    let mut asking: Vec<(&str, &str)> = entities.to_vec();
    asking.extend([
        ("xs", "array<i32>"),
        ("zs", "array<i32>"),
        ("asked", "bool"),
        ("walker_asked", "bool"),
    ]);
    let mut looking: Vec<(&str, &str)> = entities.to_vec();
    looking.extend([
        ("cell_xs", "array<i32>"),
        ("cell_zs", "array<i32>"),
        ("hashes", "array<u64>"),
        ("walker_cells", "array<i32>"),
        ("near", "array<entity>"),
        ("key", "u64"),
        ("walker_key", "u64"),
        ("removed", "bool"),
        ("walker_removed", "bool"),
        ("followed", "bool"),
        ("walker_followed", "bool"),
    ]);
    let (mut world, mut host) = setup(
        "procedural",
        &[
            ("Asker", probe_graph(&asking, &ask)),
            ("Looker", probe_graph(&looking, &look)),
        ],
    );
    let (meadow, walker) = common::procedural_world(&mut host, &mut world);
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    for ty in ["probes.Asker", "probes.Looker"] {
        host.add_script(&mut world, me, ty).unwrap();
        for (name, entity) in [("meadow", meadow), ("walker", walker)] {
            host.set_property(
                &mut world,
                me,
                ty,
                name,
                PropertyValue::Entity(entity.to_bits()),
            )
            .unwrap();
        }
    }
    let ty = "probes.Asker";
    host.set_property(&mut world, me, ty, "xs", Array(vec![I32(0), I32(1)]))
        .unwrap();
    host.set_property(&mut world, me, ty, "zs", Array(vec![I32(0), I32(0)]))
        .unwrap();
    probe(&mut host, &mut world, me, ty);
    assert_eq!(var(&host, &world, me, ty, "asked"), Bool(true));
    assert_eq!(var(&host, &world, me, ty, "walker_asked"), Bool(false));
    ackee_engine::procedural::update_procedural(&mut world);
    let want = common::look_answers(&world, meadow);
    let get = |name: &str| want.iter().find(|(n, _)| *n == name).unwrap().1.clone();
    let ty = "probes.Looker";
    host.set_property(&mut world, me, ty, "nearest", get("nearest"))
        .unwrap();
    probe(&mut host, &mut world, me, ty);
    assert_eq!(
        var(&host, &world, me, ty, "cell_xs"),
        Array(vec![I32(0), I32(1)])
    );
    assert_eq!(
        var(&host, &world, me, ty, "cell_zs"),
        Array(vec![I32(0), I32(0)])
    );
    assert_eq!(
        var(&host, &world, me, ty, "hashes"),
        Array(vec![get("first_hash"), get("last_hash")])
    );
    assert_eq!(var(&host, &world, me, ty, "walker_cells"), Array(vec![]));
    let PropertyValue::Array(near) = var(&host, &world, me, ty, "near") else {
        panic!()
    };
    assert_eq!(PropertyValue::U32(near.len() as u32), get("near"));
    assert_eq!(near.first(), Some(&get("nearest")));
    assert_eq!(near.last(), Some(&get("farthest")));
    assert_eq!(var(&host, &world, me, ty, "key"), get("key"));
    assert_eq!(var(&host, &world, me, ty, "walker_key"), U64(0));
    for (name, want) in [
        ("removed", true),
        ("walker_removed", false),
        ("followed", true),
        ("walker_followed", false),
    ] {
        assert_eq!(var(&host, &world, me, ty, name), Bool(want), "{name}");
    }
    let PropertyValue::Entity(nearest) = get("nearest") else {
        panic!()
    };
    assert!(
        !world.is_alive(ackee_ecs::Entity::from_bits(nearest)),
        "despawned"
    );
}

#[test]
fn the_spawn_prefab_with_node_does_what_the_sdks_call_does() {
    use PropertyValue::{Array, F32, I32, String as S};
    let steps = [
        Step::Node {
            key: "native.spawn_prefab_with",
            pins: r#""path": "prefabs/bolt.ron", "position": [3.0, 0.0, 0.0]"#,
            with: &[
                ("components", "components"),
                ("fields", "fields"),
                ("values", "values"),
            ],
            keep: &[("Result", "spawned")],
            exec: true,
        },
        Step::Node {
            key: "native.spawn_prefab_with",
            pins: r#""path": "prefabs/bolt.ron", "position": [3.0, 0.0, 0.0]"#,
            with: &[
                ("components", "components"),
                ("fields", "fields"),
                ("values", "wrong"),
            ],
            keep: &[("Result", "refused")],
            exec: true,
        },
    ];
    let variables = [
        ("components", "array<string>"),
        ("fields", "array<string>"),
        ("values", "array<string>"),
        ("wrong", "array<string>"),
        ("spawned", "entity"),
        ("refused", "entity"),
    ];
    let (mut world, mut host) = setup(
        "spawn_with",
        &[("Spawner", probe_graph(&variables, &steps))],
    );
    let bolt = "probe_rust.Bolt";
    common::spawn_with_world(&mut host, &mut world, bolt);
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    let ty = "probes.Spawner";
    host.add_script(&mut world, me, ty).unwrap();
    let texts = |items: &[&str]| Array(items.iter().map(|t| S((*t).to_owned())).collect());
    for (name, value) in [
        ("components", texts(&[bolt, bolt, bolt])),
        ("fields", texts(&["dir_x", "owner", "hp"])),
        ("values", texts(&["0.5", "ranger", "3"])),
        ("wrong", texts(&["0.5", "ranger", "three"])),
    ] {
        host.set_property(&mut world, me, ty, name, value).unwrap();
    }
    probe(&mut host, &mut world, me, ty);
    assert_eq!(
        var(&host, &world, me, ty, "refused"),
        PropertyValue::Entity(0)
    );
    let PropertyValue::Entity(spawned) = var(&host, &world, me, ty, "spawned") else {
        panic!()
    };
    let spawned = ackee_ecs::Entity::from_bits(spawned);
    assert!(world.is_alive(spawned));
    common::spawn_and_begin(&mut host, &mut world);
    for (name, value) in [
        ("dir_x", F32(0.5)),
        ("owner", S("ranger".into())),
        ("hp", I32(3)),
        ("seen_dir_x", F32(0.5)),
        ("seen_owner", S("ranger".into())),
        ("seen_hp", I32(3)),
    ] {
        assert_eq!(
            host.get_property(&world, spawned, bolt, name),
            Some(value),
            "{name}"
        );
    }
}

#[test]
fn play_animation_on_an_entity_with_no_animator_goes_on_as_the_sdks_do() {
    // Rust's and C++'s `play_animation` answer false for an entity with no animator and the
    // code goes on; the node did the same only since ABI 1.51 (it raised an error that stopped
    // the chain). "Has Clip" tells the two apart.
    let steps = [
        Step::Call(
            "native.play_animation",
            r#""clip": "Run", "blend_seconds": 0.2, "looping": true"#,
        ),
        Step::Read("native.has_clip", r#""clip": "Run""#, "Result", "has_run"),
        Step::Read("native.spline_length", "", "Result", "after"),
    ];
    let variables = [("has_run", "bool"), ("after", "f32")];
    let (mut world, mut host) = setup(
        "play_animation",
        &[("Statue", probe_graph(&variables, &steps))],
    );
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    let ty = "probes.Statue";
    host.add_script(&mut world, me, ty).unwrap();
    probe(&mut host, &mut world, me, ty);
    assert_eq!(
        var(&host, &world, me, ty, "has_run"),
        PropertyValue::Bool(false)
    );
    assert_eq!(
        var(&host, &world, me, ty, "after"),
        PropertyValue::F32(-1.0),
        "the chain went on past the node"
    );
}

// ----- ABI 1.51: cinematics ----------------------------------------------------------------------

/// A step calling `key` with the sequence handle in the variable `cut` or `shot`, constant
/// `pins`, and its result kept as `keep` says.
fn on_sequence<'a>(
    key: &'a str,
    pins: &'a str,
    shot: bool,
    keep: &'a [(&'a str, &'a str)],
) -> Step<'a> {
    Step::Node {
        key,
        pins,
        with: if shot {
            &[("handle", "shot")]
        } else {
            &[("handle", "cut")]
        },
        keep,
        exec: !key.ends_with("sequence_time"),
    }
}

/// The three probe graphs `Cinematographer` is held to: begin, middle and finish.
fn cinematics_graphs() -> Vec<(&'static str, String)> {
    const PATH: &str = r#""path": "cutscenes/probe.sequence.ron""#;
    const RIG: &[(&str, &str)] = &[("entity", "rig")];
    const LAMP: &[(&str, &str)] = &[("entity", "lamp")];
    let begin = vec![
        Step::Node {
            key: "native.start_sequence",
            pins: PATH,
            with: &[],
            keep: &[("Result", "cut")],
            exec: true,
        },
        Step::Node {
            key: "native.bind_sequence",
            pins: r#""path": "Nobody""#,
            with: &[("handle", "cut"), ("entity", "stand_in")],
            keep: &[("Result", "nobody_bound")],
            exec: true,
        },
        Step::Node {
            key: "native.bind_sequence",
            pins: r#""path": "Lamp""#,
            with: &[("handle", "cut"), ("entity", "stand_in")],
            keep: &[("Result", "bound")],
            exec: true,
        },
        Step::CallKeep(
            "native.start_shot",
            r#""path": "cutscenes/probe.sequence.ron", "shot": "close""#,
            "Result",
            "shot",
        ),
        Step::CallKeep(
            "native.start_shot",
            r#""path": "cutscenes/probe.sequence.ron", "shot": "missing""#,
            "Result",
            "missing_shot",
        ),
        Step::Read("native.screen_fade", "", "Result", "fade_before"),
        on_entity(
            "native.set_cinematic_camera",
            r#""control": 0, "value": 0.25"#,
            RIG,
            &[("Result", "rail_set")],
            true,
        ),
        on_entity(
            "native.set_cinematic_camera",
            r#""control": 3, "value": 3.0"#,
            RIG,
            &[("Result", "arm_set")],
            true,
        ),
        on_entity(
            "native.set_cinematic_camera",
            r#""control": 0, "value": 0.5"#,
            LAMP,
            &[("Result", "lamp_set")],
            true,
        ),
        on_entity(
            "native.cinematic_camera",
            r#""control": 0"#,
            RIG,
            &[("value", "rail")],
            false,
        ),
        on_entity(
            "native.cinematic_camera",
            r#""control": 0"#,
            LAMP,
            &[("found", "lamp_found")],
            false,
        ),
        on_entity(
            "native.cinematic_look_at",
            r#""target": "Stand-in", "lag": 0.5"#,
            RIG,
            &[("Result", "looked")],
            true,
        ),
        on_entity(
            "native.cinematic_focus_on",
            r#""target": "Stand-in", "offset": 0.25, "lag": 0.1"#,
            RIG,
            &[("Result", "focused")],
            true,
        ),
        on_entity(
            "native.cinematic_camera",
            r#""control": 4"#,
            RIG,
            &[("value", "focus_offset")],
            false,
        ),
        on_entity(
            "native.cinematic_look_at",
            r#""target": "Lamp", "lag": -1.0"#,
            RIG,
            &[("Result", "look_lagged")],
            true,
        ),
        on_entity(
            "native.cinematic_focus_on",
            r#""target": "Lamp", "offset": 0.0, "lag": 0.0"#,
            LAMP,
            &[("Result", "lamp_focused")],
            true,
        ),
        Step::Node {
            key: "native.record_take",
            pins: "",
            with: &[("targets", "targets")],
            keep: &[("Result", "recording")],
            exec: true,
        },
        Step::Node {
            key: "native.record_take",
            pins: "",
            with: &[("targets", "no_targets")],
            keep: &[("Result", "recorded_again")],
            exec: true,
        },
    ];
    let middle = vec![
        Step::Node {
            key: "native.bind_sequence",
            pins: r#""path": "Lamp""#,
            with: &[("handle", "cut"), ("entity", "lamp")],
            keep: &[("Result", "late_bound")],
            exec: true,
        },
        on_sequence(
            "native.sequence_time",
            "",
            false,
            &[("Result", "time_before")],
        ),
        on_sequence("native.pause_sequence", "", false, &[("Result", "paused")]),
        on_sequence(
            "native.seek_sequence",
            r#""seconds": 0.4"#,
            false,
            &[("Result", "sought")],
        ),
        on_sequence(
            "native.sequence_time",
            "",
            false,
            &[("Result", "sought_time")],
        ),
        on_sequence(
            "native.seek_sequence",
            r#""seconds": -1.0"#,
            false,
            &[("Result", "seek_back")],
        ),
        Step::CallKeep(
            "native.seek_sequence",
            r#""handle": 999, "seconds": 0.5"#,
            "Result",
            "seek_gone",
        ),
        Step::CallKeep(
            "native.pause_sequence",
            r#""handle": 999"#,
            "Result",
            "pause_gone",
        ),
        on_sequence("native.sequence_time", "", true, &[("Result", "shot_time")]),
        Step::Read("native.screen_fade", "", "Result", "fade"),
    ];
    let finish = vec![
        on_sequence(
            "native.sequence_time",
            "",
            true,
            &[("Result", "shot_after")],
        ),
        on_sequence(
            "native.sequence_time",
            "",
            false,
            &[("Result", "held_time")],
        ),
        on_sequence(
            "native.resume_sequence",
            "",
            false,
            &[("Result", "resumed")],
        ),
        Step::CallKeep(
            "native.stop_take",
            r#""path": "../escape.sequence.ron""#,
            "Result",
            "stop_escape",
        ),
        Step::CallKeep(
            "native.stop_take",
            r#""path": "takes/probe.ron""#,
            "Result",
            "stop_suffix",
        ),
        Step::CallKeep(
            "native.stop_take",
            r#""path": "takes/probe.sequence.ron""#,
            "Result",
            "stopped",
        ),
        Step::CallKeep(
            "native.stop_take",
            r#""path": "takes/probe.sequence.ron""#,
            "Result",
            "stopped_again",
        ),
        Step::Read("native.screen_fade", "", "Result", "fade_after"),
    ];
    let entities = [
        ("lamp", "entity"),
        ("stand_in", "entity"),
        ("rig", "entity"),
        ("cut", "u32"),
        ("shot", "u32"),
    ];
    let with = |more: &[(&'static str, &'static str)]| {
        let mut all: Vec<(&str, &str)> = entities.to_vec();
        all.extend_from_slice(more);
        all
    };
    let begin_vars = with(&[
        ("nobody_bound", "bool"),
        ("bound", "bool"),
        ("missing_shot", "u32"),
        ("fade_before", "f32"),
        ("rail_set", "bool"),
        ("arm_set", "bool"),
        ("lamp_set", "bool"),
        ("rail", "f32"),
        ("lamp_found", "bool"),
        ("looked", "bool"),
        ("focused", "bool"),
        ("focus_offset", "f32"),
        ("look_lagged", "bool"),
        ("lamp_focused", "bool"),
        ("targets", "array<string>"),
        ("no_targets", "array<string>"),
        ("recording", "bool"),
        ("recorded_again", "bool"),
    ]);
    let middle_vars = with(&[
        ("late_bound", "bool"),
        ("time_before", "f32"),
        ("paused", "bool"),
        ("sought", "bool"),
        ("sought_time", "f32"),
        ("seek_back", "bool"),
        ("seek_gone", "bool"),
        ("pause_gone", "bool"),
        ("shot_time", "f32"),
        ("fade", "f32"),
    ]);
    let finish_vars = with(&[
        ("shot_after", "f32"),
        ("held_time", "f32"),
        ("resumed", "bool"),
        ("stop_escape", "bool"),
        ("stop_suffix", "bool"),
        ("stopped", "bool"),
        ("stopped_again", "bool"),
        ("fade_after", "f32"),
    ]);
    vec![
        ("CineBegin", probe_graph(&begin_vars, &begin)),
        ("CineMiddle", probe_graph(&middle_vars, &middle)),
        ("CineFinish", probe_graph(&finish_vars, &finish)),
    ]
}

/// The graph's answer to a probe's answer: what the SDKs negate, the graph keeps as the call
/// gave it, so it is read back and negated here.
fn cinematics_graph_answer(
    host: &ScriptHost,
    world: &World,
    me: Entity,
    ty: &str,
    name: &str,
) -> PropertyValue {
    use PropertyValue::{Bool, F32, U32};
    let get = |name: &str| var(host, world, me, ty, name);
    let not = |name: &str| Bool(get(name) == Bool(false));
    match name {
        "has" => Bool(true),
        "no_path" => not("nobody_bound"),
        "no_shot" => Bool(get("missing_shot") == U32(0)),
        "rig_refused" => not("lamp_set"),
        "no_rig" => not("lamp_found"),
        "look_refused" => {
            Bool(get("look_lagged") == Bool(false) && get("lamp_focused") == Bool(false))
        }
        "record_refused" => not("recorded_again"),
        "bind_late" => not("late_bound"),
        "seek_refused" => Bool(get("seek_back") == Bool(false) && get("seek_gone") == Bool(false)),
        "pause_refused" => not("pause_gone"),
        "shot_done" => Bool(get("shot_after") == F32(-1.0)),
        "stop_refused" => {
            Bool(get("stop_escape") == Bool(false) && get("stop_suffix") == Bool(false))
        }
        "stop_again" => not("stopped_again"),
        _ => get(name),
    }
}

#[test]
fn cinematics_nodes_do_what_the_sdks_calls_do() {
    use PropertyValue::{Array, String};
    let (mut world, mut host) = setup("cinematics", &cinematics_graphs());
    let cine = common::cinematics_world(&mut host, &mut world, "graphs");
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    for ty in ["probes.CineBegin", "probes.CineMiddle", "probes.CineFinish"] {
        host.add_script(&mut world, me, ty).unwrap();
        for (name, entity) in [
            ("lamp", cine.lamp),
            ("stand_in", cine.stand_in),
            ("rig", cine.rig),
        ] {
            host.set_property(
                &mut world,
                me,
                ty,
                name,
                PropertyValue::Entity(entity.to_bits()),
            )
            .unwrap();
        }
    }
    let ty = "probes.CineBegin";
    host.set_property(
        &mut world,
        me,
        ty,
        "targets",
        Array(vec![String("Stand-in".into())]),
    )
    .unwrap();
    probe(&mut host, &mut world, me, ty);
    for (name, want) in common::cinematics_begin_answers() {
        assert_eq!(
            cinematics_graph_answer(&host, &world, me, ty, name),
            want,
            "{name}"
        );
    }
    let (cut, shot) = (
        var(&host, &world, me, ty, "cut"),
        var(&host, &world, me, ty, "shot"),
    );
    for ty in ["probes.CineMiddle", "probes.CineFinish"] {
        host.set_property(&mut world, me, ty, "cut", cut.clone())
            .unwrap();
        host.set_property(&mut world, me, ty, "shot", shot.clone())
            .unwrap();
    }
    common::cinematics_tick(&mut world, 6);
    let want = common::cinematics_middle_answers(&world);
    let ty = "probes.CineMiddle";
    probe(&mut host, &mut world, me, ty);
    for (name, want) in want {
        assert_eq!(
            cinematics_graph_answer(&host, &world, me, ty, name),
            want,
            "{name}"
        );
    }
    common::cinematics_tick(&mut world, 30);
    let want = common::cinematics_finish_answers(&world);
    let ty = "probes.CineFinish";
    probe(&mut host, &mut world, me, ty);
    for (name, want) in want {
        assert_eq!(
            cinematics_graph_answer(&host, &world, me, ty, name),
            want,
            "{name}"
        );
    }
    common::check_cinematics_engine(&world, &cine);
}

/// A graph waiting on the latent "Play Shot": its `Completed` fires on the first update after the
/// shot's last tick, and a shot the sequence has not got leaves by `Failed` at once.
const SHOT_WAITER: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "shot", type: "string"),
        (name: "done", type: "bool"),
        (name: "failed", type: "bool"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "self.get.shot"),
                (id: 3, key: "native.play_shot", pins: {"path": "cutscenes/probe.sequence.ron"}),
                (id: 4, key: "self.set.done", pins: {"Value": true}),
                (id: 5, key: "self.set.failed", pins: {"Value": true}),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Value"), to: (3, "shot")),
                (from: (3, "Completed"), to: (4, "exec")),
                (from: (3, "Failed"), to: (5, "exec")),
            ],
        ),
    ],
)"#;

#[test]
fn the_play_shot_node_waits_for_the_shot_to_end() {
    use PropertyValue::{Bool, String};
    let (mut world, mut host) = setup("play_shot", &[("ShotWaiter", SHOT_WAITER.to_owned())]);
    common::cinematics_world(&mut host, &mut world, "latent");
    let ty = "probes.ShotWaiter";
    let waiter = world.spawn_bundle((ackee_scene::Transform::default(),));
    let missing = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(&mut world, waiter, ty).unwrap();
    host.add_script(&mut world, missing, ty).unwrap();
    host.set_property(&mut world, waiter, ty, "shot", String("close".into()))
        .unwrap();
    host.set_property(&mut world, missing, ty, "shot", String("missing".into()))
        .unwrap();
    let mut ended_on = None;
    let mut done_on = None;
    for update in 1..=40 {
        host.update(&mut world, 1.0 / 60.0);
        if var(&host, &world, waiter, ty, "done") == Bool(true) && done_on.is_none() {
            done_on = Some(update);
        }
        if update == 1 {
            assert_eq!(
                var(&host, &world, missing, ty, "failed"),
                Bool(true),
                "no such shot"
            );
            assert_eq!(var(&host, &world, missing, ty, "done"), Bool(false));
        }
        common::cinematics_tick(&mut world, 1);
        let sequences = world
            .resource::<ackee_engine::sequences::Sequences>()
            .unwrap();
        if sequences.finished.contains(&1) {
            ended_on = Some(update);
        }
    }
    let ended_on = ended_on.expect("the shot ended");
    assert!((30..=31).contains(&ended_on), "{ended_on}");
    assert_eq!(
        done_on,
        Some(ended_on + 1),
        "completed on the update after its last tick"
    );
    assert_eq!(var(&host, &world, waiter, ty, "failed"), Bool(false));
}

// ----- UI designer (Phase 82) -------------------------------------------------------------------

const LAYOUT: &[(&str, &str)] = &[("layout", "layout")];
const MENU: &[(&str, &str)] = &[("layout", "menu")];
const CONFIRM: &[(&str, &str)] = &[("layout", "confirm")];

/// A node of the layout in the variable that `with` names, its output `out` kept in `var`.
fn on_layout(
    key: &'static str,
    pins: &'static str,
    with: &'static [(&'static str, &'static str)],
    out: &'static str,
    var: &'static str,
    exec: bool,
) -> Step<'static> {
    Step::Node {
        key,
        pins,
        with,
        keep: Box::leak(Box::new([(out, var)])),
        exec,
    }
}

/// The designer probes as graphs: `LayoutOpen` does what the probes' `open` does with the
/// engine's layout, `LayoutDraw` their `draw_engine`, and the `Screens*` their `screens_*`.
fn ui_designer_graphs() -> Vec<(&'static str, String)> {
    let mut open = vec![
        Step::CallKeep(
            "native.open_layout",
            r#""path": "ui/parity.ui.ron""#,
            "Result",
            "layout",
        ),
        Step::CallKeep(
            "native.open_layout",
            r#""path": "ui/missing.ui.ron""#,
            "Result",
            "missing_layout",
        ),
        Step::CallKeep(
            "native.open_layout",
            r#""path": "ui/binary.ui.ron""#,
            "Result",
            "binary_layout",
        ),
    ];
    let numbers = [
        r#""name": "score", "value": 1234.0"#,
        r#""name": "hp", "value": 0.456"#,
        r#""name": "lives", "value": 3.0"#,
        r#""name": "volume", "value": 0.5"#,
        r#""name": "difficulty", "value": 1.0"#,
        r#""name": "scroll", "value": 10.0"#,
        r#""name": "fade", "value": 0.75"#,
    ];
    let sets = [
        "set_0", "set_1", "set_2", "set_3", "set_4", "set_5", "set_6",
    ];
    for (pins, var) in numbers.into_iter().zip(sets) {
        open.push(on_layout(
            "native.set_layout_number",
            pins,
            LAYOUT,
            "Result",
            var,
            true,
        ));
    }
    open.extend([
        on_layout(
            "native.set_layout_text",
            r#""name": "name", "value": "Ada""#,
            LAYOUT,
            "Result",
            "set_7",
            true,
        ),
        on_layout(
            "native.set_layout_bool",
            r#""name": "subtitles", "value": true"#,
            LAYOUT,
            "Result",
            "set_8",
            true,
        ),
        on_layout(
            "native.set_layout_bool",
            r#""name": "alive", "value": true"#,
            LAYOUT,
            "Result",
            "set_9",
            true,
        ),
        on_layout(
            "native.set_layout_bool",
            r#""name": "debug", "value": false"#,
            LAYOUT,
            "Result",
            "set_10",
            true,
        ),
        on_layout(
            "native.set_layout_number",
            r#""name": "", "value": 1.0"#,
            LAYOUT,
            "Result",
            "set_empty",
            true,
        ),
        Step::CallKeep(
            "native.set_layout_text",
            r#""layout": 999, "name": "name", "value": "x""#,
            "Result",
            "set_gone",
        ),
        on_layout(
            "native.set_layout_theme",
            r#""theme": "contrast""#,
            LAYOUT,
            "Result",
            "themed",
            true,
        ),
        on_layout(
            "native.play_layout_animation",
            r#""animation": "intro""#,
            LAYOUT,
            "Result",
            "played",
            true,
        ),
        on_layout(
            "native.play_layout_animation",
            r#""animation": "nope""#,
            LAYOUT,
            "Result",
            "played_nope",
            true,
        ),
        on_layout(
            "native.go_to_layout_state",
            r#""state": "open""#,
            LAYOUT,
            "Result",
            "went",
            true,
        ),
        on_layout(
            "native.go_to_layout_state",
            r#""state": "nope""#,
            LAYOUT,
            "Result",
            "went_nope",
            true,
        ),
        Step::Node {
            key: "native.layout_number",
            pins: r#""name": "score""#,
            with: LAYOUT,
            keep: &[("found", "number_found"), ("value", "number")],
            exec: false,
        },
        Step::Read(
            "native.layout_number",
            r#""layout": 999, "name": "score""#,
            "found",
            "gone_found",
        ),
        on_layout(
            "native.layout_text",
            r#""name": "name""#,
            LAYOUT,
            "Result",
            "text",
            false,
        ),
    ]);
    let mut open_vars = vec![
        ("layout", "u32"),
        ("missing_layout", "u32"),
        ("binary_layout", "u32"),
        ("set_empty", "bool"),
        ("set_gone", "bool"),
        ("themed", "bool"),
        ("played", "bool"),
        ("played_nope", "bool"),
        ("went", "bool"),
        ("went_nope", "bool"),
        ("number_found", "bool"),
        ("number", "f64"),
        ("gone_found", "bool"),
        ("text", "string"),
    ];
    for i in 0..=10 {
        open_vars.push((Box::leak(format!("set_{i}").into_boxed_str()), "bool"));
    }
    let mut draw = vec![Step::Node {
        key: "native.draw_layout",
        pins: "",
        with: LAYOUT,
        keep: &[("Result", "back")],
        exec: true,
    }];
    let mut draw_vars = vec![("layout", "u32"), ("back", "bool"), ("subtitles", "f64")];
    for id in common::DESIGNER_IDS {
        let var: &'static str = Box::leak(format!("fired_{id}").into_boxed_str());
        let pins: &'static str = Box::leak(format!(r#""id": "{id}""#).into_boxed_str());
        draw.push(on_layout(
            "native.layout_fired",
            pins,
            LAYOUT,
            "Result",
            var,
            false,
        ));
        draw_vars.push((var, "bool"));
    }
    draw.push(Step::Node {
        key: "native.layout_number",
        pins: r#""name": "subtitles""#,
        with: LAYOUT,
        keep: &[("value", "subtitles")],
        exec: false,
    });
    let screens_open = vec![
        Step::CallKeep(
            "native.open_layout",
            r#""path": "ui/menu.ui.ron""#,
            "Result",
            "menu",
        ),
        Step::CallKeep(
            "native.open_layout",
            r#""path": "ui/confirm.ui.ron""#,
            "Result",
            "confirm",
        ),
        on_layout(
            "native.push_screen",
            r#""name": "menu""#,
            MENU,
            "Result",
            "pushed_menu",
            true,
        ),
        on_layout(
            "native.push_screen",
            r#""name": "again""#,
            MENU,
            "Result",
            "pushed_again",
            true,
        ),
        on_layout(
            "native.push_screen",
            r#""name": """#,
            CONFIRM,
            "Result",
            "pushed_empty",
            true,
        ),
        Step::CallKeep(
            "native.push_screen",
            r#""layout": 999, "name": "gone""#,
            "Result",
            "pushed_gone",
        ),
        on_layout(
            "native.push_screen",
            r#""name": "confirm""#,
            CONFIRM,
            "Result",
            "pushed_confirm",
            true,
        ),
        Step::Read("native.top_screen", "", "Result", "top"),
    ];
    let screens_open_vars = [
        ("menu", "u32"),
        ("confirm", "u32"),
        ("pushed_menu", "bool"),
        ("pushed_again", "bool"),
        ("pushed_empty", "bool"),
        ("pushed_gone", "bool"),
        ("pushed_confirm", "bool"),
        ("top", "string"),
    ];
    let mut screens_draw = vec![
        Step::CallKeep("native.draw_screens", "", "Result", "back"),
        Step::Read("native.top_screen", "", "Result", "top_after"),
    ];
    let mut screens_draw_vars = vec![("menu", "u32"), ("back", "bool"), ("top_after", "string")];
    for id in common::DESIGNER_SCREEN_IDS {
        let var: &'static str = Box::leak(format!("fired_{id}").into_boxed_str());
        let pins: &'static str = Box::leak(format!(r#""id": "{id}""#).into_boxed_str());
        screens_draw.push(on_layout(
            "native.layout_fired",
            pins,
            MENU,
            "Result",
            var,
            false,
        ));
        screens_draw_vars.push((var, "bool"));
    }
    let screens_close = vec![
        Step::CallKeep("native.pop_screen", "", "Result", "popped"),
        Step::CallKeep("native.pop_screen", "", "Result", "popped_again"),
        Step::Read("native.top_screen", "", "Result", "top_none"),
        on_layout(
            "native.push_screen",
            r#""name": "confirm""#,
            CONFIRM,
            "Result",
            "pushed_back",
            true,
        ),
        on_layout("native.close_layout", "", CONFIRM, "Result", "closed", true),
        Step::Read("native.top_screen", "", "Result", "top_closed"),
        on_layout(
            "native.close_layout",
            "",
            CONFIRM,
            "Result",
            "closed_again",
            true,
        ),
        on_layout(
            "native.close_layout",
            "",
            MENU,
            "Result",
            "closed_menu",
            true,
        ),
    ];
    let screens_close_vars = [
        ("menu", "u32"),
        ("confirm", "u32"),
        ("popped", "bool"),
        ("popped_again", "bool"),
        ("top_none", "string"),
        ("pushed_back", "bool"),
        ("closed", "bool"),
        ("top_closed", "string"),
        ("closed_again", "bool"),
        ("closed_menu", "bool"),
    ];
    vec![
        ("LayoutOpen", probe_graph(&open_vars, &open)),
        ("LayoutDraw", probe_graph(&draw_vars, &draw)),
        (
            "ScreensOpen",
            probe_graph(&screens_open_vars, &screens_open),
        ),
        (
            "ScreensDraw",
            probe_graph(&screens_draw_vars, &screens_draw),
        ),
        (
            "ScreensClose",
            probe_graph(&screens_close_vars, &screens_close),
        ),
    ]
}

/// The designer graphs draw, frame by frame, exactly what the Rust SDK's `Ui` and `Screens` draw
/// in `Designer`'s run (and so what the engine's layouts and C++'s draw: `check_ui_designer`
/// holds those to it), through the file's hot reload, with the probes' answers.
#[test]
fn ui_designer_nodes_draw_what_the_sdks_draw() {
    use PropertyValue::{Bool, F64, String, U32};
    let reference = {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, common::probe_rust("a"))
            .unwrap();
        let draws = common::check_ui_designer(
            &mut host,
            &mut world,
            "probe_rust.Designer",
            "graphs-reference",
        );
        host.unload_all(&mut world);
        draws
    };
    assert_eq!(
        reference.len(),
        common::DESIGNER_FRAMES + common::DESIGNER_SCREEN_FRAMES
    );
    let (mut world, mut host) = setup("ui_designer", &ui_designer_graphs());
    let dir = common::ui_designer_assets("graphs");
    common::ui_designer_world(&mut host, &mut world, &dir);
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    for ty in [
        "probes.LayoutOpen",
        "probes.LayoutDraw",
        "probes.ScreensOpen",
        "probes.ScreensDraw",
        "probes.ScreensClose",
    ] {
        host.add_script(&mut world, me, ty).unwrap();
    }
    let ty = "probes.LayoutOpen";
    probe(&mut host, &mut world, me, ty);
    let get =
        |host: &ScriptHost, world: &World, ty: &str, name: &str| var(host, world, me, ty, name);
    assert_eq!(get(&host, &world, ty, "layout"), U32(1));
    assert_eq!(get(&host, &world, ty, "missing_layout"), U32(0));
    assert_eq!(get(&host, &world, ty, "binary_layout"), U32(0));
    for i in 0..=10 {
        assert_eq!(
            get(&host, &world, ty, &format!("set_{i}")),
            Bool(true),
            "set_{i}"
        );
    }
    for (name, want) in [
        ("set_empty", Bool(false)),
        ("set_gone", Bool(false)),
        ("themed", Bool(true)),
        ("played", Bool(true)),
        ("played_nope", Bool(false)),
        ("went", Bool(true)),
        ("went_nope", Bool(false)),
        ("number_found", Bool(true)),
        ("number", F64(1234.0)),
        ("gone_found", Bool(false)),
        ("text", String("Ada".into())),
    ] {
        assert_eq!(get(&host, &world, ty, name), want, "{name}");
    }
    assert_eq!(common::take_ui_draws(&mut world), "[]\n[]");
    let ty = "probes.LayoutDraw";
    host.set_property(&mut world, me, ty, "layout", U32(1))
        .unwrap();
    let keys = common::designer_keys();
    for (frame, wanted) in reference.iter().enumerate().take(common::DESIGNER_FRAMES) {
        if frame == common::DESIGNER_RELOAD_FRAME {
            common::designer_save(&dir);
        }
        common::ui_designer_input(&mut world, frame, &keys);
        probe(&mut host, &mut world, me, ty);
        let draws = common::take_ui_draws(&mut world);
        assert_eq!(
            &draws, wanted,
            "frame {frame}: the graph's layout draws what the Rust SDK's draws"
        );
        let fired: Vec<&str> = common::DESIGNER_IDS
            .into_iter()
            .filter(|id| get(&host, &world, ty, &format!("fired_{id}")) == Bool(true))
            .collect();
        let (want_fired, want_back) = common::designer_frame_answers(frame);
        assert_eq!(fired.join(","), want_fired, "frame {frame}");
        assert_eq!(
            get(&host, &world, ty, "back"),
            Bool(want_back),
            "frame {frame}"
        );
    }
    let layouts = world.resource::<ackee_script_host::UiLayouts>().unwrap();
    assert_eq!(
        layouts.get(1).unwrap().generation,
        2,
        "the graph's layout reloaded"
    );
    let ty = "probes.ScreensOpen";
    probe(&mut host, &mut world, me, ty);
    for (name, want) in [
        ("menu", U32(2)),
        ("confirm", U32(3)),
        ("pushed_menu", Bool(true)),
        ("pushed_again", Bool(false)),
        ("pushed_empty", Bool(false)),
        ("pushed_gone", Bool(false)),
        ("pushed_confirm", Bool(true)),
        ("top", String("confirm".into())),
    ] {
        assert_eq!(get(&host, &world, ty, name), want, "{name}");
    }
    for ty in ["probes.ScreensDraw", "probes.ScreensClose"] {
        host.set_property(&mut world, me, ty, "menu", U32(2))
            .unwrap();
        host.set_property(&mut world, me, ty, "confirm", U32(3))
            .ok();
    }
    let ty = "probes.ScreensDraw";
    let keys = common::designer_screen_keys();
    for frame in 0..common::DESIGNER_SCREEN_FRAMES {
        common::ui_designer_input(&mut world, frame, &keys);
        probe(&mut host, &mut world, me, ty);
        let draws = common::take_ui_draws(&mut world);
        assert_eq!(
            draws,
            reference[common::DESIGNER_FRAMES + frame],
            "screens frame {frame}: the graph's stack draws what the Rust SDK's draws"
        );
        assert_eq!(
            get(&host, &world, ty, "back"),
            Bool(frame == 1),
            "frame {frame}"
        );
        assert_eq!(
            get(&host, &world, ty, "top_after"),
            String(if frame == 0 { "confirm" } else { "menu" }.into()),
            "frame {frame}"
        );
        assert_eq!(
            get(&host, &world, ty, "fired_play"),
            Bool(frame == 3),
            "frame {frame}"
        );
    }
    let ty = "probes.ScreensClose";
    probe(&mut host, &mut world, me, ty);
    for (name, want) in [
        ("popped", Bool(true)),
        ("popped_again", Bool(false)),
        ("top_none", String(std::string::String::new())),
        ("pushed_back", Bool(true)),
        ("closed", Bool(true)),
        ("top_closed", String(std::string::String::new())),
        ("closed_again", Bool(false)),
        ("closed_menu", Bool(true)),
    ] {
        assert_eq!(get(&host, &world, ty, name), want, "{name}");
    }
    let layouts = world.resource::<ackee_script_host::UiLayouts>().unwrap();
    assert!(layouts.screens().is_empty());
    assert_eq!(layouts.handles(), [1]);
}

// ----- ABI 1.51: low latency (ADR 0126) ---------------------------------------------------------

/// The ABI 1.51 low latency nodes against the worlds `common::check_low_latency` gives the
/// probes (a renderer without a window, then one with a driver's mode): the same questions, the
/// same answers, and a mode that is not one refused, which the SDKs' enums cannot ask for.
#[test]
fn low_latency_nodes_do_what_the_sdks_calls_do() {
    const REPORT: [(&str, &str); 13] = [
        ("found", "reported"),
        ("frame", "frame"),
        ("driver_frames", "driver_frames"),
        ("input_to_present_ms", "input_to_present_ms"),
        ("driver_total_ms", "driver_total_ms"),
        ("driver_game_ms", "driver_game_ms"),
        ("driver_render_ms", "driver_render_ms"),
        ("simulation_ms", "simulation_ms"),
        ("render_submit_ms", "render_submit_ms"),
        ("present_ms", "present_ms"),
        ("driver_ms", "driver_ms"),
        ("os_render_queue_ms", "os_render_queue_ms"),
        ("gpu_render_ms", "gpu_render_ms"),
    ];
    let steps = [
        Step::Read("native.low_latency_technology", "", "Result", "technology"),
        Step::Read("native.low_latency_reason", "", "Result", "reason"),
        Step::Read("native.low_latency", "", "Result", "mode_before"),
        Step::CallKeep("native.set_low_latency", r#""mode": 1"#, "Result", "set_on"),
        Step::Read("native.low_latency", "", "Result", "mode_on"),
        Step::CallKeep(
            "native.set_low_latency",
            r#""mode": 7"#,
            "Result",
            "set_wrong",
        ),
        Step::Read("native.low_latency", "", "Result", "mode_kept"),
        Step::CallKeep(
            "native.set_low_latency",
            r#""mode": 2"#,
            "Result",
            "set_boost",
        ),
        Step::Read("native.low_latency", "", "Result", "mode_boost"),
        Step::Node {
            key: "native.latency_report",
            pins: "",
            with: &[],
            keep: &REPORT,
            exec: false,
        },
    ];
    let variables = [
        ("technology", "u32"),
        ("reason", "string"),
        ("mode_before", "u32"),
        ("set_on", "bool"),
        ("mode_on", "u32"),
        ("set_wrong", "bool"),
        ("mode_kept", "u32"),
        ("set_boost", "bool"),
        ("mode_boost", "u32"),
        ("reported", "bool"),
        ("frame", "u64"),
        ("driver_frames", "u32"),
        ("input_to_present_ms", "f32"),
        ("driver_total_ms", "f32"),
        ("driver_game_ms", "f32"),
        ("driver_render_ms", "f32"),
        ("simulation_ms", "f32"),
        ("render_submit_ms", "f32"),
        ("present_ms", "f32"),
        ("driver_ms", "f32"),
        ("os_render_queue_ms", "f32"),
        ("gpu_render_ms", "f32"),
    ];
    let graph = probe_graph(&variables, &steps);
    let (mut world, mut host) = setup("low_latency", &[("Pacer", graph)]);
    if !common::low_latency_world(&mut world) {
        return;
    }
    let me = world.spawn_bundle((ackee_scene::Transform::default(),));
    let ty = "probes.Pacer";
    host.add_script(&mut world, me, ty).unwrap();
    for driven in [false, true] {
        if driven {
            common::drive_low_latency(&mut world);
        }
        let want = common::low_latency_answers(&world);
        common::check_low_latency_answers(&want, driven);
        probe(&mut host, &mut world, me, ty);
        for (name, want) in want {
            let got = match name {
                "has" => continue,
                // The node answers the technology's number, which the SDKs turn into a name.
                "technology" => PropertyValue::String(
                    match var(&host, &world, me, ty, "technology") {
                        PropertyValue::U32(0) => "",
                        PropertyValue::U32(1) => "NVIDIA Reflex",
                        other => panic!("technology: {other:?}"),
                    }
                    .to_owned(),
                ),
                _ => var(&host, &world, me, ty, name),
            };
            assert_eq!(got, want, "{name} (driven: {driven})");
        }
        assert_eq!(
            var(&host, &world, me, ty, "set_wrong"),
            PropertyValue::Bool(false),
            "7 is not a mode"
        );
        assert_eq!(
            var(&host, &world, me, ty, "mode_kept"),
            PropertyValue::U32(1),
            "a refused mode changes nothing"
        );
        assert_eq!(common::low_latency_mode(&world), 2, "left at boost");
    }
}

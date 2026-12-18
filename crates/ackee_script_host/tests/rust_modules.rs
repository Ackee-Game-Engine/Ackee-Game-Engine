//! End-to-end tests with a real Rust module (`test_modules/probe_rust`).

mod common;

use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{Language, ScriptError, ScriptHost};

const PROBE: &str = "probe_rust.Probe";

fn translation(world: &World, entity: ackee_ecs::Entity) -> Vec3 {
    world
        .get::<Transform>(entity)
        .expect("entity has a transform")
        .translation
}

#[test]
fn loads_module_and_runs_lifecycle() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host.load_module(&mut world, &path).unwrap();

    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_rust");
    assert_eq!(info.language, Language::Rust);
    assert_eq!(info.language_label(), "Rust 2024");
    assert!(info.toolchain.starts_with("rustc 1."), "{}", info.toolchain);
    assert_eq!(
        host.type_names(),
        [
            "probe_rust.Actor",
            "probe_rust.Agent",
            "probe_rust.AlarmReader",
            "probe_rust.Bolt",
            "probe_rust.Broadcaster",
            "probe_rust.Caller",
            "probe_rust.Cartographer",
            "probe_rust.Choreographer",
            "probe_rust.Chronicler",
            "probe_rust.Cinematographer",
            "probe_rust.Concierge",
            "probe_rust.Couch",
            "probe_rust.Crowded",
            "probe_rust.Crowder",
            "probe_rust.Designer",
            "probe_rust.Despawner",
            "probe_rust.Director",
            "probe_rust.Diver",
            "probe_rust.Driver",
            "probe_rust.FailsOnFrame",
            "probe_rust.Flipbook",
            "probe_rust.FollowUp",
            "probe_rust.Forager",
            "probe_rust.Forecaster",
            "probe_rust.Gamer",
            "probe_rust.Groundskeeper",
            "probe_rust.Gunner",
            "probe_rust.Handheld",
            "probe_rust.Heard",
            "probe_rust.Inventory",
            "probe_rust.Layouts",
            "probe_rust.Lifeline",
            "probe_rust.Listener",
            "probe_rust.Mechanic",
            "probe_rust.Medic",
            "probe_rust.Menus",
            "probe_rust.MixDesk",
            "probe_rust.Mixer",
            "probe_rust.Mover",
            "probe_rust.Navigator",
            "probe_rust.Netter",
            "probe_rust.Notifier",
            "probe_rust.Observer",
            "probe_rust.Operator",
            "probe_rust.OwnsTheFakedDlc",
            "probe_rust.Pacer",
            "probe_rust.Painter",
            "probe_rust.Parallel",
            "probe_rust.PassesQuietly",
            "probe_rust.Patient",
            "probe_rust.Placard",
            "probe_rust.Plateau",
            "probe_rust.Probe",
            "probe_rust.Puppet",
            "probe_rust.Quartermaster",
            "probe_rust.Rambler",
            "probe_rust.Ranker",
            "probe_rust.Reacher",
            "probe_rust.Referee",
            "probe_rust.Rig",
            "probe_rust.Rubble",
            "probe_rust.Ruler",
            "probe_rust.SavesFirst",
            "probe_rust.SavesSecond",
            "probe_rust.Scoper",
            "probe_rust.Screener",
            "probe_rust.Scribe",
            "probe_rust.Shipper",
            "probe_rust.Shopper",
            "probe_rust.Sketcher",
            "probe_rust.Skywatcher",
            "probe_rust.Sparker",
            "probe_rust.Stall",
            "probe_rust.Steward",
            "probe_rust.Storefront",
            "probe_rust.Streamer",
            "probe_rust.Strider",
            "probe_rust.Surveyor",
            "probe_rust.Synthesist",
            "probe_rust.Thruster",
            "probe_rust.Timekeeper",
            "probe_rust.Typist",
            "probe_rust.Wader",
            "probe_rust.Waiter",
            "probe_rust.Wayfarer",
            "probe_rust.Weatherman",
            "probe_rust.Woodsman"
        ]
    );

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, PROBE).unwrap();
    assert_eq!(
        host.get_property(&world, entity, PROBE, "ticks"),
        Some(PropertyValue::I32(0))
    );
    assert_eq!(
        host.get_property(&world, entity, PROBE, "speed"),
        Some(PropertyValue::F32(1.0))
    );

    for _ in 0..3 {
        host.update(&mut world, 0.5);
    }
    assert_eq!(
        host.get_property(&world, entity, PROBE, "ticks"),
        Some(PropertyValue::I32(3))
    );
    let t = translation(&world, entity);
    assert_eq!(t.x, 100.0, "on_begin_play runs exactly once");
    assert!((t.y - 1.5).abs() < 1e-5, "on_tick moved the entity: {t}");

    // Despawning through the host runs on_end_play, which spawns a marker entity.
    assert!(host.despawn(&mut world, entity));
    let marker = world
        .query_ref::<&Transform>()
        .find(|t| t.translation.x == 777.0)
        .copied();
    assert_eq!(
        marker.map(|t| t.translation.y),
        Some(3.0),
        "on_end_play saw ticks = 3"
    );

    host.unload_all(&mut world);
}

/// A module built against ABI 1.1 (no extension tables, old API prefix) still loads and
/// runs under the current host.
#[test]
fn frozen_abi_1_1_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_1())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_1");
    let ty = "probe_abi_1_1.Climber";
    assert!(host.functions(ty).is_empty() && host.events(ty).is_empty());
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    assert_eq!(
        host.get_property(&world, entity, ty, "ticks"),
        Some(PropertyValue::I32(3))
    );
    assert_eq!(
        host.get_property(&world, entity, ty, "height"),
        Some(PropertyValue::F32(5.0))
    );
    assert_eq!(translation(&world, entity).y, 5.0);
    host.unload_all(&mut world);
}

/// A module built against ABI 1.21 — the last minor before Phase 31's — loads and runs under
/// this host unchanged: its description (with the 1.3 extension pointer left null) is read as
/// 1.21's, the table it is handed is at least as long as 1.21's, and the 1.21 calls are where
/// 1.21 put them, because 1.22's were appended after them.
#[test]
fn frozen_abi_1_21_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_21())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_21");
    let ty = "probe_abi_1_21.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("height"), Some(PropertyValue::F32(5.0)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("table_holds_1_21"), Some(PropertyValue::Bool(true)));
    // Not asked yet (no player settings here), and no crash reports set up: the 1.21 calls
    // answered from where 1.21 put them.
    assert_eq!(get("consent"), Some(PropertyValue::I32(-1)));
    assert_eq!(get("pending"), Some(PropertyValue::I32(0)));
    assert_eq!(translation(&world, entity).y, 5.0);
    host.unload_all(&mut world);
}

/// A module built against ABI 1.22 — the last minor before Phase 32's — loads and runs under
/// this host unchanged: its description is read as 1.22's, the table it is handed is at least as
/// long as 1.22's, and the 1.22 calls are where 1.22 put them, because 1.23's were appended
/// after them.
#[test]
fn frozen_abi_1_22_module_still_loads() {
    let mut world = World::new();
    world.insert_resource(ackee_scene::DebugLines::default());
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_22())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_22");
    let ty = "probe_abi_1_22.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("height"), Some(PropertyValue::F32(5.0)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("table_holds_1_22"), Some(PropertyValue::Bool(true)));
    // `input_key_label(W)` answered from where 1.22 put it (a US layout's "W"), and every tick's
    // `debug_line` reached the frame's lines.
    assert_eq!(get("label_length"), Some(PropertyValue::I32(1)));
    assert_eq!(get("lines"), Some(PropertyValue::I32(3)));
    let lines = &world.resource::<ackee_scene::DebugLines>().unwrap().lines;
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[2].from, [0.0, 5.0, 0.0]);
    assert_eq!(lines[2].color, [1.0, 0.5, 0.0, 1.0]);
    assert_eq!(translation(&world, entity).y, 5.0);
    host.unload_all(&mut world);
}

/// A module built against ABI 1.23 — the last minor before Phase 35's — loads and runs under
/// this host unchanged: its description is read as 1.23's, the table it is handed is at least as
/// long as 1.23's, and the 1.23 calls are where 1.23 put them, because 1.24's were appended
/// after them.
#[test]
fn frozen_abi_1_23_module_still_loads() {
    let mut world = World::new();
    let mut time = ackee_core::Time::default();
    assert!(time.set_scale(0.25));
    time.set_paused(true);
    world.insert_resource(time);
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_23())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_23");
    let ty = "probe_abi_1_23.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("height"), Some(PropertyValue::F32(5.0)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("table_holds_1_23"), Some(PropertyValue::Bool(true)));
    // `time_paused`, `time_scale` and `asset_state` answered from where 1.23 put them.
    assert_eq!(get("paused"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("scale"), Some(PropertyValue::F32(0.25)));
    assert_eq!(
        get("state"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_ASSET_NONE as i32
        ))
    );
    assert_eq!(translation(&world, entity).y, 5.0);
    host.unload_all(&mut world);
}

/// A module built against ABI 1.25 (Phase 37f's bindings and component calls) loads on a
/// newer host and finds `component_has` where 1.25 put it (Phase 39e).
/// A module built against ABI 1.24 (Phase 35's foot features) loads on a newer host and finds
/// `foot_features_set` and `foot_state` where 1.24 put them (Phase 37f, which took 1.25).
#[test]
fn frozen_abi_1_24_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_24())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_24");
    let ty = "probe_abi_1_24.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("height"), Some(PropertyValue::F32(5.0)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("table_holds_1_24"), Some(PropertyValue::Bool(true)));
    // No rig on the entity: both calls fail, from where 1.24 put them, and write nothing.
    assert_eq!(get("features_refused"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("state_refused"), Some(PropertyValue::Bool(true)));
    host.unload_all(&mut world);
}

#[test]
fn frozen_abi_1_25_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_25())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_25");
    let ty = "probe_abi_1_25.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("height"), Some(PropertyValue::F32(5.0)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("table_holds_1_25"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("has_itself"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("has_nothing"), Some(PropertyValue::Bool(false)));
    host.unload_all(&mut world);
}

#[test]
fn fixed_ticks_and_hierarchy() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_rig(&mut host, &mut world, "probe_rust.Rig");
    host.unload_all(&mut world);
}

#[test]
fn physics_forces_queries_and_joints() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_thruster(&mut host, &mut world, "probe_rust.Thruster");
    host.unload_all(&mut world);
}

#[test]
fn ragdoll_control() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_puppet(&mut host, &mut world, "probe_rust.Puppet");
    host.unload_all(&mut world);
}

#[test]
fn networking_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_net(&mut host, &mut world, "probe_rust.Netter");
    host.unload_all(&mut world);
}

#[test]
fn terrain_queries_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_terrain(&mut host, &mut world, "probe_rust.Surveyor");
    host.unload_all(&mut world);
}

/// ABI 1.14: a real character driven from Rust gameplay code. The C++ half of this is
/// `cpp_characters_from_gameplay_code`, and both go through `common::check_character`, so the
/// two languages are held to exactly the same numbers.
#[test]
fn characters_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_character(&mut host, &mut world, "probe_rust.Actor");
    host.unload_all(&mut world);
}

/// ABI 1.24: foot locking, toe roll and stride warping switched per foot from Rust gameplay code,
/// and what a foot is doing read back. The C++ half is `cpp_feet_from_gameplay_code`, which
/// compares its run with this one.
#[test]
fn feet_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_feet(&mut host, &mut world, "probe_rust.Strider");
    host.unload_all(&mut world);
}

/// ABI 1.15: the weather, the clock, the sun, this step's events and looping sounds, from Rust
/// gameplay code. The C++ half is `cpp_weather_from_gameplay_code`, and both go through
/// `common::check_weather`, so the two languages are held to exactly the same numbers.
#[test]
fn weather_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_weather(&mut host, &mut world, "probe_rust.Weatherman");
    host.unload_all(&mut world);
}

/// ABI 1.17: gamepads from Rust gameplay code. The C++ half is `cpp_pads_from_gameplay_code`,
/// and both go through `common::check_pads`.
#[test]
fn pads_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_pads(&mut host, &mut world, "probe_rust.Gamer");
    host.unload_all(&mut world);
}

/// ABI 1.22: positional sounds, fonts and wrapped text, the clip, typed text, key labels, debug
/// lines and the SDK's easing from Rust gameplay code. The C++ half is
/// `cpp_front_of_house_from_gameplay_code`, which compares its run with this one.
#[test]
fn front_of_house_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_front_of_house(&mut host, &mut world, "probe_rust.Concierge");
    host.unload_all(&mut world);
}

/// ABI 1.23: the pause, the time scale, the real frame time and preloading from Rust gameplay
/// code. The C++ half is `cpp_timekeeping_from_gameplay_code`, which compares its run with this
/// one.
/// ABI 1.53: a navigation link's ends and the wall clock from gameplay code, against a real
/// navigation and a set clock.
#[test]
fn link_ends_and_the_clock_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_chronicler(&mut host, &mut world, "probe_rust.Chronicler");
    host.unload_all(&mut world);
}

/// ABI 1.54 from gameplay code: the fingers and a tap in UI units, a phone's safe area,
/// orientation, sensors, haptics, permissions and lifecycle (Phase 100A20).
#[test]
fn touch_and_the_phone_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_handheld(&mut host, &mut world, "probe_rust.Handheld");
    common::check_shopper(&mut host, &mut world, "probe_rust.Shopper");
    host.unload_all(&mut world);
}

/// ABI 1.55 from gameplay code: a scope's lens, refused in a headless world (nothing draws it)
/// and shown, switched and taken away where a Full-tier renderer draws it (ADR 0154).
#[test]
fn a_scope_view_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_scoper(&mut host, &mut world, "probe_rust.Scoper", false);
    if common::scope_world(&mut world) {
        common::check_scoper(&mut host, &mut world, "probe_rust.Scoper", true);
    }
    host.unload_all(&mut world);
}

/// ABI 1.57 from gameplay code: a thermal sight, refused in a headless world and drawn where a
/// Full-tier renderer is (ADR 0159).
#[test]
fn a_thermal_view_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_gunner(&mut host, &mut world, "probe_rust.Gunner", false);
    if common::scope_world(&mut world) {
        common::check_gunner(&mut host, &mut world, "probe_rust.Gunner", true);
    }
    host.unload_all(&mut world);
}

/// ABI 1.58 from gameplay code: filled triangles on the screen's canvas (ADR 0160).
#[test]
fn triangles_in_the_ui_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_sketcher(&mut host, &mut world, "probe_rust.Sketcher");
    host.unload_all(&mut world);
}

/// ABI 1.57 from gameplay code: joining a server, hosting and leaving (ADR 0158).
#[test]
fn joining_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_caller(&mut host, &mut world, "probe_rust.Caller");
    host.unload_all(&mut world);
}

/// ABI 1.57 from gameplay code: a painted tree told from the ground and felled (ADR 0156).
#[test]
fn painted_trees_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_woodsman(&mut host, &mut world, "probe_rust.Woodsman");
    host.unload_all(&mut world);
}

#[test]
fn timekeeping_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_timekeeper(&mut host, &mut world, "probe_rust.Timekeeper");
    host.unload_all(&mut world);
}

/// ABI 1.21: consent from Rust gameplay code. The C++ half is
/// `cpp_consent_from_gameplay_code`, and both go through `common::check_consent`.
#[test]
fn consent_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_consent(&mut host, &mut world, "probe_rust.Steward");
    host.unload_all(&mut world);
}

/// ABI 1.20: the window's mode and the monitors from Rust gameplay code. The C++ half is
/// `cpp_display_modes_from_gameplay_code`, and both go through `common::check_display`.
#[test]
fn display_modes_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_display(&mut host, &mut world, "probe_rust.Screener");
    host.unload_all(&mut world);
}

/// ABI 1.19: reverb on a bus from Rust gameplay code. The C++ half is
/// `cpp_bus_reverb_from_gameplay_code`, and both go through `common::check_reverb`.
#[test]
fn bus_reverb_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_reverb(&mut host, &mut world, "probe_rust.Mixer");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.27 (Phase 40's calls) loads on a newer host and finds
/// `audio_bus_find` where 1.27 put it (Phase 42e).
#[test]
fn frozen_abi_1_27_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_27())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_27");
    let ty = "probe_abi_1_27.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_27"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("has_itself"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("music_bus"),
        Some(PropertyValue::I32(3)),
        "the music bus by name"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.29 (Phase 43's calls) loads on a newer host and finds
/// `scene_change_progress` where 1.29 put it (Phase 44e).
#[test]
fn frozen_abi_1_29_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_29())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_29");
    assert!(info.tests.is_empty(), "a 1.29 module has no test table");
    let ty = "probe_abi_1_29.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_29"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("no_change"),
        Some(PropertyValue::F32(-1.0)),
        "no scene change in progress"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.30 (Phase 44's calls) loads on a newer host and finds
/// `achievement_unlocked` and `overlay_active` where 1.30 put them (Phase 45e).
#[test]
fn frozen_abi_1_30_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_30())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_30");
    assert!(info.tests.is_empty(), "the frozen probe lists no tests");
    let ty = "probe_abi_1_30.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_30"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("no_change"), Some(PropertyValue::F32(-1.0)));
    assert_eq!(
        get("unlocked_nothing"),
        Some(PropertyValue::Bool(false)),
        "nothing is unlocked"
    );
    assert_eq!(
        get("overlay"),
        Some(PropertyValue::Bool(false)),
        "no overlay"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.31 (Phase 45's calls) loads on a newer host and finds
/// `blackboard_is_set` and `behaviour_running` where 1.31 put them (Phase 46b).
#[test]
fn frozen_abi_1_31_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_31())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_31");
    let ty = "probe_abi_1_31.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_31"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("overlay"), Some(PropertyValue::Bool(false)));
    assert_eq!(
        get("key_set"),
        Some(PropertyValue::Bool(false)),
        "no blackboard"
    );
    assert_eq!(get("thinking"), Some(PropertyValue::Bool(false)), "no tree");
    host.unload_all(&mut world);
}

/// ABI 1.31: blackboards, behaviour trees, perception and queries from Rust gameplay code,
/// against `common::FakeAgents`. The C++ half is `cpp_agents_from_gameplay_code`; both go
/// through `common::check_agents`.
#[test]
fn agents_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_agents(&mut host, &mut world, "probe_rust.Agent");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.32 (Phase 46's calls) loads on a newer host and finds
/// `vehicle_state` where 1.32 put it (Phase 50h).
#[test]
fn frozen_abi_1_32_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_32())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_32");
    let ty = "probe_abi_1_32.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_32"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("thinking"), Some(PropertyValue::Bool(false)), "no tree");
    assert_eq!(
        get("vehicle_found"),
        Some(PropertyValue::Bool(false)),
        "not a vehicle"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.33 (Phase 50's sky) loads on a newer host and finds
/// `sky_set` where 1.33 put it (Phase 51i).
#[test]
fn frozen_abi_1_33_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_33())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_33");
    let ty = "probe_abi_1_33.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_33"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("vehicle_found"),
        Some(PropertyValue::Bool(false)),
        "not a vehicle"
    );
    assert_eq!(get("sky_taken"), Some(PropertyValue::Bool(true)));
    host.unload_all(&mut world);
}

/// ABI 1.38: a floating origin from Rust gameplay code. The C++ half is
/// `cpp_world_origin_from_gameplay_code`; both go through `common::check_world_origin`.
#[test]
fn world_origin_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_world_origin(&mut host, &mut world, "probe_rust.Wayfarer");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.37 (Phase 54's gameplay frameworks) loads on a newer host and
/// finds `tag_has` where 1.37 put it (Phase 55c).
#[test]
fn frozen_abi_1_37_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_37())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_37");
    let ty = "probe_abi_1_37.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_37"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("season_found"),
        Some(PropertyValue::Bool(false)),
        "no weather"
    );
    assert_eq!(get("tagged"), Some(PropertyValue::Bool(false)), "no tags");
    host.unload_all(&mut world);
}

/// ABI 1.37: gameplay frameworks from Rust gameplay code. The C++ half is
/// `cpp_frameworks_from_gameplay_code`; both go through `common::check_frameworks`.
#[test]
fn frameworks_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_frameworks(&mut host, &mut world, "probe_rust.Ruler");
    host.unload_all(&mut world);
}

/// ABI 1.36: the weather over the world from Rust gameplay code. The C++ half is
/// `cpp_weather_map_from_gameplay_code`; both go through `common::check_weather_map`.
#[test]
fn weather_map_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_weather_map(&mut host, &mut world, "probe_rust.Forecaster");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.36 (Phase 53's weather map) loads on a newer host and finds
/// `season_get` where 1.36 put it (Phase 54f).
#[test]
fn frozen_abi_1_36_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_36())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_36");
    let ty = "probe_abi_1_36.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_36"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("wet"), Some(PropertyValue::Bool(false)), "no water");
    assert_eq!(
        get("season_found"),
        Some(PropertyValue::Bool(false)),
        "no weather"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.35 (Phase 52's water) loads on a newer host and finds
/// `in_water` where 1.35 put it (Phase 53i).
#[test]
fn frozen_abi_1_35_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_35())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_35");
    let ty = "probe_abi_1_35.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_35"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("ferns"), Some(PropertyValue::I32(0)), "no terrain");
    assert_eq!(get("wet"), Some(PropertyValue::Bool(false)), "no water");
    host.unload_all(&mut world);
}

/// ABI 1.35: water from Rust gameplay code. The C++ half is `cpp_water_from_gameplay_code`;
/// both go through `common::check_water`.
#[test]
fn water_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_water(&mut host, &mut world, "probe_rust.Diver");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.34 (Phase 51's terrain queries) loads on a newer host and
/// finds `terrain_scatter_near` where 1.34 put it (Phase 52i).
#[test]
fn frozen_abi_1_34_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_34())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_34");
    let ty = "probe_abi_1_34.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_34"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("sky_taken"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("ferns"), Some(PropertyValue::I32(0)), "no terrain");
    host.unload_all(&mut world);
}

/// ABI 1.34: procedural terrain from Rust gameplay code. The C++ half is
/// `cpp_terrain_gen_from_gameplay_code`; both go through `common::check_terrain_gen`.
#[test]
fn terrain_gen_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_terrain_gen(&mut host, &mut world, "probe_rust.Forager");
    host.unload_all(&mut world);
}

/// ABI 1.33: the sky from Rust gameplay code. The C++ half is `cpp_sky_from_gameplay_code`;
/// both go through `common::check_sky`.
#[test]
fn sky_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_sky(&mut host, &mut world, "probe_rust.Skywatcher");
    host.unload_all(&mut world);
}

/// ABI 1.32: vehicles from Rust gameplay code. The C++ half is
/// `cpp_vehicles_from_gameplay_code`; both go through `common::check_vehicles`.
#[test]
fn vehicles_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_vehicles(&mut host, &mut world, "probe_rust.Mechanic");
    host.unload_all(&mut world);
}

/// ABI 1.30: platform services from Rust gameplay code. The C++ half is
/// `cpp_storefront_from_gameplay_code`; both go through `common::check_storefront`.
#[test]
fn storefront_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_storefront(&mut host, &mut world, "probe_rust.Storefront");
    host.unload_all(&mut world);
}

/// ABI 1.50: DLC from Rust gameplay code. The C++ half is `cpp_dlc_from_gameplay_code`; both
/// go through `common::check_dlc`.
#[test]
fn dlc_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_dlc(&mut host, &mut world, "probe_rust.Stall");
    host.unload_all(&mut world);
}

/// ABI 1.30: a module lists its tests, each run by one of its components.
#[test]
fn a_module_lists_its_tests() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host.load_module(&mut world, &path).unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    let tests: Vec<(&str, &str, &str, u32)> = info
        .tests
        .iter()
        .map(|t| {
            (
                t.name.as_str(),
                t.component.as_str(),
                t.scene.as_str(),
                t.frames,
            )
        })
        .collect();
    assert_eq!(
        tests,
        [
            ("fails_on_frame", "probe_rust.FailsOnFrame", "level.ron", 30),
            (
                "owns_the_faked_dlc",
                "probe_rust.OwnsTheFakedDlc",
                "level.ron",
                5
            ),
            (
                "passes_quietly",
                "probe_rust.PassesQuietly",
                "level.ron",
                10
            ),
            ("saves_first", "probe_rust.SavesFirst", "level.ron", 20),
            ("saves_second", "probe_rust.SavesSecond", "level.ron", 20),
        ]
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.28 (Phase 42's calls) loads on a newer host and finds
/// `sequence_time` where 1.28 put it (Phase 43e).
#[test]
fn frozen_abi_1_28_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_28())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_28");
    let ty = "probe_abi_1_28.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_28"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("has_itself"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("music_bus"), Some(PropertyValue::I32(3)));
    assert_eq!(
        get("no_sequence"),
        Some(PropertyValue::F32(-1.0)),
        "a sequence that never played"
    );
    host.unload_all(&mut world);
}

/// ABI 1.29: additive scenes and scene changes from Rust gameplay code. The C++ half is
/// `cpp_streaming_from_gameplay_code`; both go through `common::check_streaming`.
#[test]
fn streaming_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_streaming(&mut host, &mut world, "probe_rust.Streamer");
    host.unload_all(&mut world);
}

/// ABI 1.28: sequences, property clips and montages from Rust gameplay code. The C++ half is
/// `cpp_action_from_gameplay_code`; both go through `common::check_action`.
#[test]
fn action_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_action(&mut host, &mut world, "probe_rust.Director");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.26 (Phase 39's calls) loads on a newer host and finds
/// `audio_bus_volume_get` where 1.26 put it (Phase 40g).
#[test]
fn frozen_abi_1_26_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_26())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_26");
    let ty = "probe_abi_1_26.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_26"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("has_itself"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("music_volume"),
        Some(PropertyValue::F32(1.0)),
        "a bus never set is at 1"
    );
    host.unload_all(&mut world);
}

/// ABI 1.27: the mix, sound containers and music from Rust gameplay code. The C++ half is
/// `cpp_heard_from_gameplay_code`; both go through `common::check_heard`.
#[test]
fn heard_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_heard(&mut host, &mut world, "probe_rust.Heard");
    host.unload_all(&mut world);
}

/// ABI 1.26: bus volumes, overlap queries and a crouch from Rust gameplay code. The C++ half
/// is `cpp_shipshape_from_gameplay_code`; both go through `common::check_shipshape`.
#[test]
fn shipshape_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_shipshape(&mut host, &mut world, "probe_rust.Shipper");
    host.unload_all(&mut world);
}

/// ABI 1.18: navigation from Rust gameplay code. The C++ half is
/// `cpp_navigation_from_gameplay_code`, and both go through `common::check_navigation`.
#[test]
fn navigation_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_navigation(&mut host, &mut world, "probe_rust.Navigator");
    host.unload_all(&mut world);
}

#[test]
fn properties_can_be_set_and_are_type_checked() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, PROBE).unwrap();

    host.set_property(&mut world, entity, PROBE, "speed", PropertyValue::F32(4.0))
        .unwrap();
    host.set_property(
        &mut world,
        entity,
        PROBE,
        "offset",
        PropertyValue::Vec3([1.0, 2.0, 3.0]),
    )
    .unwrap();
    assert_eq!(
        host.get_property(&world, entity, PROBE, "offset"),
        Some(PropertyValue::Vec3([1.0, 2.0, 3.0]))
    );
    assert!(matches!(
        host.set_property(&mut world, entity, PROBE, "speed", PropertyValue::I32(4)),
        Err(ScriptError::PropertyValue { .. })
    ));
    assert!(matches!(
        host.set_property(&mut world, entity, PROBE, "nope", PropertyValue::I32(4)),
        Err(ScriptError::UnknownProperty { .. })
    ));
    assert!(matches!(
        host.add_script(&mut world, entity, "probe_rust.Nope"),
        Err(ScriptError::UnknownType(_))
    ));

    host.update(&mut world, 0.25);
    assert!((translation(&world, entity).y - 1.0).abs() < 1e-5);
}

#[test]
fn panics_are_contained_per_instance() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();

    let good = world.spawn_bundle(Transform::default());
    let bad = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, good, PROBE).unwrap();
    host.add_script(&mut world, bad, PROBE).unwrap();
    host.set_property(
        &mut world,
        bad,
        PROBE,
        "panic_on_tick",
        PropertyValue::Bool(true),
    )
    .unwrap();

    host.update(&mut world, 1.0);
    host.update(&mut world, 1.0);

    assert_eq!(
        host.get_property(&world, good, PROBE, "ticks"),
        Some(PropertyValue::I32(2))
    );
    assert_eq!(
        host.get_property(&world, bad, PROBE, "ticks"),
        Some(PropertyValue::I32(2)),
        "still ticked"
    );
    assert!((translation(&world, good).y - 2.0).abs() < 1e-5);
    assert_eq!(
        translation(&world, bad).y,
        0.0,
        "panicking tick did not finish"
    );
    host.unload_all(&mut world);
}

#[test]
fn despawn_requested_by_script_is_deferred_to_end_of_update() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();

    let entity = world.spawn();
    host.add_script(&mut world, entity, "probe_rust.Despawner")
        .unwrap();
    host.update(&mut world, 0.1);
    assert!(world.is_alive(entity));
    host.update(&mut world, 0.1);
    assert!(!world.is_alive(entity), "despawned after the second tick");
    host.unload_all(&mut world);
}

#[test]
fn hot_reload_swaps_code_and_preserves_properties() {
    let dir = common::scratch_dir("hot_reload");
    let module = dir.join(common::library_file_name("probe_rust"));
    common::copy(&common::probe_rust("a"), &module);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host.load_module(&mut world, &module).unwrap();
    let probe = world.spawn_bundle(Transform::default());
    let despawner = world.spawn();
    host.add_script(&mut world, probe, PROBE).unwrap();
    host.add_script(&mut world, despawner, "probe_rust.Despawner")
        .unwrap();
    host.set_property(
        &mut world,
        despawner,
        "probe_rust.Despawner",
        "after_ticks",
        PropertyValue::I32(100),
    )
    .unwrap();
    host.set_property(&mut world, probe, PROBE, "speed", PropertyValue::F32(5.0))
        .unwrap();
    // A second probe keeps the default speed (1.0), so it should pick up variant b's new default.
    let defaulted = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, defaulted, PROBE).unwrap();
    host.update(&mut world, 0.1);
    host.update(&mut world, 0.1);
    assert_eq!(
        host.get_property(&world, probe, PROBE, "variant_b"),
        Some(PropertyValue::Bool(false))
    );

    // What `Patient` declares it requires (ABI 1.49): its medic, and a shield no bridge knows.
    let patient = |host: &ScriptHost| {
        host.declared_requirements()
            .into_iter()
            .filter(|(component, ..)| component == "probe_rust.Patient")
            .map(|(_, required, met)| (required, met))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        patient(&host),
        [("Medic".to_owned(), true), ("Shield".to_owned(), false)]
    );

    // Replace the library on disk, as a rebuild would, while the old copy is loaded.
    common::copy(&common::probe_rust("b"), &module);
    let report = host.reload_module(&mut world, id).unwrap();
    assert_eq!(
        patient(&host),
        [("Medic".to_owned(), true)],
        "variant b's declarations, read again"
    );

    assert_eq!(report.module, "probe_rust");
    assert_eq!(
        report.instances_migrated, 2,
        "both probes migrate; the Despawner instance is removed"
    );
    assert_eq!(report.types_removed, ["probe_rust.Despawner"]);
    assert_eq!(report.types_added, ["probe_rust.Added"]);
    assert_eq!(
        host.type_names(),
        [
            "probe_rust.Actor",
            "probe_rust.Added",
            "probe_rust.Agent",
            "probe_rust.AlarmReader",
            "probe_rust.Bolt",
            "probe_rust.Broadcaster",
            "probe_rust.Caller",
            "probe_rust.Cartographer",
            "probe_rust.Choreographer",
            "probe_rust.Chronicler",
            "probe_rust.Cinematographer",
            "probe_rust.Concierge",
            "probe_rust.Couch",
            "probe_rust.Crowded",
            "probe_rust.Crowder",
            "probe_rust.Designer",
            "probe_rust.Director",
            "probe_rust.Diver",
            "probe_rust.Driver",
            "probe_rust.FailsOnFrame",
            "probe_rust.Flipbook",
            "probe_rust.FollowUp",
            "probe_rust.Forager",
            "probe_rust.Forecaster",
            "probe_rust.Gamer",
            "probe_rust.Groundskeeper",
            "probe_rust.Gunner",
            "probe_rust.Handheld",
            "probe_rust.Heard",
            "probe_rust.Inventory",
            "probe_rust.Layouts",
            "probe_rust.Lifeline",
            "probe_rust.Listener",
            "probe_rust.Mechanic",
            "probe_rust.Medic",
            "probe_rust.Menus",
            "probe_rust.MixDesk",
            "probe_rust.Mixer",
            "probe_rust.Mover",
            "probe_rust.Navigator",
            "probe_rust.Netter",
            "probe_rust.Notifier",
            "probe_rust.Observer",
            "probe_rust.Operator",
            "probe_rust.OwnsTheFakedDlc",
            "probe_rust.Pacer",
            "probe_rust.Painter",
            "probe_rust.Parallel",
            "probe_rust.PassesQuietly",
            "probe_rust.Patient",
            "probe_rust.Placard",
            "probe_rust.Plateau",
            "probe_rust.Probe",
            "probe_rust.Puppet",
            "probe_rust.Quartermaster",
            "probe_rust.Rambler",
            "probe_rust.Ranker",
            "probe_rust.Reacher",
            "probe_rust.Referee",
            "probe_rust.Rig",
            "probe_rust.Rubble",
            "probe_rust.Ruler",
            "probe_rust.SavesFirst",
            "probe_rust.SavesSecond",
            "probe_rust.Scoper",
            "probe_rust.Screener",
            "probe_rust.Scribe",
            "probe_rust.Shipper",
            "probe_rust.Shopper",
            "probe_rust.Sketcher",
            "probe_rust.Skywatcher",
            "probe_rust.Sparker",
            "probe_rust.Stall",
            "probe_rust.Steward",
            "probe_rust.Storefront",
            "probe_rust.Streamer",
            "probe_rust.Strider",
            "probe_rust.Surveyor",
            "probe_rust.Synthesist",
            "probe_rust.Thruster",
            "probe_rust.Timekeeper",
            "probe_rust.Typist",
            "probe_rust.Wader",
            "probe_rust.Waiter",
            "probe_rust.Wayfarer",
            "probe_rust.Weatherman",
            "probe_rust.Woodsman"
        ]
    );
    assert!(
        world.is_alive(despawner),
        "entity survives; only the removed component is gone"
    );

    // Changed state survived (speed is 5, not variant b's default of 2); ticks carried over.
    assert_eq!(
        host.get_property(&world, probe, PROBE, "speed"),
        Some(PropertyValue::F32(5.0))
    );
    // A property still at the old default picks up the new default.
    assert_eq!(
        host.get_property(&world, defaulted, PROBE, "speed"),
        Some(PropertyValue::F32(2.0))
    );
    assert_eq!(
        host.get_property(&world, probe, PROBE, "ticks"),
        Some(PropertyValue::I32(2))
    );
    let x_before = translation(&world, probe).x;
    let y_before = translation(&world, probe).y;

    host.update(&mut world, 0.1);
    assert_eq!(
        host.get_property(&world, probe, PROBE, "variant_b"),
        Some(PropertyValue::Bool(true)),
        "new code runs"
    );
    assert_eq!(
        host.get_property(&world, probe, PROBE, "ticks"),
        Some(PropertyValue::I32(3))
    );
    assert_eq!(
        translation(&world, probe).x,
        x_before,
        "on_begin_play is not repeated after reload"
    );
    assert!(
        (translation(&world, probe).y - y_before - 5.0).abs() < 1e-4,
        "variant b moves 10x faster"
    );

    host.unload_all(&mut world);
}

#[test]
fn poll_detects_changed_files_and_survives_broken_builds() {
    let dir = common::scratch_dir("poll");
    let module = dir.join(common::library_file_name("probe_rust"));
    common::copy(&common::probe_rust("a"), &module);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.reload_settle_time = Duration::ZERO;
    host.load_module(&mut world, &module).unwrap();
    let probe = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, probe, PROBE).unwrap();
    assert!(
        host.poll_hot_reload(&mut world).is_empty(),
        "unchanged file"
    );

    // A broken "build": garbage bytes. The reload fails and the old code keeps running.
    std::fs::write(&module, b"not a library").unwrap();
    let _ = host.poll_hot_reload(&mut world); // first sighting starts the debounce
    let results = host.poll_hot_reload(&mut world);
    assert_eq!(results.len(), 1);
    assert!(results[0].is_err(), "loading garbage fails");
    host.update(&mut world, 0.1);
    assert_eq!(
        host.get_property(&world, probe, PROBE, "ticks"),
        Some(PropertyValue::I32(1))
    );

    // A good build is picked up.
    common::copy(&common::probe_rust("b"), &module);
    let _ = host.poll_hot_reload(&mut world);
    let results = host.poll_hot_reload(&mut world);
    assert!(
        matches!(results.as_slice(), [Ok(report)] if report.instances_migrated == 1),
        "{results:?}"
    );
    host.update(&mut world, 0.1);
    assert_eq!(
        host.get_property(&world, probe, PROBE, "variant_b"),
        Some(PropertyValue::Bool(true))
    );
    host.unload_all(&mut world);
}

#[test]
fn loading_errors_are_reported() {
    let dir = common::scratch_dir("errors");
    let mut world = World::new();
    let mut host = ScriptHost::new();

    let missing = dir.join("missing.dll");
    assert!(matches!(
        host.load_module(&mut world, &missing),
        Err(ScriptError::ModuleNotFound(_))
    ));

    let garbage = dir.join(common::library_file_name("garbage"));
    std::fs::write(&garbage, b"definitely not a shared library").unwrap();
    assert!(matches!(
        host.load_module(&mut world, &garbage),
        Err(ScriptError::LoadFailed { .. })
    ));

    let path = common::probe_rust("a");
    host.load_module(&mut world, &path).unwrap();
    assert!(matches!(
        host.load_module(&mut world, &path),
        Err(ScriptError::AlreadyLoaded { .. })
    ));

    let copy = dir.join(common::library_file_name("probe_copy"));
    common::copy(&path, &copy);
    assert!(matches!(
        host.load_module(&mut world, &copy),
        Err(ScriptError::DuplicateModuleName { .. })
    ));
    host.unload_all(&mut world);
}

const PARALLEL: &str = "probe_rust.Parallel";

/// Phase 15i: a type flagged `ACKEE_COMPONENT_PARALLEL` ticks its entities across the pool and
/// must produce exactly what the serial path would have, on any thread count.
///
/// The pool's size is fixed for the life of a process, so the two runs are separate processes:
/// this re-runs its own test binary with `ACKEE_THREADS` set and compares what it printed.
#[test]
fn a_parallel_component_reports_the_same_on_any_thread_count() {
    if std::env::var("ACKEE_PARALLEL_CHILD").is_ok() {
        let path = common::probe_rust("a");
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, &path).unwrap();

        let entities: Vec<_> = (0..200)
            .map(|i| {
                let entity = world.spawn_bundle(Transform::from_xyz(0.0, i as f32, 0.0));
                host.add_script(&mut world, entity, PARALLEL).unwrap();
                entity
            })
            .collect();

        // The first update begins play (serially); the ticks after it run in chunks.
        for _ in 0..5 {
            host.update(&mut world, 0.016);
            host.fixed_update(&mut world, 0.016);
        }

        let mut report = String::new();
        for (i, &entity) in entities.iter().enumerate() {
            let get = |name: &str| host.get_property(&world, entity, PARALLEL, name);
            report.push_str(&format!(
                "{i}:{:?}/{:?}/{:?}/{:?} ",
                get("ticks"),
                get("fixed_ticks"),
                get("own_y"),
                get("refused"),
            ));
        }
        println!("REPORT {report}");
        return;
    }

    let exe = std::env::current_exe().expect("the test binary's path");
    let report_with = |threads: &str| -> String {
        let output = std::process::Command::new(&exe)
            .args([
                "a_parallel_component_reports_the_same_on_any_thread_count",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_PARALLEL_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("running this test binary again");
        assert!(
            output.status.success(),
            "the {threads}-thread run failed:
{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("REPORT ").map(str::to_owned))
            .unwrap_or_else(|| panic!("the {threads}-thread run printed no report"))
    };

    let one = report_with("1");
    let many = report_with("8");
    assert_eq!(one, many, "the report depends on the thread count");
    // Every entity ticked the same number of times, read its own transform, and had the call
    // the parallel subset refuses returned as a default.
    assert!(one.contains("I32(5)"), "five ticks each: {one}");
    assert!(
        one.contains("Bool(true)"),
        "the refused spawn was reported: {one}"
    );
    assert!(
        one.contains("F32(7.0)"),
        "each read its own transform: {one}"
    );
}

/// ABI 1.39: 2D from Rust gameplay code. The C++ half is `cpp_two_d_from_gameplay_code`; both
/// go through `common::check_two_d`.
#[test]
fn two_d_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_two_d(&mut host, &mut world, "probe_rust.Plateau");
    host.unload_all(&mut world);
}

/// ABI 1.40: UI and accessibility from Rust gameplay code. The C++ half is
/// `cpp_ui_from_gameplay_code`; both go through `common::check_ui`.
#[test]
fn ui_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_ui(&mut host, &mut world, "probe_rust.Placard");
    host.unload_all(&mut world);
}

/// ABI 1.41: local players and the pads' extras from Rust gameplay code. The C++ half is
/// `cpp_players_from_gameplay_code`; both go through `common::check_players`.
#[test]
fn players_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_players(&mut host, &mut world, "probe_rust.Couch");
    host.unload_all(&mut world);
}

/// ABI 1.42: voice chat's controls and the connection's events from Rust gameplay code. The C++
/// half is `cpp_connection_from_gameplay_code`; both go through `common::check_connection`.
#[test]
fn connection_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_connection(&mut host, &mut world, "probe_rust.Lifeline");
    host.unload_all(&mut world);
}

/// ABI 1.43: destruction and soft bodies from Rust gameplay code. The C++ half is
/// `cpp_destruction_from_gameplay_code`; both go through `common::check_destruction`.
#[test]
fn destruction_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_destruction(&mut host, &mut world, "probe_rust.Rubble");
    host.unload_all(&mut world);
}

/// ABI 1.47: required components and observers from Rust gameplay code. The C++ half is
/// `cpp_reactivity_from_gameplay_code`; both go through `common::check_reactivity`.
#[test]
fn reactivity_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_reactivity(&mut host, &mut world, "probe_rust.Observer");
    common::check_requirements_end_with_modules(&mut host, &mut world);
}

/// ABI 1.49: every call the phases since 1.44 left for one, from Rust gameplay code. The C++
/// half is `cpp_follow_ups_from_gameplay_code`; both go through `common::check_follow_ups`.
#[test]
fn follow_ups_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_follow_ups(&mut host, &mut world, "probe_rust.FollowUp");
    host.unload_all(&mut world);
}

/// ABI 1.49 (Phase 66a): what a Rust module's components say they require, met at load,
/// pending until a later module loads, read again on that module's reload and ended with the
/// modules. The C++ half is `cpp_declared_requirements`.
#[test]
fn declared_requirements_from_a_rust_module() {
    common::check_declared_requirements(
        &common::probe_rust("a"),
        "probe_rust",
        ["Patient", "Medic", "Waiter"],
    );
}

/// A module built against ABI 1.50 (Phase 44f's DLC) loads on a newer host and finds
/// `dlc_owned` where 1.50 put it (ABI 1.51, ADR 0125).
#[test]
fn frozen_abi_1_50_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_50())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_50");
    assert!(host.declared_requirements().is_empty());
    let ty = "probe_abi_1_50.Keeper";
    // Its calls are answered as 1.50 answered them where an answer changed (the senses).
    assert_eq!(host.type_abi_minor(ty), Some(50));
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_50"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("particles"), Some(PropertyValue::I32(0)), "no emitter");
    assert_eq!(get("dlc"), Some(PropertyValue::Bool(false)), "no store");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.56 loads on a host with ABI 1.57 (painted trees that fall) and
/// runs unmodified: it reads only the table 1.56 laid out, and finds `scope_view_set`,
/// `web_release` and `net_client_steam_id` where 1.55 and 1.56 put them.
#[test]
fn frozen_abi_1_56_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_56())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_56");
    let ty = "probe_abi_1_56.Keeper";
    assert_eq!(host.type_abi_minor(ty), Some(56));
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_56"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("transform_handle"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("clock_simulated"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("safe_area_whole"),
        Some(PropertyValue::Bool(true)),
        "no phone, so no insets"
    );
    assert_eq!(
        get("purchase_text_length"),
        Some(PropertyValue::I32(0)),
        "no store has said anything"
    );
    assert_eq!(get("scope_off"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("web_quiet"), Some(PropertyValue::Bool(true)));
    host.unload_all(&mut world);
}

/// A module built against ABI 1.54 loads on a host with ABI 1.55 (a scope's lens) and runs
/// unmodified: it reads only the table 1.54 laid out, and finds `safe_area` and `purchase_text`
/// where 1.54 put them.
#[test]
fn frozen_abi_1_54_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_54())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_54");
    let ty = "probe_abi_1_54.Keeper";
    assert_eq!(host.type_abi_minor(ty), Some(54));
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_54"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("transform_handle"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("clock_simulated"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("safe_area_whole"),
        Some(PropertyValue::Bool(true)),
        "no phone, so no insets"
    );
    assert_eq!(
        get("purchase_text_length"),
        Some(PropertyValue::I32(0)),
        "no store has said anything"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.53 loads on a host with ABI 1.54 (touch and the phone as a
/// platform) and runs unmodified: it reads only the table 1.53 laid out, and finds `clock_now`
/// where 1.53 put it.
#[test]
fn frozen_abi_1_53_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_53())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_53");
    let ty = "probe_abi_1_53.Keeper";
    assert_eq!(host.type_abi_minor(ty), Some(53));
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_53"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("no_data"), Some(PropertyValue::I32(0)));
    assert_eq!(get("transform_handle"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("clock_simulated"),
        Some(PropertyValue::Bool(true)),
        "no frame loop, so no machine clock"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.52 loads on a host with ABI 1.53 (`pad_steam_input`, a
/// navigation link's ends and the wall clock) and runs unmodified: it reads only the table 1.52
/// laid out, and finds `data_handle` where 1.52 put it.
#[test]
fn frozen_abi_1_52_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_52())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_52");
    let ty = "probe_abi_1_52.Keeper";
    assert_eq!(host.type_abi_minor(ty), Some(52));
    assert!(host.data_type_names().is_empty() && host.systems().is_empty());
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_52"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("host_minor"),
        Some(PropertyValue::I32(
            ackee_script_api::ACKEE_API_VERSION_MINOR as i32
        ))
    );
    assert_eq!(get("dlc"), Some(PropertyValue::Bool(false)), "no store");
    assert_eq!(
        get("no_data"),
        Some(PropertyValue::I32(0)),
        "a data component nothing has"
    );
    assert_eq!(
        get("transform_handle"),
        Some(PropertyValue::Bool(true)),
        "the engine's own component"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.51 loads on a host with Phase 26's ABI 1.52 and runs unmodified:
/// its description ends before the 1.52 tables (it never set them), and it reads only the table
/// 1.51 laid out.
#[test]
fn frozen_abi_1_51_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_51())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_51");
    let ty = "probe_abi_1_51.Keeper";
    assert_eq!(host.type_abi_minor(ty), Some(51));
    assert!(host.data_type_names().is_empty() && host.systems().is_empty());
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_51"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("dlc"), Some(PropertyValue::Bool(false)), "no store");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.49 (the follow-ups of Phases 40a to 67c) loads on a newer host
/// and finds `particle_count` where 1.49 put it (ABI 1.50).
#[test]
fn frozen_abi_1_49_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_49())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_49");
    assert!(host.declared_requirements().is_empty());
    let ty = "probe_abi_1_49.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_49"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("agents"),
        Some(PropertyValue::I32(0)),
        "not a walking crowd"
    );
    assert_eq!(get("particles"), Some(PropertyValue::I32(0)), "no emitter");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.48 (Phase 67's crowd agents) loads on a newer host, finds
/// `crowd_agent_count` where 1.48 put it, and has no requirements read from the padding where
/// 1.49's are (ABI 1.49).
#[test]
fn frozen_abi_1_48_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_48())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_48");
    assert!(host.declared_requirements().is_empty());
    let ty = "probe_abi_1_48.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_48"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("triggered"), Some(PropertyValue::Bool(false)));
    assert_eq!(
        get("agents"),
        Some(PropertyValue::I32(0)),
        "not a walking crowd"
    );
    host.unload_all(&mut world);
}

/// ABI 1.48: a walking crowd's agents from Rust gameplay code. The C++ half is
/// `cpp_crowd_agents_from_gameplay_code`; both go through `common::check_crowd_agents`.
#[test]
fn crowd_agents_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_crowd_agents(&mut host, &mut world, "probe_rust.Crowder");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.47 (Phase 66's reactivity) loads on a newer host and finds
/// `event_trigger` where 1.47 put it (Phase 67).
#[test]
fn frozen_abi_1_47_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_47())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_47");
    let ty = "probe_abi_1_47.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_47"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("solved"), Some(PropertyValue::Bool(false)));
    assert_eq!(
        get("triggered"),
        Some(PropertyValue::Bool(false)),
        "an event with no name"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.46 (Phase 65's full-body IK) loads on a newer host and finds
/// `fbik_effector_error` where 1.46 put it (Phase 66).
#[test]
fn frozen_abi_1_46_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_46())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_46");
    let ty = "probe_abi_1_46.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_46"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("solved"),
        Some(PropertyValue::Bool(false)),
        "not a humanoid"
    );
    host.unload_all(&mut world);
}

/// ABI 1.46: full-body IK from Rust gameplay code. The C++ half is
/// `cpp_full_body_from_gameplay_code`; both go through `common::check_full_body`.
#[test]
fn full_body_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_full_body(&mut host, &mut world, "probe_rust.Reacher");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.45 (Phase 64's synths) loads on a newer host and finds
/// `synth_playing` where 1.45 put it (Phase 65).
#[test]
fn frozen_abi_1_45_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_45())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_45");
    let ty = "probe_abi_1_45.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_45"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("playing"),
        Some(PropertyValue::Bool(false)),
        "no synth here"
    );
    host.unload_all(&mut world);
}

/// ABI 1.45: synths from Rust gameplay code. The C++ half is
/// `cpp_synths_from_gameplay_code`; both go through `common::check_synth`.
#[test]
fn synths_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_synth(&mut host, &mut world, "probe_rust.Synthesist");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.44 (Phase 63's crowds and post effects) loads on a newer host
/// and finds `post_effect_enable` where 1.44 put it (Phase 64).
#[test]
fn frozen_abi_1_44_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_44())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_44");
    let ty = "probe_abi_1_44.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_44"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("enabled"),
        Some(PropertyValue::Bool(false)),
        "no post effect here"
    );
    host.unload_all(&mut world);
}

/// ABI 1.44: crowds and post effects from Rust gameplay code. The C++ half is
/// `cpp_render_extras_from_gameplay_code`; both go through `common::check_render_extras`.
#[test]
fn render_extras_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_render_extras(&mut host, &mut world, "probe_rust.Crowded");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.43 (Phase 62's destruction) loads on a newer host and finds
/// `soft_body_set_compliance` where 1.43 put it (Phase 63).
#[test]
fn frozen_abi_1_43_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_43())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_43");
    let ty = "probe_abi_1_43.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_43"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("softened"),
        Some(PropertyValue::Bool(false)),
        "no soft body here"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.42 (Phase 61's voice and connections) loads on a newer host and
/// finds `net_reconnecting` where 1.42 put it (Phase 62).
#[test]
fn frozen_abi_1_42_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_42())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_42");
    let ty = "probe_abi_1_42.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_42"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("players"), Some(PropertyValue::I32(0)));
    assert_eq!(
        get("reconnecting"),
        Some(PropertyValue::Bool(false)),
        "not networked"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.41 (Phase 60's local players) loads on a newer host and finds
/// `player_count` where 1.41 put it (Phase 61).
#[test]
fn frozen_abi_1_41_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_41())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_41");
    // Two local players have joined, so the count the module reads is the host's answer and
    // not the zero a missing call would leave.
    let (input, map) = (
        ackee_platform::Input::default(),
        ackee_platform::InputMap::default(),
    );
    let mut players = ackee_platform::LocalPlayers::default();
    for device in [
        ackee_platform::PlayerDevice::KeyboardMouse,
        ackee_platform::PlayerDevice::Pad(0),
    ] {
        players.add(device, &input, &map).unwrap();
    }
    world.insert_resource(input);
    world.insert_resource(map);
    world.insert_resource(players);
    let ty = "probe_abi_1_41.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_41"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("locale_length"), Some(PropertyValue::I32(2)));
    assert_eq!(
        get("players"),
        Some(PropertyValue::I32(2)),
        "the two who joined, through 1.41's player_count"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.40 (Phase 59's UI) loads on a newer host and finds
/// `locale_get` where 1.40 put it (Phase 60).
#[test]
fn frozen_abi_1_40_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_40())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_40");
    let ty = "probe_abi_1_40.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_40"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("moving_2d"),
        Some(PropertyValue::Bool(false)),
        "no 2D body"
    );
    assert_eq!(
        get("locale_length"),
        Some(PropertyValue::I32(2)),
        "`en` without string tables"
    );
    host.unload_all(&mut world);
}

/// The widget kit's scripted run from Rust (Phase 59f). The C++ half is
/// `cpp_widgets_run_the_same`; both go through `common::check_widgets`.
#[test]
fn widgets_run_a_script() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_widgets(&mut host, &mut world, "probe_rust.Menus");
    host.unload_all(&mut world);
}

/// A text field's editing in the widget kit (Phase 70d): a scripted session types, selects,
/// copies, pastes, undoes and composes through an IME, the same in Rust as in C++
/// (`cpp_typing_runs_the_same`); both go through `common::check_typing`.
#[test]
fn typing_runs_a_script() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_typing(&mut host, &mut world, "probe_rust.Typist");
    host.unload_all(&mut world);
}

/// A module built against ABI 1.39 (Phase 58's 2D) loads on a newer host and finds
/// `body2d_velocity` where 1.39 put it (Phase 59).
#[test]
fn frozen_abi_1_39_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_39())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_39");
    let ty = "probe_abi_1_39.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_39"), Some(PropertyValue::Bool(true)));
    assert_eq!(
        get("floating"),
        Some(PropertyValue::Bool(false)),
        "an origin that never moved"
    );
    assert_eq!(
        get("moving_2d"),
        Some(PropertyValue::Bool(false)),
        "no 2D body"
    );
    host.unload_all(&mut world);
}

/// A module built against ABI 1.38 (Phase 55's floating origin) loads on a newer host and
/// finds `world_origin_get` where 1.38 put it (Phase 58e).
#[test]
fn frozen_abi_1_38_module_still_loads() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::probe_abi_1_38())
        .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_abi_1_38");
    let ty = "probe_abi_1_38.Keeper";
    let entity = world.spawn_bundle(Transform::from_xyz(0.0, 2.0, 0.0));
    host.add_script(&mut world, entity, ty).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let get = |name| host.get_property(&world, entity, ty, name);
    assert_eq!(get("ticks"), Some(PropertyValue::I32(3)));
    assert_eq!(get("table_holds_1_38"), Some(PropertyValue::Bool(true)));
    assert_eq!(get("tagged"), Some(PropertyValue::Bool(false)), "no tags");
    assert_eq!(
        get("floating"),
        Some(PropertyValue::Bool(false)),
        "an origin that never moved"
    );
    host.unload_all(&mut world);
}

/// Phase 54c: a data table's `row_type` is checked against the struct a module reflects, the
/// first time it is read: `probe_rust.Stats` (health, level, title and a mood enum) against a
/// table whose columns are its fields and one whose columns are not.
#[test]
fn a_tables_row_type_is_checked_against_the_reflected_struct() {
    use ackee_gameplay::tables::ColumnType;
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    let fields = host
        .table_row_fields("probe_rust.Stats")
        .expect("reflected");
    assert_eq!(
        fields,
        [
            ("health".to_owned(), Some(ColumnType::Float)),
            ("level".to_owned(), Some(ColumnType::Int)),
            ("title".to_owned(), Some(ColumnType::Text)),
            ("mood".to_owned(), Some(ColumnType::Int)),
        ]
    );
    assert!(host.table_row_fields("probe_rust.Nothing").is_none());
    assert!(host.table_row_fields("elsewhere.Stats").is_none());

    let root = std::env::temp_dir().join(format!("ackee_row_types_{}", std::process::id()));
    std::fs::create_dir_all(root.join("tables")).unwrap();
    std::fs::write(
        root.join("tables/good.table.ron"),
        r#"(row_type: Some("probe_rust.Stats"),
            columns: [(name: "health", type: Float), (name: "level", type: Int),
                      (name: "title", type: Text), (name: "mood", type: Int)],
            rows: [("rookie", [Float(100.0), Int(1), Text("Rookie"), Int(0)])])"#,
    )
    .unwrap();
    std::fs::write(
        root.join("tables/bad.table.ron"),
        r#"(row_type: Some("probe_rust.Stats"),
            columns: [(name: "health", type: Int), (name: "level", type: Int), (name: "speed", type: Float)],
            rows: [("rookie", [Int(100), Int(1), Float(2.0)])])"#,
    )
    .unwrap();
    ackee_scene::gameplay::install(&mut world, &root);
    let check = |world: &mut World, table: &str| {
        let fields = |row_type: &str| host.table_row_fields(row_type);
        ackee_scene::gameplay::check_table_row_type(world, table, &fields)
    };
    assert_eq!(check(&mut world, "tables/good.table.ron"), Some(Ok(())));
    let error = check(&mut world, "tables/bad.table.ron")
        .expect("checked")
        .unwrap_err();
    for part in [
        "the column `health` is Int, and the field of `probe_rust.Stats` is Float",
        "the column `speed` is not a field",
        "the field `title` of `probe_rust.Stats` has no column",
        "the field `mood` of `probe_rust.Stats` has no column",
    ] {
        assert!(error.contains(part), "{part} in {error}");
    }
    // The table is still read by its columns.
    assert_eq!(
        ackee_scene::gameplay::table_cell(&mut world, "tables/bad.table.ron", "rookie", "speed"),
        Some(ackee_gameplay::tables::Cell::Float(2.0))
    );
    host.unload_all(&mut world);
}

/// UI layouts (Phase 82) from Rust: every layout at every resolution, UI scale and moment of
/// its animations laid out to the engine's bits, a scripted run of a layout's widgets and a
/// scripted stack of screens. The C++ half is `cpp_layouts_lay_out_the_same`.
#[test]
fn layouts_lay_out_the_same() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_layouts(&mut host, &mut world, "probe_rust.Layouts");
    host.unload_all(&mut world);
    let mut world = World::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_layout_draws(&mut host, &mut world, "probe_rust.Layouts");
    host.unload_all(&mut world);
    let mut world = World::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_screens(&mut host, &mut world, "probe_rust.Layouts");
    host.unload_all(&mut world);
}

// ----- ABI 1.51 ------------------------------------------------------------------------------

/// ABI 1.51: a 2D skeleton's events and a 2D light's shape from Rust gameplay code. The C++
/// half is `cpp_two_d_extras_from_gameplay_code`; both go through `common::check_two_d_extras`.
#[test]
fn two_d_extras_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_two_d_extras(&mut host, &mut world, "probe_rust.Flipbook");
    host.unload_all(&mut world);
}

/// ABI 1.51: deep snow, mud and the weather an entity feels from Rust gameplay code. The C++
/// half is `cpp_weather_surfaces_from_gameplay_code`; both go through
/// `common::check_weather_surfaces`.
#[test]
fn weather_surfaces_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_weather_surfaces(&mut host, &mut world, "probe_rust.Wader");
    host.unload_all(&mut world);
}

/// ABI 1.51: data layers and the streaming grid from Rust gameplay code. The C++ half is
/// `cpp_far_field_from_gameplay_code`; both go through `common::check_far_field`.
#[test]
fn far_field_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_far_field(&mut host, &mut world, "probe_rust.Cartographer");
    host.unload_all(&mut world);
}

/// ABI 1.51: material parameters on one entity from Rust gameplay code. The C++ half is
/// `cpp_entity_materials_from_gameplay_code`; both go through `common::check_entity_materials`.
#[test]
fn entity_materials_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_entity_materials(&mut host, &mut world, "probe_rust.Painter");
    host.unload_all(&mut world);
}

/// ABI 1.51: effects' data channels from Rust gameplay code. The C++ half is
/// `cpp_fx_channels_from_gameplay_code`; both go through `common::check_fx_channels`.
#[test]
fn fx_channels_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_fx_channels(&mut host, &mut world, "probe_rust.Sparker");
    host.unload_all(&mut world);
}

/// ABI 1.51: text from Rust gameplay code. The C++ half is `cpp_text_extras_from_gameplay_code`;
/// both go through `common::check_text_extras`.
#[test]
fn text_extras_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_text_extras(&mut host, &mut world, "probe_rust.Scribe");
    host.unload_all(&mut world);
}

/// ABI 1.51: leaderboard rows, lobby search and the refusal from Rust gameplay code, against
/// the recording store. The C++ half is `cpp_online_from_gameplay_code`; both go through
/// `common::check_online`.
#[test]
fn online_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_online(&mut host, &mut world, "probe_rust.Ranker");
    host.unload_all(&mut world);
}

/// ABI 1.51: console variables and commands from Rust gameplay code, through the engine's
/// console. The C++ half is `cpp_instruments_from_gameplay_code`; both go through
/// `common::check_instruments`.
#[test]
fn instruments_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_instruments(&mut host, &mut world, "probe_rust.Operator");
    host.unload_all(&mut world);
}

/// ABI 1.51: the server calls and the replication field flags from Rust gameplay code, on a
/// dedicated server, its client and a replay world over the loopback. The C++ half is
/// `cpp_servers_from_gameplay_code`; both go through `common::check_servers`.
#[test]
fn servers_from_gameplay_code() {
    let path = common::probe_rust("a");
    let load = |app: &mut ackee_engine::App| {
        app.load_module(&path).unwrap();
    };
    common::check_servers(
        "rust",
        &load,
        common::ServersProbe::one("probe_rust.Broadcaster"),
    );
}

/// ABI 1.51: the game rules from Rust gameplay code: a state graph, abilities (one predicted),
/// the camera director and a rig, the match and pawns, persistent values, a typed record and the
/// team and touch senses. The C++ half is `cpp_game_rules_from_gameplay_code`; both go through
/// `common::check_game_rules`.
#[test]
fn game_rules_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    assert_eq!(
        host.type_abi_minor("probe_rust.Referee"),
        Some(ackee_script_host::ffi::ACKEE_API_VERSION_MINOR)
    );
    common::check_game_rules(&mut host, &mut world, "probe_rust.Referee");
    host.unload_all(&mut world);
}

/// ABI 1.51: the mix desk from Rust gameplay code. The C++ half is
/// `cpp_mix_desk_from_gameplay_code`; both go through `common::check_mix_desk`.
#[test]
fn mix_desk_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_mix_desk(&mut host, &mut world, "probe_rust.MixDesk");
    host.unload_all(&mut world);
}

/// ABI 1.51: splines from Rust gameplay code. The C++ half is `cpp_splines_from_gameplay_code`;
/// both go through `common::check_splines`.
#[test]
fn splines_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_splines(&mut host, &mut world, "probe_rust.Rambler");
    host.unload_all(&mut world);
}

#[test]
fn animators_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_animators(&mut host, &mut world, "probe_rust.Choreographer");
    host.unload_all(&mut world);
}

#[test]
fn procedural_volumes_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_procedural(&mut host, &mut world, "probe_rust.Groundskeeper");
    host.unload_all(&mut world);
}

#[test]
fn a_prefab_spawned_with_values_has_them_when_it_begins_to_play() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_spawn_with(
        &mut host,
        &mut world,
        "probe_rust.Quartermaster",
        "probe_rust.Bolt",
    );
    host.unload_all(&mut world);
}

#[test]
fn cinematics_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_cinematics(&mut host, &mut world, "probe_rust.Cinematographer");
    host.unload_all(&mut world);
}

/// ABI 1.51: the UI designer from Rust gameplay code: a layout read from the assets and
/// reloaded, and the engine's own layouts and screens drawing what the Rust SDK's `Ui` and
/// `Screens` draw. The C++ half is `cpp_ui_designer_from_gameplay_code`; both go through
/// `common::check_ui_designer`.
#[test]
fn ui_designer_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_ui_designer(&mut host, &mut world, "probe_rust.Designer", "rust");
    host.unload_all(&mut world);
}

/// ABI 1.51: the window's low latency mode from Rust gameplay code (ADR 0126), of a renderer
/// without a window and of one with a driver's mode. The C++ half is
/// `cpp_low_latency_from_gameplay_code`; both go through `common::check_low_latency`.
#[test]
fn low_latency_from_gameplay_code() {
    let path = common::probe_rust("a");
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &path).unwrap();
    common::check_low_latency(&mut host, &mut world, "probe_rust.Pacer");
    host.unload_all(&mut world);
}

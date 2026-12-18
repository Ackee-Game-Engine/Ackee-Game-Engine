//! Helpers for building test modules.

#![allow(dead_code)]

mod abi151;
mod caller;
mod characters;
mod chronicler;
mod connection;
mod crowd_agents;
mod destruction;
mod follow_ups;
mod frameworks;
mod front_of_house;
mod full_body;
mod gunner;
mod handheld;
mod inventory;
mod layouts;
mod pads;
mod players;
mod reactivity;
mod render_extras;
mod scoper;
mod shopper;
mod sketcher;
mod synth;
mod timekeeper;
mod two_d;
mod ui;
mod weather;
mod woodsman;
mod world_origin;

#[allow(unused_imports)]
pub use abi151::*;
#[allow(unused_imports)]
pub use caller::check_caller;
#[allow(unused_imports)]
pub use characters::{FeetRun, check_character, check_feet};
#[allow(unused_imports)]
pub use chronicler::check_chronicler;
#[allow(unused_imports)]
pub use connection::check_connection;
#[allow(unused_imports)]
pub use crowd_agents::check_crowd_agents;
#[allow(unused_imports)]
pub use destruction::check_destruction;
#[allow(unused_imports)]
pub use follow_ups::{
    FollowUpsWorld, check_declared_requirements, check_follow_ups, check_follow_ups_world,
    follow_ups_world,
};
#[allow(unused_imports)]
pub use frameworks::check_frameworks;
#[allow(unused_imports)]
pub use front_of_house::{FrontOfHouse, check_front_of_house};
#[allow(unused_imports)]
pub use full_body::check_full_body;
#[allow(unused_imports)]
pub use gunner::check_gunner;
#[allow(unused_imports)]
pub use handheld::check_handheld;
#[allow(unused_imports)]
pub use inventory::inventory_transcript;
#[allow(unused_imports)]
pub use layouts::{check_layout_draws, check_layouts, check_screens};
#[allow(unused_imports)]
pub use pads::check_pads;
#[allow(unused_imports)]
pub use players::check_players;
#[allow(unused_imports)]
pub use reactivity::{check_reactivity, check_requirements_end_with_modules};
#[allow(unused_imports)]
pub use render_extras::check_render_extras;
#[allow(unused_imports)]
pub use scoper::{check_scoper, scope_world};
#[allow(unused_imports)]
pub use shopper::check_shopper;
#[allow(unused_imports)]
pub use sketcher::check_sketcher;
#[allow(unused_imports)]
pub use synth::check_synth;
#[allow(unused_imports)]
pub use timekeeper::{Timekeeping, check_timekeeper};
#[allow(unused_imports)]
pub use two_d::check_two_d;
#[allow(unused_imports)]
pub use ui::{check_typing, check_ui, check_widgets, draw_ui};
#[allow(unused_imports)]
pub use weather::{check_weather, check_weather_map};
#[allow(unused_imports)]
pub use woodsman::check_woodsman;
#[allow(unused_imports)]
pub use world_origin::check_world_origin;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

pub fn workspace_root() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    // `canonicalize` returns `\\?\C:\...` on Windows, which MSBuild/cmd.exe cannot use.
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

/// Builds `probe_rust` with `ACKEE_PROBE_VARIANT=<variant>` into its own target dir
/// and returns the path of the resulting shared library. Each variant builds once.
pub fn probe_rust(variant: &'static str) -> PathBuf {
    static BUILDS: Mutex<Vec<(&'static str, PathBuf)>> = Mutex::new(Vec::new());
    let mut builds = BUILDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, path)) = builds.iter().find(|(v, _)| *v == variant) {
        return path.clone();
    }
    let target_dir = workspace_root()
        .join("target")
        .join("ackee-test-modules")
        .join(variant);
    let status = Command::new(env!("CARGO"))
        .args(["build", "-p", "probe_rust", "--target-dir"])
        .arg(&target_dir)
        .env("ACKEE_PROBE_VARIANT", variant)
        .current_dir(workspace_root())
        .status()
        .expect("cargo runs");
    assert!(
        status.success(),
        "building probe_rust variant {variant} failed"
    );
    let path = target_dir
        .join("debug")
        .join(library_file_name("probe_rust"));
    assert!(path.is_file(), "missing {}", path.display());
    builds.push((variant, path.clone()));
    path
}

/// Builds `data_rust` (Phase 26) with `ACKEE_DATA_VARIANT=<variant>` into its own target dir and
/// returns the path of the library. Each variant builds once.
pub fn data_rust(variant: &'static str) -> PathBuf {
    static BUILDS: Mutex<Vec<(&'static str, PathBuf)>> = Mutex::new(Vec::new());
    let mut builds = BUILDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, path)) = builds.iter().find(|(v, _)| *v == variant) {
        return path.clone();
    }
    let target_dir = workspace_root()
        .join("target")
        .join("ackee-test-modules")
        .join(format!("data_{variant}"));
    let status = Command::new(env!("CARGO"))
        .args(["build", "-p", "data_rust", "--target-dir"])
        .arg(&target_dir)
        .env("ACKEE_DATA_VARIANT", variant)
        .current_dir(workspace_root())
        .status()
        .expect("cargo runs");
    assert!(
        status.success(),
        "building data_rust variant {variant} failed"
    );
    let path = target_dir
        .join("debug")
        .join(library_file_name("data_rust"));
    assert!(path.is_file(), "missing {}", path.display());
    builds.push((variant, path.clone()));
    path
}

/// Builds the C++ data module (`test_modules/data_cpp`, Phase 26) with CMake once and returns
/// its `bin` directory, or `None` (skipping) without CMake unless `ACKEE_REQUIRE_CPP` is set.
pub fn data_cpp_bin() -> Option<PathBuf> {
    static BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    BIN.get_or_init(|| {
        let required = std::env::var_os("ACKEE_REQUIRE_CPP").is_some();
        let skip = |why: String| {
            assert!(
                !required,
                "C++ data tests are required but cannot run: {why}"
            );
            eprintln!("skipping C++ data tests: {why}");
            None
        };
        if Command::new("cmake").arg("--version").output().is_err() {
            return skip("cmake not found on PATH".into());
        }
        let root = workspace_root();
        let source = root.join("crates/ackee_script_host/test_modules/data_cpp");
        let build = root.join("target/ackee-test-modules/data_cpp");
        std::fs::create_dir_all(&build).unwrap();
        let lock =
            std::fs::File::create(root.join("target/ackee-test-modules/data_cpp.lock")).unwrap();
        lock.lock().unwrap();
        let configure = Command::new("cmake")
            .arg("-S")
            .arg(&source)
            .arg("-B")
            .arg(&build)
            .output()
            .unwrap();
        if !configure.status.success() {
            return skip(format!(
                "cmake configure failed:\n{}",
                String::from_utf8_lossy(&configure.stderr)
            ));
        }
        let compile = Command::new("cmake")
            .arg("--build")
            .arg(&build)
            .args(["--config", "Debug", "--parallel"])
            .output()
            .unwrap();
        if !compile.status.success() {
            return skip(format!(
                "cmake build failed:\n{}{}",
                String::from_utf8_lossy(&compile.stdout),
                String::from_utf8_lossy(&compile.stderr)
            ));
        }
        Some(build.join("bin"))
    })
    .clone()
}

/// Builds the frozen ABI 1.1 probe module and returns its path.
pub fn probe_abi_1_1() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_1");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_1", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_1 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_1"))
    })
    .clone()
}

/// Builds the frozen ABI 1.21 probe module and returns its path.
pub fn probe_abi_1_21() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_21");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_21", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_21 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_21"))
    })
    .clone()
}

/// Builds the frozen ABI 1.22 probe module and returns its path.
pub fn probe_abi_1_22() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_22");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_22", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_22 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_22"))
    })
    .clone()
}

/// Builds the frozen ABI 1.23 probe module and returns its path.
pub fn probe_abi_1_23() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_23");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_23", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_23 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_23"))
    })
    .clone()
}

/// Builds the frozen ABI 1.24 probe module and returns its path.
pub fn probe_abi_1_24() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_24");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_24", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_24 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_24"))
    })
    .clone()
}

/// Builds the frozen ABI 1.25 probe module and returns its path.
pub fn probe_abi_1_25() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_25");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_25", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_25 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_25"))
    })
    .clone()
}

pub fn library_file_name(stem: &str) -> String {
    format!(
        "{}{stem}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// A per-test scratch directory under the target dir.
pub fn scratch_dir(name: &str) -> PathBuf {
    static LOCK: OnceLock<()> = OnceLock::new();
    LOCK.get_or_init(|| ());
    let dir = workspace_root()
        .join("target")
        .join("ackee-test-scratch")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs the ABI 1.3 scenario of the `Rig` / `CppRig` probe components (fixed ticks and
/// parenting) and checks the results, which must be identical in both languages.
pub fn check_rig(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_core::FixedTime;
    use ackee_reflect::PropertyValue;
    use ackee_scene::Transform;

    let get = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, e, name| {
        host.get_property(world, e, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let step = 1.0 / 60.0;
    world.insert_resource(FixedTime::default());
    let fixed_step = |host: &mut ackee_script_host::ScriptHost, world: &mut ackee_ecs::World| {
        world.resource_mut::<FixedTime>().unwrap().begin_step();
        host.fixed_update(world, step);
    };

    let rig = world.spawn_bundle(Transform::from_xyz(0.0, 5.0, 0.0));
    host.add_script(world, rig, type_name).unwrap();

    // Before on_begin_play, fixed ticks don't reach the object.
    fixed_step(host, world);
    assert_eq!(get(host, world, rig, "fixed_ticks"), PropertyValue::I32(0));

    host.update(world, step);
    assert_eq!(get(host, world, rig, "parented"), PropertyValue::Bool(true));
    assert_eq!(get(host, world, rig, "child_count"), PropertyValue::U32(1));
    assert_eq!(
        get(host, world, rig, "child_world_y"),
        PropertyValue::F32(6.0)
    );
    assert_eq!(
        get(host, world, rig, "child_local_y"),
        PropertyValue::F32(1.0)
    );
    assert_eq!(
        get(host, world, rig, "parent_matches"),
        PropertyValue::Bool(true)
    );

    for _ in 0..3 {
        fixed_step(host, world);
    }
    assert_eq!(get(host, world, rig, "fixed_ticks"), PropertyValue::I32(3));
    assert_eq!(
        get(host, world, rig, "last_fixed_tick"),
        PropertyValue::U64(4)
    );
    assert_eq!(
        get(host, world, rig, "fixed_step"),
        PropertyValue::F32(step)
    );

    // Moving the parent moves the child in world space.
    world.get_mut::<Transform>(rig).unwrap().translation.y = 10.0;
    host.update(world, step);
    assert_eq!(
        get(host, world, rig, "child_world_y"),
        PropertyValue::F32(11.0)
    );

    // Despawning the parent despawns the child.
    let child = ackee_scene::hierarchy::children(world, rig)[0];
    assert!(host.despawn(world, rig));
    assert!(!world.is_alive(child));
}

/// Runs the ABI 1.5 scenario of the `Thruster` / `CppThruster` probe components (forces,
/// angular velocity, layer masks, shape casts, overlaps and a motorised joint) against a real
/// physics world and checks the results, which must be identical in both languages.
pub fn check_thruster(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_core::FixedTime;
    use ackee_core::math::Vec3;
    use ackee_physics::*;
    use ackee_reflect::PropertyValue;
    use ackee_scene::{Name, Transform};

    let get = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, e, name| {
        host.get_property(world, e, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let float = |value: PropertyValue| match value {
        PropertyValue::F32(x) => x,
        other => panic!("expected f32, got {other:?}"),
    };
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;

    let mut physics = Physics::default();
    physics.set_gravity(Vec3::ZERO);
    let layers = CollisionLayers::new(&["ghost".into(), "debris".into()], &[]).unwrap();
    physics.set_collision_layers(world, layers);
    world.insert_resource(physics);
    world.insert_resource(FixedTime::default());

    let cuboid = |half_extents: [f32; 3], layer: &str, sensor: bool| {
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid { half_extents },
            layer: layer.to_owned(),
            sensor,
            ..Default::default()
        })
    };
    // 1 kg cubes that neither drift nor slow down.
    let floating = RigidBodyDesc {
        linear_damping: 0.0,
        angular_damping: 0.0,
        ..Default::default()
    };
    // The floor; a ghost wall and a default wall for rays from (10, 0.5, 0) along +Z; a sensor
    // zone at x = -10 (above the floor) holding a default cube and a debris ball; a cube to
    // kick; a door hinged to the world about Y with a velocity motor; and the thruster itself.
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        cuboid([20.0, 0.5, 20.0], "default", false),
    ));
    world.spawn_bundle((
        Transform::from_xyz(10.0, 0.5, 3.0),
        cuboid([0.5; 3], "ghost", false),
    ));
    world.spawn_bundle((
        Transform::from_xyz(10.0, 0.5, 6.0),
        cuboid([0.5; 3], "default", false),
    ));
    world.spawn_bundle((
        Name("Zone".into()),
        Transform::from_xyz(-10.0, 1.5, 0.0),
        cuboid([2.0, 1.0, 2.0], "default", true),
    ));
    world.spawn_bundle((
        Transform::from_xyz(-10.0, 0.5, 0.0),
        RigidBody(floating),
        cuboid([0.5; 3], "default", false),
    ));
    world.spawn_bundle((
        Transform::from_xyz(-9.0, 0.6, 1.0),
        RigidBody(floating),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.3 },
            layer: "debris".into(),
            ..Default::default()
        }),
    ));
    world.spawn_bundle((
        Name("Kicked".into()),
        Transform::from_xyz(0.0, 0.5, 20.0),
        RigidBody(floating),
        cuboid([0.5; 3], "default", false),
    ));
    let door = world.spawn_bundle((
        Name("Door".into()),
        Transform::from_xyz(0.0, 0.5, -20.0),
        RigidBody(floating),
        cuboid([0.5; 3], "default", false),
    ));
    world
        .insert(
            door,
            Joint::new(JointDesc {
                kind: JointKind::Revolute { limits: None },
                axis: [0.0, 1.0, 0.0],
                motors: vec![JointMotorDesc {
                    axis: JointAxisDesc::AngularX,
                    damping: 10.0,
                    ..Default::default()
                }],
                ..Default::default()
            }),
        )
        .unwrap();
    let thruster = world.spawn_bundle((
        Transform::from_xyz(0.0, 0.5, 0.0),
        RigidBody(floating),
        cuboid([0.5; 3], "default", false),
    ));
    host.add_script(world, thruster, type_name).unwrap();

    let step = 1.0 / 60.0;
    let step_physics = |world: &mut ackee_ecs::World| {
        world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
    };
    // Bodies exist before the first callback.
    step_physics(world);
    host.update(world, step);
    for _ in 0..60 {
        world.resource_mut::<FixedTime>().unwrap().begin_step();
        host.fixed_update(world, step);
        step_physics(world);
    }
    host.update(world, step);

    assert_eq!(
        get(host, world, thruster, "fixed_ticks"),
        PropertyValue::I32(60)
    );
    // 10 N on 1 kg and 1 N·m on a cube (inertia 1/6) for a second.
    let speed_y = float(get(host, world, thruster, "speed_y"));
    assert!(close(speed_y, 10.0), "speed_y {speed_y}");
    let spin_z = float(get(host, world, thruster, "spin_z"));
    assert!(close(spin_z, 6.0), "spin_z {spin_z}");
    // Layers: default (bit 0), ghost (bit 1), debris (bit 2).
    assert_eq!(
        get(host, world, thruster, "layer_bits"),
        PropertyValue::U32(2)
    );
    let ray_all = float(get(host, world, thruster, "ray_all"));
    assert!(close(ray_all, 2.5), "the ghost wall's face: {ray_all}");
    let ray_masked = float(get(host, world, thruster, "ray_masked"));
    assert!(
        close(ray_masked, 5.5),
        "the default wall's face: {ray_masked}"
    );
    // A 0.25 m ball from y = 3 reaches the floor's top after 2.75 m.
    let cast = float(get(host, world, thruster, "cast_distance"));
    assert!(close(cast, 2.75), "cast_distance {cast}");
    assert_eq!(
        get(host, world, thruster, "cast_inside"),
        PropertyValue::Bool(false)
    );
    assert_eq!(
        get(host, world, thruster, "overlap_all"),
        PropertyValue::U32(2)
    );
    assert_eq!(
        get(host, world, thruster, "overlap_debris"),
        PropertyValue::U32(1)
    );
    // 2 N·s at 0.5 m above the center: 2 m/s and -6 rad/s about Z; 1 N·m·s: 6 rad/s about Y.
    assert!(close(
        float(get(host, world, thruster, "kick_speed_x")),
        2.0
    ));
    assert!(close(
        float(get(host, world, thruster, "kick_spin_z")),
        -6.0
    ));
    assert!(close(float(get(host, world, thruster, "kick_spin_y")), 6.0));
    assert_eq!(
        get(host, world, thruster, "angular_set"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        get(host, world, thruster, "motor_set"),
        PropertyValue::Bool(true)
    );
    // The motor spins the door up to 1 rad/s within a tenth of a second.
    let angle = float(get(host, world, thruster, "door_angle"));
    assert!(angle > 0.8 && angle < 1.0, "door_angle {angle}");
}

/// Runs the ABI 1.6 scenario of the `Puppet` / `CppPuppet` probe components against a real
/// ragdoll (a hand-built humanoid named `Doll` with generated bodies, on a floor) and checks
/// the results, which must be identical in both languages.
pub fn check_puppet(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use std::sync::Arc;

    use ackee_asset::animation::{AnimationClip, Joint, JointPose, Skeleton};
    use ackee_core::FixedTime;
    use ackee_core::math::{Mat4, Vec3};
    use ackee_physics::*;
    use ackee_ragdoll::{GenerateOptions, Ragdoll, drive_ragdolls, generate, read_back_ragdolls};
    use ackee_reflect::PropertyValue;
    use ackee_render::animation::{Animator, update_animations_fixed};
    use ackee_scene::{Name, Transform};

    let get = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, e, name| {
        host.get_property(world, e, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let float = |value: PropertyValue| match value {
        PropertyValue::F32(x) => x,
        other => panic!("expected f32, got {other:?}"),
    };

    world.insert_resource(Physics::default());
    world.insert_resource(FixedTime::default());
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.5, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [20.0, 0.5, 20.0],
            },
            ..Default::default()
        }),
    ));
    // The same humanoid the ragdoll crate's tests use: hips 0.9 m up, facing -Z.
    let joints: [(&str, Option<usize>, [f32; 3]); 11] = [
        ("hips", None, [0.0, 0.9, 0.0]),
        ("spine", Some(0), [0.0, 1.05, 0.0]),
        ("head", Some(1), [0.0, 1.5, 0.0]),
        ("thigh.L", Some(0), [0.13, 0.85, 0.0]),
        ("shin.L", Some(3), [0.13, 0.45, 0.0]),
        ("thigh.R", Some(0), [-0.13, 0.85, 0.0]),
        ("shin.R", Some(5), [-0.13, 0.45, 0.0]),
        ("upperarm.L", Some(1), [0.3, 1.4, 0.0]),
        ("forearm.L", Some(7), [0.3, 1.1, 0.0]),
        ("upperarm.R", Some(1), [-0.3, 1.4, 0.0]),
        ("forearm.R", Some(9), [-0.3, 1.1, 0.0]),
    ];
    let position = |i: usize| Vec3::from(joints[i].2);
    let skeleton = Arc::new(Skeleton {
        joints: joints
            .iter()
            .enumerate()
            .map(|(i, (name, parent, _))| Joint {
                name: (*name).to_owned(),
                parent: *parent,
                rest: JointPose {
                    translation: position(i) - parent.map_or(Vec3::ZERO, position),
                    ..Default::default()
                },
            })
            .collect(),
        inverse_bind: Vec::new(),
        root: Mat4::IDENTITY,
    });
    let still = |name: &str| AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: Vec::new(),
        morph_channels: Vec::new(),
    };
    let asset = generate(&skeleton, None, &GenerateOptions::default()).unwrap();
    let mut animator = Animator::new(
        skeleton,
        Arc::new(vec![still("Idle"), still("GetUpFront"), still("GetUpBack")]),
    );
    animator.play("Idle", 0.0, true);
    animator.update(0.0);
    let doll = world.spawn_bundle((
        Name("Doll".into()),
        Transform::default(),
        animator,
        Ragdoll::new(Arc::new(asset)),
    ));
    let puppet = world.spawn_bundle(Transform::default());
    host.add_script(world, puppet, type_name).unwrap();

    let step = 1.0 / 60.0;
    // Bodies exist before the first callback.
    drive_ragdolls(world);
    world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
    read_back_ragdolls(world, step);
    host.update(world, step);
    for _ in 0..150 {
        world.resource_mut::<FixedTime>().unwrap().begin_step();
        host.fixed_update(world, step);
        update_animations_fixed(world, step);
        drive_ragdolls(world);
        world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
        read_back_ragdolls(world, step);
    }

    assert_eq!(
        get(host, world, puppet, "fixed_ticks"),
        PropertyValue::I32(150)
    );
    assert_eq!(
        get(host, world, puppet, "bone_count"),
        PropertyValue::U32(11)
    );
    assert_eq!(
        get(host, world, puppet, "head_index"),
        PropertyValue::I32(2)
    );
    assert_eq!(
        get(host, world, puppet, "tail_index"),
        PropertyValue::I32(-1)
    );
    assert_eq!(
        get(host, world, puppet, "set_ok"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        get(host, world, puppet, "bad_mode_refused"),
        PropertyValue::Bool(true)
    );
    let start = float(get(host, world, puppet, "hips_y_start"));
    let end = float(get(host, world, puppet, "hips_y_end"));
    assert!((start - 0.9).abs() < 0.05, "standing at first: {start}");
    assert!(end < 0.5 && end > 0.0, "knocked over by tick 120: {end}");
    assert_eq!(
        get(host, world, puppet, "hit_entity"),
        PropertyValue::U32(doll.index()),
        "the ray hits the doll"
    );
    let PropertyValue::I32(bone) = get(host, world, puppet, "hit_bone") else {
        panic!("hit_bone")
    };
    assert!((0..11).contains(&bone), "a bone: {bone}");
    assert_eq!(
        get(host, world, puppet, "mode_before"),
        PropertyValue::U32(1),
        "dynamic"
    );
    assert_eq!(
        get(host, world, puppet, "blend_before"),
        PropertyValue::F32(1.0)
    );
    assert_eq!(
        get(host, world, puppet, "mode_after"),
        PropertyValue::U32(0),
        "kinematic"
    );
    assert_eq!(
        get(host, world, puppet, "getting_up"),
        PropertyValue::Bool(true)
    );
    // The get-up moved the doll under its hips and finished within the remaining 30 ticks.
    let ragdoll = world.get::<Ragdoll>(doll).unwrap();
    assert!(!ragdoll.is_getting_up());
    assert_eq!(ragdoll.blend(), 0.0);
    let transform = world.get::<Transform>(doll).unwrap();
    assert!(transform.translation.y.abs() < 0.2, "{transform:?}");
}

pub fn copy(from: &Path, to: &Path) {
    std::fs::copy(from, to)
        .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", from.display(), to.display()));
}

/// Configures and builds the probe project once; returns its `bin` directory.
pub fn probe_cpp_bin() -> Option<PathBuf> {
    static BIN: OnceLock<Option<PathBuf>> = OnceLock::new();
    BIN.get_or_init(|| {
        let required = std::env::var_os("ACKEE_REQUIRE_CPP").is_some();
        let skip = |why: String| {
            assert!(
                !required,
                "C++ module tests are required but cannot run: {why}"
            );
            eprintln!("skipping C++ module tests: {why}");
            None
        };
        if Command::new("cmake").arg("--version").output().is_err() {
            return skip("cmake not found on PATH".into());
        }
        let root = workspace_root();
        let source = root.join("crates/ackee_script_host/test_modules/probe_cpp");
        let build = root.join("target/ackee-test-modules/cpp");
        // One build at a time across processes: under cargo-nextest every test is a process of
        // its own, and two MSBuilds in one build directory trip over each other's files. The
        // lock is held through configure and build; whoever waited finds the build up to date.
        std::fs::create_dir_all(&build).unwrap();
        let lock = std::fs::File::create(root.join("target/ackee-test-modules/cpp.lock")).unwrap();
        lock.lock().unwrap();
        let configure = Command::new("cmake")
            .arg("-S")
            .arg(&source)
            .arg("-B")
            .arg(&build)
            .output()
            .unwrap();
        if !configure.status.success() {
            return skip(format!(
                "cmake configure failed:\n{}",
                String::from_utf8_lossy(&configure.stderr)
            ));
        }
        let compile = Command::new("cmake")
            .arg("--build")
            .arg(&build)
            .args(["--config", "Debug", "--parallel"])
            .output()
            .unwrap();
        if !compile.status.success() {
            return skip(format!(
                "cmake build failed:\n{}{}",
                String::from_utf8_lossy(&compile.stdout),
                String::from_utf8_lossy(&compile.stderr)
            ));
        }
        Some(build.join("bin"))
    })
    .clone()
}

pub fn module_path(bin: &std::path::Path, target: &str) -> PathBuf {
    bin.join(format!("{target}{}", std::env::consts::DLL_SUFFIX))
}

/// Runs a `Netter` (Rust) or `CppNetter` (C++) through networking from gameplay code
/// without a session: standalone, as a joined client, as a dedicated server, then the
/// connection callbacks and replicated notifications. The results must be identical in
/// both languages.
pub fn check_net(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_core::math::Vec3;
    use ackee_net::{LocalClient, NetRole, Owner, PeerId, Replicated, SpawnOwner};
    use ackee_reflect::PropertyValue;
    use ackee_scene::{EngineRequests, Transform};

    let short = type_name.rsplit('.').next().unwrap();
    let get = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, e, name: &str| {
        host.get_property(world, e, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let call = |host: &mut ackee_script_host::ScriptHost,
                world: &mut ackee_ecs::World,
                e,
                function: &str,
                args: &[PropertyValue]| {
        host.call_function(world, e, short, function, args)
            .unwrap_or_else(|error| panic!("{type_name}.{function}: {error}"))
    };
    // (mode, is_server, local_client, authority, controlled, owner)
    let query = |host: &mut ackee_script_host::ScriptHost, world: &mut ackee_ecs::World, e| {
        call(host, world, e, "query", &[]);
        let u = |v| match v {
            PropertyValue::U32(x) => x,
            other => panic!("expected u32, got {other:?}"),
        };
        let b = |v| match v {
            PropertyValue::Bool(x) => x,
            other => panic!("expected bool, got {other:?}"),
        };
        (
            u(get(host, world, e, "mode")),
            b(get(host, world, e, "is_server")),
            u(get(host, world, e, "local_client")),
            b(get(host, world, e, "authority")),
            b(get(host, world, e, "controlled")),
            u(get(host, world, e, "owner")),
        )
    };
    let int =
        |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, e, name: &str| match get(
            host, world, e, name,
        ) {
            PropertyValue::I32(x) => x,
            other => panic!("{name}: expected i32, got {other:?}"),
        };

    let e = world.spawn_bundle(Transform::default());
    host.add_script(world, e, type_name).unwrap();
    host.update(world, 0.016);

    // Standalone: authority, control of everything no client owns, RPCs run here.
    assert_eq!(query(host, world, e), (0, false, 0, true, true, u32::MAX));
    assert_eq!(
        call(host, world, e, "send_ping", &[PropertyValue::I32(3)]),
        Some(PropertyValue::Bool(true))
    );
    assert_eq!(
        int(host, world, e, "pings"),
        1,
        "ran here, through the object itself"
    );
    assert_eq!(int(host, world, e, "ping_total"), 3);
    assert_eq!(
        call(host, world, e, "call_plain", &[]),
        Some(PropertyValue::Bool(false)),
        "not an RPC"
    );

    // A joined client that owns the entity: controls it, has no authority over it.
    world.insert_resource(NetRole::Client);
    world.insert_resource(LocalClient(PeerId(2)));
    world
        .insert(
            e,
            Replicated {
                owner: Owner::Client(PeerId(2)),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(query(host, world, e), (3, false, 2, false, true, 2));
    assert_eq!(
        call(host, world, e, "give", &[PropertyValue::U32(0)]),
        Some(PropertyValue::Bool(false)),
        "a client cannot give entities away"
    );
    assert!(
        matches!(
            call(
                host,
                world,
                e,
                "spawn",
                &[
                    PropertyValue::String("prefabs/thing.ron".into()),
                    PropertyValue::U32(4)
                ]
            ),
            Some(PropertyValue::Entity(0))
        ),
        "nor spawn networked entities"
    );
    world.get_mut::<Replicated>(e).unwrap().owner = Owner::Client(PeerId(3));
    assert_eq!(query(host, world, e), (3, false, 2, false, false, 3));

    // A dedicated server: authority, no local player.
    world.insert_resource(NetRole::DedicatedServer);
    world.remove_resource::<LocalClient>();
    assert_eq!(query(host, world, e), (1, true, 0, true, false, 3));
    assert_eq!(
        call(host, world, e, "give", &[PropertyValue::U32(0)]),
        Some(PropertyValue::Bool(true))
    );
    assert_eq!(world.get::<Replicated>(e).unwrap().owner, Owner::Server);
    assert_eq!(query(host, world, e), (1, true, 0, true, false, 0));
    let Some(PropertyValue::Entity(bits)) = call(
        host,
        world,
        e,
        "spawn",
        &[
            PropertyValue::String("prefabs/thing.ron".into()),
            PropertyValue::U32(4),
        ],
    ) else {
        panic!("spawn returns an entity");
    };
    let spawned = ackee_ecs::Entity::from_bits(bits);
    assert!(world.is_alive(spawned));
    assert_eq!(
        world.get::<SpawnOwner>(spawned),
        Some(&SpawnOwner(Owner::Client(PeerId(4))))
    );
    assert_eq!(
        world.get::<Transform>(spawned).unwrap().translation,
        Vec3::new(1.0, 2.0, 3.0)
    );
    let requests = world.resource::<EngineRequests>().unwrap();
    assert!(
        requests
            .prefabs
            .iter()
            .any(|r| r.entity == spawned && r.path == "prefabs/thing.ron")
    );

    // Connections reach every object that has begun play.
    host.client_connected(world, 7);
    assert_eq!(int(host, world, e, "connected"), 1);
    assert_eq!(get(host, world, e, "last_client"), PropertyValue::U32(7));
    host.client_disconnected(world, 9);
    assert_eq!(int(host, world, e, "disconnected"), 1);
    assert_eq!(get(host, world, e, "last_client"), PropertyValue::U32(9));

    // A replicated value arrived: the named notify function, then on_rep_notify.
    assert!(
        host.notify_replicated(world, e, type_name, "health")
            .unwrap()
    );
    assert_eq!(int(host, world, e, "health_notices"), 1);
    assert_eq!(int(host, world, e, "rep_notices"), 1);
    assert_eq!(
        get(host, world, e, "notified_field"),
        PropertyValue::String("health".into())
    );
    assert!(
        !host
            .notify_replicated(world, e, type_name, "pings")
            .unwrap(),
        "not a notify property"
    );
    assert_eq!(int(host, world, e, "rep_notices"), 1);
    world.remove_resource::<NetRole>();
}

/// Runs a `Surveyor` (Rust) or `CppSurveyor` (C++) over a streamed terrain and checks the
/// ABI 1.8 queries against `TerrainQuery`: heights and normals across tiles, the layer and its
/// name, and no answer over a hole, off the terrain or on a tile that hasn't loaded.
pub fn check_terrain(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_core::math::Vec3;
    use ackee_reflect::PropertyValue;
    use ackee_scene::Transform;
    use ackee_terrain::{
        StreamingRequest, StreamingSettings, Terrain, TerrainAsset, TerrainLayer, TerrainQuery,
        TerrainStream, TerrainStreamer,
    };

    let short = type_name.rsplit('.').next().unwrap().to_owned();
    // Two 32 m tiles of slopes, the right one painted "rock", with a hole.
    let dir = std::env::temp_dir().join(format!(
        "ackee-terrain-abi-{}-{}",
        std::process::id(),
        short
    ));
    let manifest = dir.join("hills.terrain.ron");
    let mut asset = TerrainAsset::from_heights(
        (2, 1),
        vec![TerrainLayer::new("grass"), TerrainLayer::new("rock")],
        |x, z| (x * 50 + z * 20) as u16,
    );
    for row in 0..=256 {
        for column in 0..=256 {
            asset
                .tile_mut(1, 0)
                .set_splat(column, row, [0, 255, 0, 0, 0, 0, 0, 0]);
        }
    }
    // The left tile's edge column carries the right tile's weights so seams agree.
    for row in 0..=256 {
        asset
            .tile_mut(0, 0)
            .set_splat(256, row, [0, 255, 0, 0, 0, 0, 0, 0]);
    }
    asset.tile_mut(0, 0).set_hole(100, 100, true);
    asset.save(&manifest).unwrap();
    let terrain = Terrain {
        asset: manifest.clone(),
        world_size: 64.0,
        height_scale: 30.0,
        layer: "default".into(),
        friction: 0.7,
        layer_friction: Vec::new(),
        load_radius: 500.0,
        tile_budget: 8,
    };
    let origin = Vec3::new(5.0, -3.0, 7.0);
    let layout = terrain.layout(&asset.manifest);
    let mut streamer = TerrainStreamer::new(
        &manifest,
        asset.manifest.clone(),
        layout,
        StreamingSettings::default(),
    );
    // Only the left tile loads.
    streamer.update(&[StreamingRequest {
        position: Vec3::new(-16.0, 0.0, 0.0),
        reach: 0.0,
        required: 1.0,
    }]);
    assert_eq!(streamer.loaded_tiles(), [(0, 0)]);
    world.spawn_bundle((
        Transform::from_translation(origin),
        terrain,
        TerrainStream(streamer),
    ));
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();

    let query = TerrainQuery::new(layout, &asset);
    let survey =
        |host: &mut ackee_script_host::ScriptHost, world: &mut ackee_ecs::World, x: f32, z: f32| {
            host.call_function(
                world,
                entity,
                type_name,
                "survey",
                &[PropertyValue::F32(x), PropertyValue::F32(z)],
            )
            .unwrap_or_else(|error| panic!("{type_name}.survey: {error}"));
            let get = |name: &str| {
                host.get_property(world, entity, type_name, name)
                    .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
            };
            let float = |name: &str| match get(name) {
                PropertyValue::F32(v) => v,
                other => panic!("expected f32, got {other:?}"),
            };
            let found = matches!(get("found"), PropertyValue::Bool(true));
            let layer = match get("layer") {
                PropertyValue::I32(v) => v,
                other => panic!("expected i32, got {other:?}"),
            };
            let name = match get("layer_name") {
                PropertyValue::String(s) => s,
                other => panic!("expected a string, got {other:?}"),
            };
            (
                found,
                float("height"),
                Vec3::new(float("normal_x"), float("normal_y"), float("normal_z")),
                layer,
                name,
            )
        };

    for (x, z) in [(-20.0, -5.0), (-1.5, 12.25), (-30.0, 15.0), (-0.01, -15.9)] {
        let (found, height, normal, layer, name) = survey(host, world, origin.x + x, origin.z + z);
        let expected = query.height_at(x, z).unwrap();
        assert!(found, "ground at ({x}, {z})");
        assert!(
            (height - (origin.y + expected)).abs() < 1e-4,
            "{height} vs {expected}"
        );
        assert!(
            normal.distance(query.normal_at(x, z).unwrap()) < 1e-5,
            "{normal}"
        );
        assert_eq!(layer, query.layer_at(x, z).unwrap() as i32);
        assert_eq!(name, ["grass", "rock"][layer as usize]);
    }
    // The hole (cell 100, 100 of the left tile: 12.5 to 12.625 m from its corner).
    let hole = (-32.0 + 12.55, -16.0 + 12.55);
    assert!(query.height_at(hole.0, hole.1).is_none());
    // Over the hole, off the terrain and on the unloaded right tile: nothing.
    for (x, z) in [hole, (40.0, 0.0), (16.0, 0.0)] {
        let (found, height, normal, layer, name) = survey(host, world, origin.x + x, origin.z + z);
        assert!(
            !found && height == 0.0 && normal == Vec3::ZERO,
            "({x}, {z})"
        );
        assert_eq!((layer, name.as_str()), (-1, ""));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// ABI 1.18: every navigation call from a module (`Navigator` in the Rust probe, `CppNavigator`
/// in the C++ one) against a real `NavWorld`, answer for answer with the engine's own.
pub fn check_navigation(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_core::math::Vec3;
    use ackee_nav::{AgentType, LinkDesc, LinkKind, NavInput, NavWorld, QueryFilter};
    use ackee_reflect::PropertyValue;
    use ackee_scene::Transform;

    // A yard, a wall across it with a way round, and a deck reached by a ladder whose link is
    // an entity's.
    let ladder = world.spawn_bundle(Transform::default());
    let mut input = NavInput::default();
    input.add_box(Vec3::new(-15.0, -0.5, -15.0), Vec3::new(15.0, 0.0, 15.0));
    input.add_box(Vec3::new(-0.25, 0.0, -15.0), Vec3::new(0.25, 3.0, 9.0));
    input.add_box(Vec3::new(5.0, 2.7, 5.0), Vec3::new(11.0, 3.0, 11.0));
    let mut link = LinkDesc::new(
        Vec3::new(4.3, 0.0, 8.0),
        Vec3::new(5.7, 3.0, 8.0),
        LinkKind::Ladder,
        true,
    );
    link.id = ladder.to_bits();
    input.links.push(link);
    let settings = ackee_nav::BakeSettings {
        bounds_min: Vec3::new(-15.0, -1.0, -15.0),
        bounds_max: Vec3::new(15.0, 8.0, 15.0),
        tile_size: 32,
        ..Default::default()
    };
    let data = ackee_nav::bake(&input, &settings, &[AgentType::human("human")]);
    let mut names = vec![String::new(); ackee_nav::MAX_AREAS];
    names[1] = "walkable".into();
    names[2] = "water".into();
    world.insert_resource(NavWorld::new(data, vec![QueryFilter::default()], names));

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let call = |host: &mut ackee_script_host::ScriptHost,
                world: &mut ackee_ecs::World,
                name: &str,
                args: &[f32]| {
        let args: Vec<PropertyValue> = args.iter().map(|&v| PropertyValue::F32(v)).collect();
        host.call_function(world, entity, type_name, name, &args)
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"));
    };
    let get = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let float = |v: PropertyValue| match v {
        PropertyValue::F32(v) => v,
        other => panic!("expected f32, got {other:?}"),
    };
    let int = |v: PropertyValue| match v {
        PropertyValue::I32(v) => v,
        other => panic!("expected i32, got {other:?}"),
    };
    let flag = |v: PropertyValue| matches!(v, PropertyValue::Bool(true));

    // Up the ladder onto the deck, from the far side of the wall.
    let (from, to) = (Vec3::new(-5.0, 0.0, -6.0), Vec3::new(8.0, 3.0, 8.0));
    call(
        host,
        world,
        "navigate",
        &[from.x, from.y, from.z, to.x, to.y, to.z],
    );
    let nav = world.resource::<NavWorld>().unwrap();
    let expected = nav.find_path(0, from, to).unwrap();
    assert_eq!(int(get(host, world, "agent")), 0);
    assert!(flag(get(host, world, "found")) && !flag(get(host, world, "partial")));
    assert_eq!(
        int(get(host, world, "points")),
        expected.points.len() as i32
    );
    let length: f32 = expected
        .points
        .windows(2)
        .map(|w| (w[1].pos - w[0].pos).length())
        .sum();
    assert!((float(get(host, world, "length")) - length).abs() < 1e-3);
    assert_eq!(int(get(host, world, "link_kind")), LinkKind::Ladder as i32);
    assert_eq!(int(get(host, world, "link_index")), ladder.index() as i32);
    assert_eq!(
        float(get(host, world, "height")),
        nav.height(0, to).unwrap()
    );
    let wall = nav.raycast(0, from, to).unwrap();
    assert!(wall.hit, "the straight line meets the wall");
    assert_eq!(float(get(host, world, "wall")), wall.t);
    let random = nav.random_point(0, from, 4.0, 7).unwrap();
    assert_eq!(
        (
            float(get(host, world, "random_x")),
            float(get(host, world, "random_z"))
        ),
        (random.x, random.z)
    );
    assert_eq!(int(get(host, world, "water")), 2);

    // Somewhere off the mesh entirely is partial.
    call(
        host,
        world,
        "navigate",
        &[from.x, from.y, from.z, 8.0, 7.5, 8.0],
    );
    assert!(flag(get(host, world, "found")));

    // A rebuild asked for from the module is served by the engine, and the path goes stale.
    call(
        host,
        world,
        "navigate",
        &[from.x, from.y, from.z, to.x, to.y, to.z],
    );
    call(host, world, "check_stale", &[]);
    assert!(!flag(get(host, world, "stale")));
    call(host, world, "rebuild", &[-1.0, 0.0, -15.0, 1.0, 3.0, 9.0]);
    let served = world
        .resource_mut::<NavWorld>()
        .unwrap()
        .serve_requests(&input);
    assert!(served > 0, "the request reached the navigation");
    call(host, world, "check_stale", &[]);
    assert!(flag(get(host, world, "stale")));
    world.remove_resource::<NavWorld>();
}

/// ABI 1.21: the consent calls from a module (`Steward` in the Rust probe, `CppSteward` in the
/// C++ one): nothing to record without player settings, then each answer read back from the
/// settings and written into them, marked to be saved.
pub fn check_consent(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_reflect::PropertyValue;
    use ackee_scene::{PlayerSettings, Transform};

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let call = |host: &mut ackee_script_host::ScriptHost,
                world: &mut ackee_ecs::World,
                name: &str,
                args: Vec<PropertyValue>| {
        host.call_function(world, entity, type_name, name, &args)
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"));
    };
    let int =
        |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, name: &str| match host
            .get_property(world, entity, type_name, name)
        {
            Some(PropertyValue::I32(value)) => value,
            other => panic!("{type_name}.{name}: {other:?} is not a number"),
        };
    let flag = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, name: &str| {
        matches!(
            host.get_property(world, entity, type_name, name),
            Some(PropertyValue::Bool(true))
        )
    };
    use PropertyValue::Bool;

    // No player settings: not asked, and an answer has nowhere to go.
    call(host, world, "read", vec![]);
    assert!(flag(host, world, "has"), "{type_name}");
    assert_eq!(int(host, world, "crash"), -1, "{type_name}");
    assert_eq!(int(host, world, "telemetry"), -1, "{type_name}");
    call(host, world, "answer", vec![Bool(false), Bool(true)]);
    assert!(!flag(host, world, "set_ok"), "{type_name}");

    // Settings with telemetry refused: read back, then crash reports agreed to.
    let mut settings = PlayerSettings::default();
    settings.values.insert("privacy.telemetry".to_owned(), 0.0);
    world.insert_resource(settings);
    call(host, world, "read", vec![]);
    assert_eq!(int(host, world, "crash"), -1, "{type_name}");
    assert_eq!(int(host, world, "telemetry"), 0, "{type_name}");
    call(host, world, "answer", vec![Bool(false), Bool(true)]);
    assert!(flag(host, world, "set_ok"), "{type_name}");
    let settings = world.resource::<PlayerSettings>().unwrap();
    assert_eq!(
        settings.values.get("privacy.crash_reports"),
        Some(&1.0),
        "{type_name}"
    );
    assert!(
        settings.dirty,
        "{type_name}: the answer is saved at the end of the frame"
    );
    call(host, world, "read", vec![]);
    assert_eq!(int(host, world, "crash"), 1, "{type_name}");
    // Crash reports are not set up in this process: none are waiting.
    assert_eq!(int(host, world, "pending"), 0, "{type_name}");
    world.remove_resource::<PlayerSettings>();
}

/// ABI 1.20: the window mode and monitor calls from a module (`Screener` in the Rust probe,
/// `CppScreener` in the C++ one): nothing without a window, then the window and monitors as the
/// runner left them, and each request left for the runner as asked, or refused.
pub fn check_display(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_platform::display::{
        DisplayInfo, DisplayMode, MonitorInfo, PendingWindowMode, WindowMode, WindowModeRequest,
        WindowState,
    };
    use ackee_reflect::PropertyValue;
    use ackee_scene::Transform;

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let call = |host: &mut ackee_script_host::ScriptHost,
                world: &mut ackee_ecs::World,
                name: &str,
                args: Vec<PropertyValue>| {
        host.call_function(world, entity, type_name, name, &args)
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"));
    };
    let read = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, name: &str| {
        host.get_property(world, entity, type_name, name)
    };
    let int = |value: Option<PropertyValue>| match value {
        Some(PropertyValue::I32(value)) => value,
        other => panic!("{type_name}: {other:?} is not a number"),
    };
    let flag = |value: Option<PropertyValue>| matches!(value, Some(PropertyValue::Bool(true)));
    use PropertyValue::{I32, String as Text};
    let pending = |world: &ackee_ecs::World| {
        world
            .resource::<PendingWindowMode>()
            .and_then(|pending| pending.0)
    };

    // No window: nothing to read, and a request goes nowhere.
    call(host, world, "read", vec![Text("DELL U2720Q".into())]);
    assert!(!flag(read(host, world, "has_window")), "{type_name}");
    assert_eq!(int(read(host, world, "monitors")), 0, "{type_name}");
    call(host, world, "ask", vec![I32(2), I32(-1), I32(0), I32(0)]);
    assert!(!flag(read(host, world, "set_ok")), "{type_name}");
    assert_eq!(pending(world), None, "{type_name}");

    world.insert_resource(DisplayInfo {
        monitors: vec![MonitorInfo {
            name: "DELL U2720Q".into(),
            position: (0, 0),
            size: (2560, 1440),
            refresh_millihertz: 144_000,
            scale_factor: 1.25,
            primary: true,
            modes: vec![
                DisplayMode::new(1920, 1080, 60_000),
                DisplayMode::new(2560, 1440, 60_000),
                DisplayMode::new(2560, 1440, 144_000),
            ],
        }],
        window: WindowState {
            mode: WindowMode::BorderlessFullscreen,
            monitor: Some(0),
            size: (2560, 1440),
            refresh_millihertz: 144_000,
        },
    });
    call(host, world, "read", vec![Text("DELL U2720Q".into())]);
    assert!(flag(read(host, world, "has_window")), "{type_name}");
    assert_eq!(int(read(host, world, "mode")), 2, "{type_name}");
    assert_eq!(int(read(host, world, "monitor")), 0, "{type_name}");
    assert_eq!(
        (
            int(read(host, world, "width")),
            int(read(host, world, "height")),
            int(read(host, world, "refresh")),
        ),
        (2560, 1440, 144_000),
        "{type_name}"
    );
    assert_eq!(int(read(host, world, "monitors")), 1, "{type_name}");
    assert!(flag(read(host, world, "name_ok")), "{type_name}: the name");
    assert!(flag(read(host, world, "primary")), "{type_name}: the flags");
    assert_eq!(int(read(host, world, "modes")), 3, "{type_name}");
    assert_eq!(int(read(host, world, "fastest")), 144_000, "{type_name}");

    call(
        host,
        world,
        "ask",
        vec![I32(1), I32(-1), I32(1600), I32(900)],
    );
    assert!(flag(read(host, world, "set_ok")), "{type_name}");
    assert_eq!(
        pending(world),
        Some(WindowModeRequest {
            mode: WindowMode::BorderlessWindow,
            monitor: None,
            size: Some((1600, 900)),
            refresh_millihertz: None,
        }),
        "{type_name}"
    );
    call(
        host,
        world,
        "fullscreen",
        vec![I32(0), I32(1920), I32(1080), I32(60_000)],
    );
    assert!(flag(read(host, world, "set_ok")), "{type_name}");
    assert_eq!(
        pending(world),
        Some(WindowModeRequest {
            mode: WindowMode::ExclusiveFullscreen,
            monitor: Some(0),
            size: Some((1920, 1080)),
            refresh_millihertz: Some(60_000),
        }),
        "{type_name}"
    );
    call(host, world, "ask", vec![I32(0), I32(-1), I32(0), I32(0)]);
    assert_eq!(
        pending(world),
        Some(WindowModeRequest::new(WindowMode::Windowed)),
        "{type_name}"
    );
    // A monitor not there, and a size with a side of zero, are refused.
    world.insert_resource(PendingWindowMode(None));
    call(host, world, "ask", vec![I32(3), I32(4), I32(0), I32(0)]);
    assert!(!flag(read(host, world, "set_ok")), "{type_name}: monitor 4");
    call(host, world, "ask", vec![I32(0), I32(-1), I32(1600), I32(0)]);
    assert!(!flag(read(host, world, "set_ok")), "{type_name}: 1600 by 0");
    assert_eq!(pending(world), None, "{type_name}");
}

/// ABI 1.19: the bus reverb calls from a module (`Mixer` in the Rust probe, `CppMixer` in the
/// C++ one): each posts the request the engine applies, the SDKs' presets are the engine's
/// number for number, and a bus the SDK cannot name is refused before it reaches the host.
/// Builds the frozen ABI 1.27 probe module and returns its path.
pub fn probe_abi_1_27() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_27");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_27", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_27 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_27"))
    })
    .clone()
}

/// What a module's ABI 1.28 calls reached: each call, in order, as a line.
#[derive(Debug, Default)]
pub struct FakeActions {
    pub calls: std::sync::Mutex<Vec<String>>,
}

impl FakeActions {
    fn note(&self, line: String) {
        self.calls.lock().unwrap().push(line);
    }
}

/// The fake shares its log with the test through an `Arc`.
#[derive(Debug)]
pub struct SharedActions(pub std::sync::Arc<FakeActions>);

impl ackee_script_host::ActionApi for SharedActions {
    fn sequence_play(&self, _: &mut ackee_ecs::World, path: &str) -> u32 {
        self.0.note(format!("sequence_play {path}"));
        if path == "cutscenes/intro.sequence.ron" {
            5
        } else {
            0
        }
    }
    fn sequence_stop(&self, _: &mut ackee_ecs::World, handle: u32) -> bool {
        let calls = self.0.calls.lock().unwrap();
        let stopped_before = calls.iter().any(|c| c == "sequence_stop 5");
        drop(calls);
        self.0.note(format!("sequence_stop {handle}"));
        handle == 5 && !stopped_before
    }
    fn sequence_time(&self, _: &ackee_ecs::World, handle: u32) -> Option<f32> {
        self.0.note(format!("sequence_time {handle}"));
        (handle == 5).then_some(1.25)
    }
    fn property_clip_play(
        &self,
        _: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        path: &str,
    ) -> bool {
        self.0.note(format!("property_clip_play {path}"));
        path.ends_with(".propclip.ron")
    }
    fn property_clip_stop(&self, _: &mut ackee_ecs::World, _: ackee_ecs::Entity) -> bool {
        self.0.note("property_clip_stop".into());
        true
    }
    fn montage_play(
        &self,
        _: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        slot: &str,
        montage: &str,
        section: Option<&str>,
    ) -> u32 {
        self.0
            .note(format!("montage_play {slot} {montage} {section:?}"));
        9
    }
    fn montage_stop(
        &self,
        _: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        slot: &str,
        seconds: f32,
    ) -> bool {
        self.0.note(format!("montage_stop {slot} {seconds}"));
        true
    }
    fn montage_jump(
        &self,
        _: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        slot: &str,
        section: &str,
    ) -> bool {
        self.0.note(format!("montage_jump {slot} {section}"));
        section == "Finish"
    }
    fn montage_state(&self, _: &ackee_ecs::World, _: ackee_ecs::Entity, id: u32) -> u32 {
        self.0.note(format!("montage_state {id}"));
        if id == 9 {
            ackee_script_api::ACKEE_MONTAGE_INTERRUPTED
        } else {
            ackee_script_api::ACKEE_MONTAGE_UNKNOWN
        }
    }
}

/// Every ABI 1.28 call through a probe's `Director` (Phase 42e), answered by a recording fake:
/// what the module saw, and the calls it made, in order -- the same for both languages.
pub fn check_action(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_reflect::PropertyValue::{Bool, F32, I32};
    let fake = std::sync::Arc::new(FakeActions::default());
    host.set_action_api(Some(Box::new(SharedActions(fake.clone()))));
    let entity = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "direct", &[])
        .unwrap_or_else(|error| panic!("{type_name}.direct: {error}"));
    let get = |name: &str| host.get_property(world, entity, type_name, name);
    let want = [
        ("sequence", I32(5)),
        ("time", F32(1.25)),
        ("missing", I32(0)),
        ("stopped", Bool(true)),
        ("stopped_again", Bool(false)),
        ("montage", I32(9)),
        ("state", I32(3)),
        ("jumped", Bool(true)),
        ("missed_jump", Bool(false)),
        ("montage_stopped", Bool(true)),
        ("clip_ok", Bool(true)),
        ("clip_stopped", Bool(true)),
    ];
    for (name, value) in want {
        assert_eq!(get(name), Some(value), "{type_name}: {name}");
    }
    assert_eq!(
        *fake.calls.lock().unwrap(),
        [
            "sequence_play cutscenes/intro.sequence.ron",
            "sequence_time 5",
            "sequence_play missing.sequence.ron",
            "sequence_stop 5",
            "sequence_stop 5",
            "montage_play UpperBody montages/punch.montage.ron Some(\"Second\")",
            "montage_state 9",
            "montage_jump UpperBody Finish",
            "montage_jump UpperBody Nowhere",
            "montage_stop UpperBody 0.25",
            "property_clip_play clips/door.propclip.ron",
            "property_clip_stop",
        ],
        "{type_name}"
    );
    host.set_action_api(None);
}

/// Builds the frozen ABI 1.29 probe module and returns its path.
pub fn probe_abi_1_29() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_29");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_29", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_29 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_29"))
    })
    .clone()
}

/// Builds the frozen ABI 1.30 probe module and returns its path.
pub fn probe_abi_1_30() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_30");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_30", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_30 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_30"))
    })
    .clone()
}

/// Builds the frozen ABI 1.32 probe module and returns its path.
pub fn probe_abi_1_32() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_32");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_32", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_32 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_32"))
    })
    .clone()
}

/// Builds the frozen ABI 1.33 probe module and returns its path.
pub fn probe_abi_1_33() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_33");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_33", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_33 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_33"))
    })
    .clone()
}

/// Every ABI 1.33 call through a probe's sky component (Phase 50): what it asks for reaches
/// the engine's requests, in order, in both languages.
pub fn check_sky(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_scene::{EngineRequests, SkyRequest};
    world.insert_resource(EngineRequests::default());
    let entity = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "change_sky", &[])
        .unwrap_or_else(|error| panic!("{type_name}.change_sky: {error}"));
    let requests = world.resource::<EngineRequests>().unwrap();
    assert_eq!(
        requests.sky,
        [
            SkyRequest::Set(Some("skies/noon.sky.ron".into())),
            SkyRequest::Blend(Some("skies/dusk.sky.ron".into()), 3.0),
            SkyRequest::Blend(None, 0.0),
            SkyRequest::Rotation(45.0),
            SkyRequest::Exposure(-1.0),
        ],
        "{type_name}"
    );
    assert_eq!(
        host.get_property(world, entity, type_name, "taken"),
        Some(ackee_reflect::PropertyValue::Bool(true)),
        "{type_name}"
    );
}

/// Every ABI 1.34 call through a probe's forager (Phase 51): a one-tile terrain with a biome
/// map and a runtime scatter layer of ferns, and what the probe reads of it matching what the
/// engine says directly, in both languages.
pub fn check_terrain_gen(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_terrain::stack::{StackBlend, StackLayer, StackSource};
    use ackee_terrain::{
        BiomeMap, StreamingRequest, StreamingSettings, Terrain, TerrainAsset, TerrainLayer,
        TerrainStream, TerrainStreamer,
    };
    let dir = workspace_root()
        .join("target/ackee-test-scratch/terrain_gen")
        .join(type_name.replace('.', "_"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest_path = dir.join("meadow.terrain.ron");
    let mut asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |x, z| {
        ((x + z) * 40) as u16
    });
    asset.manifest.biomes = vec!["heath".into(), "fern meadow".into()];
    asset.manifest.stack = vec![StackLayer {
        name: "Ferns".into(),
        visible: true,
        opacity: 1.0,
        blend: StackBlend::Alpha,
        source: StackSource::Scatter {
            scatter: "meadow.scatter.ron".into(),
        },
    }];
    asset.save(&manifest_path).unwrap();
    std::fs::write(
        dir.join("meadow.scatter.ron"),
        r#"(seed: 2, cell: 16.0, layers: [(name: "ferns", place: Tree(0), radius: 1.5, runtime: true)])"#,
    )
    .unwrap();
    let mut biome = BiomeMap::new((1, 1), 4);
    biome.data.fill(1);
    biome
        .save(&ackee_terrain::biome_path(&manifest_path))
        .unwrap();

    let manifest = asset.manifest.clone();
    let terrain = Terrain {
        asset: manifest_path.clone(),
        world_size: 64.0,
        height_scale: 20.0,
        layer: "default".into(),
        friction: 0.7,
        layer_friction: Vec::new(),
        load_radius: 100.0,
        tile_budget: 4,
    };
    let layout = terrain.layout(&manifest);
    let mut streamer = TerrainStreamer::new(
        &manifest_path,
        manifest.clone(),
        layout,
        StreamingSettings::default(),
    );
    streamer.update(&[StreamingRequest {
        position: ackee_core::math::Vec3::ZERO,
        reach: 100.0,
        required: 100.0,
    }]);
    let generated = ackee_terragen::runtime::load(&manifest_path, &manifest)
        .expect("a biome map and a scatter");
    world.spawn_bundle((
        ackee_scene::Transform::default(),
        terrain,
        TerrainStream(streamer),
        generated,
    ));

    let entity = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "forage", &[])
        .unwrap_or_else(|error| panic!("{type_name}.forage: {error}"));
    let here = ackee_core::math::Vec3::new(4.0, 0.0, -6.0);
    let expected = ackee_terragen::runtime::scatter_near(world, "ferns", here, 12.0);
    assert!(expected.len() > 10, "{} ferns", expected.len());
    let get = |name| host.get_property(world, entity, type_name, name);
    use ackee_reflect::PropertyValue;
    assert_eq!(get("biome"), Some(PropertyValue::I32(1)), "{type_name}");
    assert_eq!(
        get("biome_name_length"),
        Some(PropertyValue::I32(11)),
        "{type_name}"
    );
    assert_eq!(
        get("ferns"),
        Some(PropertyValue::I32(expected.len() as i32)),
        "{type_name}"
    );
    assert_eq!(
        get("nearest_x"),
        Some(PropertyValue::F32(expected[0].position.x)),
        "{type_name}"
    );
    assert_eq!(
        get("nearest_z"),
        Some(PropertyValue::F32(expected[0].position.z)),
        "{type_name}"
    );
}

/// Every ABI 1.35 call through a probe's diver (Phase 52): a river flowing east at 2 m/s with
/// its surface at 2 m, the diver under it with a floating body, and what it reads, in both
/// languages.
pub fn check_water(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_physics::{Floating, Physics};
    use ackee_reflect::PropertyValue;
    let mut field = ackee_water::WaterField::default();
    field.add(
        ackee_core::math::Vec3::ZERO,
        ackee_water::WaterBody::parse(
            "(shape: River(points: [(-50.0, 2.0, 0.0), (50.0, 2.0, 0.0)], width: 20.0), depth: 3.0, flow_speed: 2.0)",
        )
        .unwrap(),
    );
    let mut physics = Physics::default();
    physics.set_water(std::sync::Arc::new(field));
    world.insert_resource(physics);
    let floating = Floating {
        buoyancy: ackee_water::Buoyancy {
            pontoons: Vec::new(),
            volume: 1.0,
            height: 1.0,
            density: 1000.0,
            linear_drag: 1.0,
            angular_drag: 0.5,
        },
    };
    let entity = world.spawn_bundle((ackee_scene::Transform::from_xyz(10.0, 0.0, 0.0), floating));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "dive", &[])
        .unwrap_or_else(|error| panic!("{type_name}.dive: {error}"));
    let get = |name| host.get_property(world, entity, type_name, name);
    assert_eq!(get("height"), Some(PropertyValue::F32(2.0)), "{type_name}");
    assert_eq!(
        get("depth"),
        Some(PropertyValue::F32(3.0)),
        "{type_name}: nothing under it, so the body's depth"
    );
    assert_eq!(get("flow_x"), Some(PropertyValue::F32(2.0)), "{type_name}");
    assert_eq!(
        get("dry_found"),
        Some(PropertyValue::Bool(false)),
        "{type_name}"
    );
    assert_eq!(
        get("buoyed"),
        Some(PropertyValue::Bool(true)),
        "{type_name}"
    );
    assert_eq!(get("wet"), Some(PropertyValue::Bool(true)), "{type_name}");
    let floating = world.get::<Floating>(entity).unwrap();
    assert_eq!(
        (floating.buoyancy.density, floating.buoyancy.angular_drag),
        (1025.0, 0.3),
        "{type_name}"
    );
}

/// Builds the frozen ABI 1.50 probe module and returns its path.
pub fn probe_abi_1_50() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_50");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_50", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_50 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_50"))
    })
    .clone()
}

/// Builds the frozen ABI 1.56 probe module and returns its path.
pub fn probe_abi_1_56() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_56");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_56", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_56 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_56"))
    })
    .clone()
}

/// Builds the frozen ABI 1.54 probe module and returns its path.
pub fn probe_abi_1_54() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_54");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_54", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_54 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_54"))
    })
    .clone()
}

/// Builds the frozen ABI 1.53 probe module and returns its path.
pub fn probe_abi_1_53() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_53");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_53", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_53 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_53"))
    })
    .clone()
}

/// Builds the frozen ABI 1.52 probe module and returns its path.
pub fn probe_abi_1_52() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_52");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_52", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_52 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_52"))
    })
    .clone()
}

/// Builds the frozen ABI 1.51 probe module (Phase 26) and returns its path.
pub fn probe_abi_1_51() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_51");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_51", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_51 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_51"))
    })
    .clone()
}

/// Builds the frozen ABI 1.49 probe module and returns its path.
pub fn probe_abi_1_49() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_49");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_49", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_49 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_49"))
    })
    .clone()
}

/// Builds the frozen ABI 1.48 probe module and returns its path.
pub fn probe_abi_1_48() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_48");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_48", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_48 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_48"))
    })
    .clone()
}

/// Builds the frozen ABI 1.47 probe module and returns its path.
pub fn probe_abi_1_47() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_47");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_47", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_47 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_47"))
    })
    .clone()
}

/// Builds the frozen ABI 1.46 probe module and returns its path.
pub fn probe_abi_1_46() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_46");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_46", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_46 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_46"))
    })
    .clone()
}

/// Builds the frozen ABI 1.45 probe module and returns its path.
pub fn probe_abi_1_45() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_45");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_45", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_45 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_45"))
    })
    .clone()
}

/// Builds the frozen ABI 1.44 probe module and returns its path.
pub fn probe_abi_1_44() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_44");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_44", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_44 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_44"))
    })
    .clone()
}

/// Builds the frozen ABI 1.43 probe module and returns its path.
pub fn probe_abi_1_43() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_43");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_43", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_43 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_43"))
    })
    .clone()
}

/// Builds the frozen ABI 1.42 probe module and returns its path.
pub fn probe_abi_1_42() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_42");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_42", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_42 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_42"))
    })
    .clone()
}

/// Builds the frozen ABI 1.41 probe module and returns its path.
pub fn probe_abi_1_41() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_41");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_41", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_41 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_41"))
    })
    .clone()
}

/// Builds the frozen ABI 1.40 probe module and returns its path.
pub fn probe_abi_1_40() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_40");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_40", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_40 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_40"))
    })
    .clone()
}

/// Builds the frozen ABI 1.39 probe module and returns its path.
pub fn probe_abi_1_39() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_39");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_39", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_39 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_39"))
    })
    .clone()
}

/// Builds the frozen ABI 1.38 probe module and returns its path.
pub fn probe_abi_1_38() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_38");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_38", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_38 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_38"))
    })
    .clone()
}

/// Builds the frozen ABI 1.37 probe module and returns its path.
pub fn probe_abi_1_37() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_37");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_37", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_37 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_37"))
    })
    .clone()
}

/// Builds the frozen ABI 1.36 probe module and returns its path.
pub fn probe_abi_1_36() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_36");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_36", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_36 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_36"))
    })
    .clone()
}

/// Builds the frozen ABI 1.35 probe module and returns its path.
pub fn probe_abi_1_35() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_35");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_35", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_35 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_35"))
    })
    .clone()
}

/// Builds the frozen ABI 1.34 probe module and returns its path.
pub fn probe_abi_1_34() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_34");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_34", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_34 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_34"))
    })
    .clone()
}

/// Builds the frozen ABI 1.31 probe module and returns its path.
pub fn probe_abi_1_31() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_31");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_31", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_31 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_31"))
    })
    .clone()
}

/// Every ABI 1.30 call through a probe's `Storefront` (Phase 44e), against a recording backend:
/// both languages must leave the same record and the same calls at the store behind.
pub fn check_storefront(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_platform_services::{RecordingServices, Services};
    use ackee_reflect::PropertyValue::{Bool, F64};
    let mut store = RecordingServices::new(&["first_blood"]);
    store.user = "probe".into();
    world.insert_resource(Services::new(Box::new(store)));
    let entity = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "store", &[])
        .unwrap_or_else(|error| panic!("{type_name}.store: {error}"));
    let get = |name: &str| host.get_property(world, entity, type_name, name);
    let want = [
        ("first", Bool(true)),
        ("again", Bool(false)),
        ("unlocked", Bool(true)),
        ("stat_set", Bool(true)),
        ("nan_refused", Bool(true)),
        ("kills", F64(3.0)),
        ("missing_stat", Bool(true)),
        ("overlay", Bool(false)),
        ("lobby", Bool(true)),
        // The recording backend has no relay to host over.
        ("relay", Bool(false)),
    ];
    for (name, value) in want {
        assert_eq!(get(name), Some(value), "{type_name}: {name}");
    }
    let services = world.resource::<Services>().unwrap();
    assert_eq!(
        services.unlocked.iter().collect::<Vec<_>>(),
        ["first_blood"]
    );
    assert_eq!(services.stats["kills"], 3.0);
    assert_eq!(services.scores["arena"], 40, "the best is kept");
    assert_eq!(services.presence["status"], "In the arena");
    let calls = format!("{:?}", services.backend);
    for call in [
        "unlock first_blood",
        "stat kills 3",
        "score arena 40",
        "score arena 25",
        "presence status In the arena",
        "lobby create 4 true",
    ] {
        assert!(calls.contains(call), "{type_name}: no `{call}` in {calls}");
    }
    world.remove_resource::<Services>();
}

/// `type_name`'s `shop` makes every ABI 1.50 call (Phase 44f): against a recording store that
/// owns DLC 1001 and is installing 1002, and then under the `ACKEE_FAKE_DLC` fake naming 1002,
/// where the store's page opens without the store.
pub fn check_dlc(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_platform_services::{RecordingServices, Services};
    use ackee_reflect::PropertyValue::{Bool, I32};
    let mut store = RecordingServices::new(&[]);
    store.dlc.insert(1001);
    store.dlc_installs.push(1002);
    world.insert_resource(Services::new(Box::new(store)).with_fake_dlc(None));
    let entity = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    let mut shop = |world: &mut ackee_ecs::World| {
        host.call_function(world, entity, type_name, "shop", &[])
            .unwrap_or_else(|error| panic!("{type_name}.shop: {error}"));
        let get = |name: &str| host.get_property(world, entity, type_name, name);
        [
            "has",
            "owned",
            "not_owned",
            "opened",
            "installed",
            "none_left",
        ]
        .map(get)
    };
    let want = [
        Bool(true),
        Bool(true),
        Bool(true),
        Bool(true),
        I32(1002),
        Bool(true),
    ];
    assert_eq!(shop(world), want.map(Some), "{type_name}");
    let services = world.resource::<Services>().unwrap();
    assert_eq!(
        services.dlc,
        std::collections::BTreeMap::from([(1001, true), (1002, true)]),
        "asked about and installed"
    );
    assert_eq!(services.store_opens, [(1002, true)]);
    let calls = format!("{:?}", services.backend);
    assert!(
        calls.contains("\"store 1002 cart\""),
        "{type_name}: {calls}"
    );

    // The fake: 1002 owned on a store that owns nothing, and its page opens without the store.
    let store = RecordingServices::new(&[]);
    world.insert_resource(Services::new(Box::new(store)).with_fake_dlc(Some(&[1002])));
    let want = [
        Bool(true),
        Bool(false),
        Bool(false),
        Bool(true),
        I32(-1),
        Bool(true),
    ];
    assert_eq!(shop(world), want.map(Some), "{type_name} under the fake");
    let services = world.resource::<Services>().unwrap();
    assert_eq!(services.store_opens, [(1002, true)]);
    assert!(
        !format!("{:?}", services.backend).contains("\"store 1002"),
        "the fake reached the store"
    );
    world.remove_resource::<Services>();
}

/// A stand-in for the engine's agents (ABI 1.31) that keeps its state in a world resource: a
/// blackboard of `alarm` (float), `alert` (bool), `home` (vector), `target` (entity) and
/// `mood` (name); a tree whose external task `bark` waits to be finished; a perceived target
/// seen until it is forgotten; and one query, `ai/cover.query.ron`, with two points.
#[derive(Debug, Default)]
pub struct FakeAgents;

#[derive(Debug, Default)]
pub struct FakeAgentState {
    pub keys: std::collections::BTreeMap<String, ackee_scene::ai::BlackboardValue>,
    pub tree: String,
    pub running: bool,
    pub barked: bool,
    pub noises: Vec<([f32; 3], f32, Option<ackee_ecs::Entity>)>,
    pub damage: Vec<(ackee_ecs::Entity, Option<ackee_ecs::Entity>, f32)>,
    pub seen: Option<ackee_ecs::Entity>,
}

fn agent_state(world: &mut ackee_ecs::World) -> &mut FakeAgentState {
    if world.resource::<FakeAgentState>().is_none() {
        world.insert_resource(FakeAgentState::default());
    }
    world.resource_mut::<FakeAgentState>().unwrap()
}

impl ackee_script_host::AgentApi for FakeAgents {
    fn blackboard_get(
        &self,
        world: &ackee_ecs::World,
        _: ackee_ecs::Entity,
        key: &str,
    ) -> Option<ackee_scene::ai::BlackboardValue> {
        world.resource::<FakeAgentState>()?.keys.get(key).cloned()
    }

    fn blackboard_set(
        &self,
        world: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        key: &str,
        value: ackee_scene::ai::BlackboardValue,
    ) -> bool {
        match agent_state(world).keys.get_mut(key) {
            Some(slot) if slot.type_() == value.type_() => {
                *slot = value;
                true
            }
            _ => false,
        }
    }

    fn blackboard_clear(
        &self,
        world: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        key: &str,
    ) -> bool {
        match agent_state(world).keys.get_mut(key) {
            Some(slot) => {
                *slot = ackee_scene::ai::BlackboardValue::zero(slot.type_());
                true
            }
            None => false,
        }
    }

    fn behaviour_start(
        &self,
        world: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        path: &str,
    ) -> bool {
        let state = agent_state(world);
        state.tree = path.to_owned();
        state.running = true;
        true
    }

    fn behaviour_set_running(
        &self,
        world: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        running: bool,
    ) -> bool {
        let state = agent_state(world);
        state.running = running;
        !state.tree.is_empty()
    }

    fn behaviour_running(&self, world: &ackee_ecs::World, _: ackee_ecs::Entity) -> bool {
        world
            .resource::<FakeAgentState>()
            .is_some_and(|s| s.running)
    }

    fn behaviour_task(&self, world: &ackee_ecs::World, _: ackee_ecs::Entity) -> Option<String> {
        let state = world.resource::<FakeAgentState>()?;
        (state.running && !state.barked).then(|| "bark".to_owned())
    }

    fn behaviour_finish_task(
        &self,
        world: &mut ackee_ecs::World,
        _: ackee_ecs::Entity,
        name: &str,
        _: bool,
    ) -> bool {
        let state = agent_state(world);
        if name == "bark" && state.running && !state.barked {
            state.barked = true;
            true
        } else {
            false
        }
    }

    fn noise(
        &self,
        world: &mut ackee_ecs::World,
        position: [f32; 3],
        loudness: f32,
        instigator: Option<ackee_ecs::Entity>,
    ) {
        let state = agent_state(world);
        state.noises.push((position, loudness, instigator));
        state.seen = instigator;
    }

    fn damage(
        &self,
        world: &mut ackee_ecs::World,
        victim: ackee_ecs::Entity,
        instigator: Option<ackee_ecs::Entity>,
        amount: f32,
    ) {
        agent_state(world).damage.push((victim, instigator, amount));
    }

    fn perception_target(
        &self,
        world: &ackee_ecs::World,
        _: ackee_ecs::Entity,
    ) -> Option<ackee_ecs::Entity> {
        world.resource::<FakeAgentState>()?.seen
    }

    fn perception_sense(
        &self,
        world: &ackee_ecs::World,
        _: ackee_ecs::Entity,
        source: ackee_ecs::Entity,
    ) -> u32 {
        let seen = world.resource::<FakeAgentState>().and_then(|s| s.seen);
        if seen == Some(source) {
            ackee_script_api::ACKEE_SENSE_SIGHT
        } else {
            ackee_script_api::ACKEE_SENSE_NONE
        }
    }

    fn perception_forget(&self, world: &mut ackee_ecs::World, _: ackee_ecs::Entity) -> bool {
        agent_state(world).seen = None;
        true
    }

    fn env_query(
        &self,
        _: &ackee_ecs::World,
        _: ackee_ecs::Entity,
        path: &str,
    ) -> Option<Vec<([f32; 3], f32)>> {
        (path == "ai/cover.query.ron")
            .then(|| vec![([4.0, 0.0, -2.0], 1.5), ([-4.0, 0.0, 2.0], 0.25)])
    }
}

/// Every ABI 1.31 call through a probe's agent component (Phase 45e), against [`FakeAgents`]:
/// both languages must read and leave the same.
pub fn check_agents(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_reflect::PropertyValue::{Bool, F32, I32};
    use ackee_scene::ai::BlackboardValue as V;
    host.set_agent_api(Some(Box::new(FakeAgents)));
    let mut state = FakeAgentState::default();
    for (key, value) in [
        ("alarm", V::Float(0.0)),
        ("alert", V::Bool(false)),
        ("home", V::Vector([0.0; 3])),
        ("target", V::Entity(0)),
        ("mood", V::Name("calm".into())),
    ] {
        state.keys.insert(key.into(), value);
    }
    world.insert_resource(state);
    let entity = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "think", &[])
        .unwrap_or_else(|error| panic!("{type_name}.think: {error}"));
    let get = |name: &str| host.get_property(world, entity, type_name, name);
    let want = [
        ("alarm", F32(0.75)),
        ("wrong_type", Bool(true)),
        ("missing", Bool(true)),
        ("alert", Bool(true)),
        ("home_z", F32(3.0)),
        ("target_set", Bool(true)),
        ("mood_ok", Bool(true)),
        ("cleared", Bool(true)),
        ("started", Bool(true)),
        ("task_ok", Bool(true)),
        ("finished", Bool(true)),
        ("perceived_self", Bool(true)),
        ("sense", I32(2)),
        ("forgot", Bool(true)),
        ("query_count", I32(2)),
        ("best_x", F32(4.0)),
        ("best_score", F32(1.5)),
        ("no_query", Bool(true)),
    ];
    for (name, value) in want {
        assert_eq!(get(name), Some(value), "{type_name}: {name}");
    }
    let state = world.resource::<FakeAgentState>().unwrap();
    assert_eq!(state.tree, "ai/hound.behaviour.ron");
    assert_eq!(state.keys["mood"], V::Name("wary".into()));
    assert_eq!(state.keys["home"], V::Vector([1.0, 2.0, 3.0]));
    assert_eq!(state.keys["target"], V::Entity(0), "cleared");
    assert_eq!(state.noises, vec![([4.0, 0.0, 0.0], 12.0, Some(entity))]);
    assert_eq!(state.damage, vec![(entity, None, 5.0)]);
    world.remove_resource::<FakeAgentState>();
    host.set_agent_api(None);
}

/// Every ABI 1.32 call through a probe's vehicle component (Phase 46), on an entity with a
/// `Vehicle` and a rock without one: both languages must read and leave the same.
pub fn check_vehicles(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_physics::{Vehicle, VehicleDesc, VehicleInput};
    use ackee_reflect::PropertyValue::{Bool, F32, I32};
    world.spawn_bundle((
        ackee_scene::Transform::default(),
        ackee_scene::Name("Rock".into()),
    ));
    let entity = world.spawn_bundle((
        ackee_scene::Transform::from_xyz(0.0, 2.0, 0.0),
        Vehicle::new(VehicleDesc::default()),
    ));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "inspect", &[])
        .unwrap_or_else(|error| panic!("{type_name}.inspect: {error}"));
    let get = |name: &str| host.get_property(world, entity, type_name, name);
    // The default buggy's first wheel is mounted 0.1 m below the chassis, and a wheel that has
    // not been stepped sits at its rest length, 0.35 m, below that.
    let want = [
        ("set", Bool(true)),
        ("refused", Bool(true)),
        ("gear", I32(0)),
        ("wheel_count", I32(4)),
        ("wheel_y", F32(2.0 - 0.1 - 0.35)),
        ("no_wheel", Bool(true)),
    ];
    for (name, value) in want {
        assert_eq!(get(name), Some(value), "{type_name}: {name}");
    }
    assert_eq!(
        world.get::<Vehicle>(entity).unwrap().input,
        VehicleInput {
            throttle: 0.5,
            brake: 0.0,
            steer: -1.0,
            handbrake: true,
        }
    );
}

/// Builds the frozen ABI 1.28 probe module and returns its path.
pub fn probe_abi_1_28() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_28");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_28", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_28 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_28"))
    })
    .clone()
}

/// Every ABI 1.29 call through a probe's `Streamer` (Phase 43e): a scene added and its state,
/// an empty path, a scene change and its progress before and after it is asked for, a second
/// change refused, and the added scene removed twice. Each is the world state the engine acts
/// on at the end of the frame, so both languages must leave the same behind.
pub fn check_streaming(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_reflect::PropertyValue::{Bool, F32, I32};
    world.insert_resource(ackee_scene::EngineRequests::default());
    let entity = world.spawn_bundle((ackee_scene::Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "stream", &[])
        .unwrap_or_else(|error| panic!("{type_name}.stream: {error}"));
    let get = |name: &str| host.get_property(world, entity, type_name, name);
    let want = [
        ("east", I32(1)),
        ("east_state", I32(1)),
        ("empty", I32(0)),
        ("progress_before", F32(-1.0)),
        ("changed", Bool(true)),
        ("progress", F32(0.0)),
        ("changed_again", Bool(false)),
        ("removed", Bool(true)),
        ("removed_again", Bool(false)),
        ("east_after", I32(0)),
    ];
    for (name, value) in want {
        assert_eq!(get(name), Some(value), "{type_name}: {name}");
    }
    let added = world.resource::<ackee_scene::AddedScenes>().unwrap();
    assert!(added.scenes.is_empty(), "{type_name}: {added:?}");
    assert_eq!(
        added
            .removing
            .iter()
            .map(|s| s.path.as_str())
            .collect::<Vec<_>>(),
        ["levels/east.ron"],
        "{type_name}"
    );
    assert_eq!(
        world
            .resource::<ackee_scene::EngineRequests>()
            .unwrap()
            .change_scene
            .as_deref(),
        Some("levels/next.ron"),
        "{type_name}"
    );
}

/// Builds the frozen ABI 1.26 probe module and returns its path.
pub fn probe_abi_1_26() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let target_dir = workspace_root()
            .join("target")
            .join("ackee-test-modules")
            .join("abi_1_26");
        let status = Command::new(env!("CARGO"))
            .args(["build", "-p", "probe_abi_1_26", "--target-dir"])
            .arg(&target_dir)
            .current_dir(workspace_root())
            .status()
            .expect("cargo runs");
        assert!(status.success(), "building probe_abi_1_26 failed");
        target_dir
            .join("debug")
            .join(library_file_name("probe_abi_1_26"))
    })
    .clone()
}

/// Every ABI 1.27 call through a probe's `Heard` (Phase 40g): a project's bus found by name
/// and filtered, a snapshot the project has and one it has not, a container's voices with and
/// without a place under handles from the audio's counter, a loop's filter, and the music,
/// each the request the engine applies.
pub fn check_heard(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_audio::{Audio, Bus, BusDef, MixConfig, Snapshot};
    use ackee_reflect::PropertyValue::{self, Bool, I32};
    use ackee_scene::{AudioRequest, EngineRequests, Transform};

    world.insert_resource(EngineRequests::default());
    let mut audio = Audio::silent();
    audio
        .configure(&MixConfig {
            buses: vec![BusDef {
                name: "dialogue".into(),
                parent: "master".into(),
            }],
            snapshots: [("underwater".to_owned(), Snapshot::default())]
                .into_iter()
                .collect(),
            ..Default::default()
        })
        .unwrap();
    let first = audio.next_handle().0 + 1;
    world.insert_resource(audio);
    let dialogue = Bus::parse("dialogue").unwrap().index();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "mix", &[])
        .unwrap_or_else(|error| panic!("{type_name}.mix: {error}"));
    let get = |name: &str| host.get_property(world, entity, type_name, name);
    let expect = |name: &str, value: PropertyValue| {
        assert_eq!(get(name), Some(value), "{type_name}: {name}");
    };
    expect("bus", I32(i32::from(dialogue)));
    expect("filter_ok", Bool(true));
    expect("snapshot_ok", Bool(true));
    expect("missing_ok", Bool(false));
    expect("voice", I32(first as i32));
    expect("placed", I32(first as i32 + 1));
    expect("voice_filter_ok", Bool(true));
    expect("music_ok", Bool(true));
    expect("stinger_ok", Bool(true));
    let requests = world
        .resource_mut::<EngineRequests>()
        .map(|r| std::mem::take(&mut r.audio))
        .unwrap_or_default();
    let off = ackee_audio::FilterSettings::OFF
        .eq
        .map(|b| [b.freq, b.gain_db, b.q]);
    let filter = |low_pass: f32, high_pass: f32| ackee_scene::FilterRequest {
        low_pass,
        high_pass,
        eq: off,
    };
    assert_eq!(
        requests,
        [
            AudioRequest::BusFilter {
                bus: dialogue,
                filter: filter(800.0, 100.0),
                seconds: 0.5
            },
            AudioRequest::Snapshot {
                name: "underwater".into(),
                weight: 1.0,
                seconds: 1.0
            },
            AudioRequest::Container {
                handle: first,
                path: "sounds/steps.sound.ron".into(),
                position: None,
                volume: 0.9
            },
            AudioRequest::Container {
                handle: first + 1,
                path: "sounds/shot.sound.ron".into(),
                position: Some([1.0, 2.0, 3.0]),
                volume: 1.0
            },
            AudioRequest::VoiceFilter {
                handle: first,
                filter: filter(900.0, 0.0),
                seconds: 0.25
            },
            AudioRequest::MusicPlay {
                path: "music/explore.music.ron".into(),
                quantize: 2,
                fade: 1.5
            },
            AudioRequest::MusicStinger {
                path: "music/hit.wav".into(),
                quantize: 1,
                volume: 0.8
            },
            AudioRequest::MusicIntensity {
                value: 0.6,
                seconds: 2.0
            },
            AudioRequest::MusicStop {
                quantize: 0,
                fade: 0.5
            },
        ],
        "{type_name}"
    );
}

/// Every ABI 1.26 call through a probe's `Shipper` (Phase 39e): a bus volume set and read
/// back (kept in the player's settings), the three overlap queries against a physics world,
/// and a character's crouch and refused stand under a low ceiling.
pub fn check_shipshape(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_physics::{
        BodyKind, CharacterController, Collider, ColliderDesc, Physics, RigidBody, RigidBodyDesc,
        ShapeDesc,
    };
    use ackee_reflect::PropertyValue::{self, F32, I32};
    use ackee_scene::{AudioRequest, EngineRequests, PlayerSettings, Transform};

    world.insert_resource(EngineRequests::default());
    world.insert_resource(PlayerSettings::default());
    world.insert_resource(Physics::default());
    let solid = |world: &mut ackee_ecs::World, at: [f32; 3], half: [f32; 3]| {
        world.spawn_bundle((
            Transform::from_xyz(at[0], at[1], at[2]),
            RigidBody(RigidBodyDesc {
                kind: BodyKind::Fixed,
                ..Default::default()
            }),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid { half_extents: half },
                ..Default::default()
            }),
        ))
    };
    solid(world, [0.0, -0.5, 0.0], [20.0, 0.5, 20.0]);
    let near = solid(world, [5.0, 0.5, 0.0], [0.5, 0.5, 0.5]);
    let far = solid(world, [6.2, 0.5, 0.0], [0.5, 0.5, 0.5]);
    // A sensor the shape of the sphere query below, in the same place.
    let sensor = world.spawn_bundle((
        Transform::from_xyz(5.6, 0.6, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.3 },
            sensor: true,
            ..Default::default()
        }),
    ));
    // A ceiling 1.6 m up over the character.
    solid(world, [0.0, 1.85, 0.0], [1.0, 0.25, 1.0]);
    let character = world.spawn_bundle((
        Transform::from_xyz(0.0, 0.6, 0.0),
        Collider(ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.2,
                radius: 0.4,
            },
            ..Default::default()
        }),
        CharacterController {
            desc: Default::default(),
            grounded: false,
        },
    ));
    // Whole steps, so the colliders are in the broad phase the queries read (16 ms of `step`
    // is less than the fixed step, and steps nothing), and the sensor's overlaps are found: a
    // collider made in a step is overlapped from the next one.
    for _ in 0..2 {
        world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
    }
    host.add_script(world, character, type_name).unwrap();
    host.set_property(
        world,
        character,
        type_name,
        "sensor",
        PropertyValue::Entity(sensor.to_bits()),
    )
    .unwrap();
    let call = |host: &mut ackee_script_host::ScriptHost,
                world: &mut ackee_ecs::World,
                name: &str,
                args: Vec<PropertyValue>| {
        host.call_function(world, character, type_name, name, &args)
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"));
    };
    let get = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, name: &str| {
        host.get_property(world, character, type_name, name)
    };

    call(host, world, "volume", vec![I32(3), F32(0.25)]);
    assert_eq!(
        get(host, world, "volume_ok"),
        Some(PropertyValue::Bool(true)),
        "{type_name}"
    );
    assert_eq!(
        get(host, world, "read_volume"),
        Some(F32(0.25)),
        "{type_name}"
    );
    let requests = world
        .resource_mut::<EngineRequests>()
        .map(|r| std::mem::take(&mut r.audio))
        .unwrap_or_default();
    assert_eq!(
        requests,
        [AudioRequest::BusVolume {
            bus: 3,
            volume: 0.25
        }]
    );
    let kept = world.resource::<PlayerSettings>().unwrap();
    assert_eq!(kept.values.get("audio.music_volume"), Some(&0.25));
    call(host, world, "volume", vec![I32(9), F32(0.5)]);
    assert_eq!(
        get(host, world, "volume_ok"),
        Some(PropertyValue::Bool(false)),
        "no bus 9"
    );

    // Both crates, and nothing else, overlap a shape between them, clear of the floor.
    call(
        host,
        world,
        "overlaps",
        vec![F32(5.6), F32(0.6), F32(0.0), F32(0.3)],
    );
    for shape in ["spheres", "boxes", "capsules"] {
        assert_eq!(
            get(host, world, shape),
            Some(I32(2)),
            "{type_name}: {shape}"
        );
    }
    // The same two, in entity order, from each query and from the sensor: what a query
    // answers is what a sensor of its shape reports after a step.
    let found = |host: &ackee_script_host::ScriptHost, world: &ackee_ecs::World, name: &str| {
        [
            get(host, world, &format!("{name}_first")),
            get(host, world, &format!("{name}_second")),
        ]
    };
    let expected = [
        Some(PropertyValue::Entity(near.to_bits())),
        Some(PropertyValue::Entity(far.to_bits())),
    ];
    for name in ["sphere", "box", "capsule", "sensor"] {
        assert_eq!(found(host, world, name), expected, "{type_name}: {name}");
    }
    let physics = world.resource::<Physics>().unwrap();
    assert_eq!(
        physics.overlapping(sensor),
        vec![near, far],
        "the engine's own sensor agrees"
    );

    call(host, world, "resize", vec![F32(0.1)]);
    assert_eq!(
        get(host, world, "resize_ok"),
        Some(PropertyValue::Bool(true)),
        "a crouch"
    );
    call(host, world, "resize", vec![F32(0.6)]);
    assert_eq!(
        get(host, world, "resize_ok"),
        Some(PropertyValue::Bool(false)),
        "standing up into the ceiling"
    );
}

pub fn check_reverb(
    host: &mut ackee_script_host::ScriptHost,
    world: &mut ackee_ecs::World,
    type_name: &str,
) {
    use ackee_engine::audio::ReverbPreset;
    use ackee_reflect::PropertyValue;
    use ackee_scene::{AudioRequest, EngineRequests, Transform};

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let mut call = |world: &mut ackee_ecs::World, name: &str, args: Vec<PropertyValue>| {
        host.call_function(world, entity, type_name, name, &args)
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"));
        let flag = |name: &str| {
            matches!(
                host.get_property(world, entity, type_name, name),
                Some(PropertyValue::Bool(true))
            )
        };
        let answer = (flag("set_ok"), flag("clear_ok"));
        let requests = world
            .resource_mut::<EngineRequests>()
            .map(|requests| std::mem::take(&mut requests.audio))
            .unwrap_or_default();
        (answer, requests)
    };
    use PropertyValue::{F32, I32};

    let (answer, requests) = call(
        world,
        "reverb",
        vec![I32(2), F32(0.3), F32(0.7), F32(0.4), F32(0.02), F32(0.5)],
    );
    assert!(answer.0, "{type_name}: set");
    assert_eq!(
        requests,
        [AudioRequest::BusReverb {
            bus: 2,
            mix: 0.3,
            feedback: 0.7,
            damping: 0.4,
            pre_delay: 0.02,
            seconds: 0.5,
        }]
    );

    for (index, preset) in ReverbPreset::ALL.into_iter().enumerate() {
        let (answer, requests) = call(world, "preset", vec![I32(1), I32(index as i32), F32(0.25)]);
        assert!(answer.0);
        let engine = preset.settings();
        assert_eq!(
            requests,
            [AudioRequest::BusReverb {
                bus: 1,
                mix: engine.mix,
                feedback: engine.feedback,
                damping: engine.damping,
                pre_delay: engine.pre_delay,
                seconds: 0.25,
            }],
            "{type_name}: the SDK's {preset} is the engine's"
        );
    }

    let (answer, requests) = call(world, "clear", vec![I32(2), F32(1.0)]);
    assert!(answer.1, "{type_name}: clear");
    assert_eq!(
        requests,
        [AudioRequest::ClearBusReverb {
            bus: 2,
            seconds: 1.0
        }]
    );

    let (answer, requests) = call(
        world,
        "reverb",
        vec![I32(9), F32(0.3), F32(0.7), F32(0.4), F32(0.0), F32(0.0)],
    );
    assert!(!answer.0 && requests.is_empty(), "{type_name}: no bus 9");
}

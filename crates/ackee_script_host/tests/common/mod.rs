//! Helpers for building test modules.

#![allow(dead_code)]

mod inventory;

#[allow(unused_imports)]
pub use inventory::inventory_transcript;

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

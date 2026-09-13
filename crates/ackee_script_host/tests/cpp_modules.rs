//! End-to-end tests with real C++ modules (`test_modules/probe_cpp`), built with CMake.
//!
//! Skipped (with a message) when CMake or a C++20 compiler is unavailable, unless
//! `ACKEE_REQUIRE_CPP=1` is set, as it is in CI.

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{Language, ScriptHost};

/// Configures and builds the probe project once; returns its `bin` directory.
fn probe_cpp_bin() -> Option<PathBuf> {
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
        let root = common::workspace_root();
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

fn module_path(bin: &std::path::Path, target: &str) -> PathBuf {
    bin.join(format!("{target}{}", std::env::consts::DLL_SUFFIX))
}

#[test]
fn cpp20_and_cpp23_modules_run_side_by_side() {
    let Some(bin) = probe_cpp_bin() else { return };
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, module_path(&bin, "probe_cpp20"))
        .unwrap();
    host.load_module(&mut world, module_path(&bin, "probe_cpp23"))
        .unwrap();

    let infos: Vec<_> = host.modules().map(|(_, info)| info.clone()).collect();
    assert_eq!(infos.len(), 2);
    assert!(infos.iter().all(|i| i.language == Language::Cpp));
    assert_eq!(infos[0].language_label(), "C++20");
    assert_ne!(
        infos[1].language_label(),
        "C++20",
        "second module is newer: {}",
        infos[1].language_label()
    );
    assert_eq!(
        host.type_names(),
        [
            "probe_cpp20.CppProbe",
            "probe_cpp20.CppRig",
            "probe_cpp23.CppProbe",
            "probe_cpp23.CppRig"
        ]
    );

    let e20 = world.spawn_bundle(Transform::default());
    let e23 = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, e20, "probe_cpp20.CppProbe")
        .unwrap();
    host.add_script(&mut world, e23, "probe_cpp23.CppProbe")
        .unwrap();
    for _ in 0..4 {
        host.update(&mut world, 0.25);
    }

    for (entity, name) in [(e20, "probe_cpp20.CppProbe"), (e23, "probe_cpp23.CppProbe")] {
        assert_eq!(
            host.get_property(&world, entity, name, "ticks"),
            Some(PropertyValue::I32(4)),
            "{name}"
        );
        let t = world.get::<Transform>(entity).unwrap().translation;
        assert_eq!(t.x, 100.0, "{name}: on_begin_play once");
        assert!((t.y - 1.0).abs() < 1e-5, "{name}: moved {t}");
    }
    let Some(PropertyValue::I64(v20)) =
        host.get_property(&world, e20, "probe_cpp20.CppProbe", "cplusplus")
    else {
        panic!("cplusplus property missing");
    };
    let Some(PropertyValue::I64(v23)) =
        host.get_property(&world, e23, "probe_cpp23.CppProbe", "cplusplus")
    else {
        panic!("cplusplus property missing");
    };
    assert_eq!(v20, 202002);
    assert!(v23 > 202002, "C++23 module reports __cplusplus {v23}");

    // Despawn runs on_end_play in C++, which spawns a marker via the engine API.
    assert!(host.despawn(&mut world, e23));
    assert!(
        world
            .query_ref::<&Transform>()
            .any(|t| t.translation.x == 777.0 && t.translation.y == 4.0)
    );
    host.unload_all(&mut world);
}

#[test]
fn cpp_fixed_ticks_and_hierarchy() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_rig(&mut host, &mut world, &format!("{target}.CppRig"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_exceptions_are_contained() {
    let Some(bin) = probe_cpp_bin() else { return };
    let dir = common::scratch_dir("cpp_exceptions");
    let module = dir.join(format!("probe_cpp20{}", std::env::consts::DLL_SUFFIX));
    common::copy(&module_path(&bin, "probe_cpp20"), &module);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &module).unwrap();
    let good = world.spawn_bundle(Transform::default());
    let bad = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, good, "probe_cpp20.CppProbe")
        .unwrap();
    host.add_script(&mut world, bad, "probe_cpp20.CppProbe")
        .unwrap();
    host.set_property(
        &mut world,
        bad,
        "probe_cpp20.CppProbe",
        "throw_on_tick",
        PropertyValue::Bool(true),
    )
    .unwrap();

    host.update(&mut world, 1.0);
    host.update(&mut world, 1.0);
    assert_eq!(
        host.get_property(&world, good, "probe_cpp20.CppProbe", "ticks"),
        Some(PropertyValue::I32(2))
    );
    assert_eq!(
        world.get::<Transform>(bad).unwrap().translation.y,
        0.0,
        "throwing tick did not move"
    );
    assert!((world.get::<Transform>(good).unwrap().translation.y - 2.0).abs() < 1e-5);
    host.unload_all(&mut world);
}

#[test]
fn cpp_hot_reload_preserves_properties() {
    let Some(bin) = probe_cpp_bin() else { return };
    let dir = common::scratch_dir("cpp_hot_reload");
    let module = dir.join(format!("probe_cpp20{}", std::env::consts::DLL_SUFFIX));
    common::copy(&module_path(&bin, "probe_cpp20"), &module);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host.load_module(&mut world, &module).unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probe_cpp20.CppProbe")
        .unwrap();
    host.set_property(
        &mut world,
        entity,
        "probe_cpp20.CppProbe",
        "speed",
        PropertyValue::F32(3.0),
    )
    .unwrap();
    host.update(&mut world, 0.1);
    host.update(&mut world, 0.1);

    // "Rebuild": the variant-b library (same module name) replaces the file on disk.
    common::copy(&module_path(&bin, "probe_cpp20_b"), &module);
    let report = host.reload_module(&mut world, id).unwrap();
    assert_eq!(report.instances_migrated, 1);

    let name = "probe_cpp20.CppProbe";
    assert_eq!(
        host.get_property(&world, entity, name, "speed"),
        Some(PropertyValue::F32(3.0)),
        "kept, not 2.0"
    );
    assert_eq!(
        host.get_property(&world, entity, name, "ticks"),
        Some(PropertyValue::I32(2))
    );
    let y_before = world.get::<Transform>(entity).unwrap().translation.y;
    host.update(&mut world, 0.1);
    assert_eq!(
        host.get_property(&world, entity, name, "saw_variant_b"),
        Some(PropertyValue::Bool(true))
    );
    assert_eq!(
        host.get_property(&world, entity, name, "ticks"),
        Some(PropertyValue::I32(3))
    );
    let y_after = world.get::<Transform>(entity).unwrap().translation.y;
    assert!(
        (y_after - y_before - 3.0).abs() < 1e-4,
        "new code moves 10x: {y_before} -> {y_after}"
    );
    host.unload_all(&mut world);
}

#[test]
fn spinner_samples_share_behaviour() {
    let Some(_) = probe_cpp_bin() else { return };
    // Build the C++ sample the way `ackee build` does, and the Rust sample with cargo.
    let root = common::workspace_root();
    let cpp_build = root.join("target/ackee-test-modules/spinner_cpp");
    let ok = |cmd: &mut Command| assert!(cmd.status().unwrap().success(), "{cmd:?} failed");
    ok(Command::new("cmake")
        .arg("-S")
        .arg(root.join("samples/spinner_cpp"))
        .arg("-B")
        .arg(&cpp_build));
    ok(Command::new("cmake")
        .arg("--build")
        .arg(&cpp_build)
        .args(["--config", "Debug"]));
    let rust_target = root.join("target/ackee-test-modules/spinner_rust");
    ok(Command::new(env!("CARGO"))
        .args(["build", "-p", "spinner_rust", "--target-dir"])
        .arg(&rust_target)
        .current_dir(&root));

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(
        &mut world,
        module_path(&cpp_build.join("bin"), "spinner_cpp"),
    )
    .unwrap();
    host.load_module(
        &mut world,
        rust_target
            .join("debug")
            .join(common::library_file_name("spinner_rust")),
    )
    .unwrap();

    let cpp = world.spawn_bundle(Transform::default());
    let rust = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, cpp, "spinner_cpp.Spinner")
        .unwrap();
    host.add_script(&mut world, rust, "spinner_rust.Spinner")
        .unwrap();
    for _ in 0..30 {
        host.update(&mut world, 1.0 / 30.0);
    }
    let a = world.get::<Transform>(cpp).unwrap();
    let b = world.get::<Transform>(rust).unwrap();
    assert!(
        a.rotation.abs_diff_eq(b.rotation, 1e-4),
        "same rotation: {:?} vs {:?}",
        a.rotation,
        b.rotation
    );
    assert!(
        (a.translation.y - b.translation.y).abs() < 1e-4,
        "same bob height"
    );
    let angle = a.rotation.to_axis_angle().1.to_degrees();
    assert!(
        (angle - 90.0).abs() < 0.1,
        "1 second at 90 deg/s, got {angle}"
    );
    host.unload_all(&mut world);
}

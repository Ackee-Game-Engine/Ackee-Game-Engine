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

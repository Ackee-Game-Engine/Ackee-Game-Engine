//! Modules linked into the executable: `probe_rust` as an rlib, registered by its entry point.
#![expect(
    unsafe_code,
    reason = "statically linked modules are registered through their C entry points"
)]

mod common;

use ackee_ecs::World;
use ackee_scene::Transform;
use ackee_script_host::{ScriptError, ScriptHost};

#[test]
fn static_modules_work_like_loaded_ones_but_never_reload() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    // SAFETY: the probe's entry point is linked into this test binary.
    let id =
        unsafe { host.register_static(&mut world, "probe_rust", probe_rust::ackee_module_init) }
            .unwrap();
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.name, "probe_rust");
    assert!(host.type_names().iter().any(|t| t == "probe_rust.Probe"));

    // Components run as usual.
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probe_rust.Probe")
        .unwrap();
    host.update(&mut world, 0.5);
    assert!(
        host.get_property(&world, entity, "probe_rust.Probe", "speed")
            .is_some()
    );

    // No file to watch or reload.
    assert!(host.poll_hot_reload(&mut world).is_empty());
    assert!(matches!(
        host.reload_module(&mut world, id),
        Err(ScriptError::StaticModule(name)) if name == "probe_rust"
    ));

    // Registering it twice, under another name, or loading the library with the same module
    // name all fail.
    // SAFETY: as above.
    let again =
        unsafe { host.register_static(&mut world, "probe_rust", probe_rust::ackee_module_init) };
    assert!(
        matches!(again, Err(ScriptError::AlreadyLoaded { .. })),
        "{again:?}"
    );
    let mut other = ScriptHost::new();
    let mut other_world = World::new();
    // SAFETY: as above.
    let renamed = unsafe {
        other.register_static(&mut other_world, "not_probe", probe_rust::ackee_module_init)
    };
    assert!(
        matches!(&renamed, Err(ScriptError::InvalidModule { reason, .. }) if reason.contains("probe_rust")),
        "{renamed:?}"
    );
    let library = host.load_module(&mut world, common::probe_rust("a"));
    assert!(
        matches!(library, Err(ScriptError::DuplicateModuleName { .. })),
        "{library:?}"
    );

    host.unload_all(&mut world);
}

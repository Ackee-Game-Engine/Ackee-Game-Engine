//! The ABI 1.38 check both probes run (Phase 55): where the origin is, and a rebase asked for.

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::EngineRequests;
use ackee_scene::format::FloatingOriginDesc;
use ackee_scene::world_origin::WorldOrigin;
use ackee_script_host::ScriptHost;

/// A world whose origin has moved 30 km east, once: `type_name`'s `travel` reads it and asks
/// for the origin at 8,192 m. Both probes must report the same.
pub fn check_world_origin(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    world.insert_resource(WorldOrigin {
        offset: [30_720.0, 0.0, 0.0],
        epoch: 1,
        settings: Some(FloatingOriginDesc::default()),
    });
    world.insert_resource(EngineRequests::default());
    let entity = world.spawn_bundle(ackee_scene::Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "travel", &[])
        .unwrap_or_else(|error| panic!("{type_name}.travel: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    assert_eq!(get("floating"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("origin_x"), PropertyValue::F64(30_720.0), "{type_name}");
    assert_eq!(get("epoch"), PropertyValue::I32(1), "{type_name}");
    assert_eq!(
        get("absolute_x"),
        PropertyValue::F64(30_730.0),
        "{type_name}"
    );
    assert_eq!(get("asked"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(
        world.resource::<EngineRequests>().unwrap().world_origin,
        Some([8192.0, 0.0, 0.0]),
        "{type_name}: the rebase waits for the end of the frame"
    );
}

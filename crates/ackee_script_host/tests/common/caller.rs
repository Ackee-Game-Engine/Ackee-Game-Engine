//! Joining, hosting and leaving from gameplay code (`Caller` in the Rust probe, `CppCaller` in the
//! C++ one): ABI 1.57, ADR 0158. What the engine makes of it is in `net_travel.rs`.

use ackee_ecs::World;
use ackee_net::NetRequest;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// The probe joins a server, thinks better of it and hosts; each is the request the engine finds
/// in the world, and what is no address, token or port is refused where it stands.
pub fn check_caller(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let mut call = |host: &mut ScriptHost, world: &mut World, function: &str| {
        host.call_function(world, entity, type_name, function, &[])
            .unwrap_or_else(|error| panic!("{type_name}.{function}: {error}"));
        world.remove_resource::<NetRequest>()
    };
    assert_eq!(
        call(host, world, "dial"),
        Some(NetRequest::Connect {
            address: "play.example.org:9000".into(),
            token: None,
        }),
        "{type_name}"
    );
    assert_eq!(
        call(host, world, "hang_up"),
        None,
        "{type_name}: nothing to leave once the engine has taken the request"
    );
    assert_eq!(
        call(host, world, "host"),
        Some(NetRequest::Listen {
            port: 9001,
            open: true,
        }),
        "{type_name}"
    );
    let yes = |name: &str| host.get_property(world, entity, type_name, name);
    for (name, value) in [
        ("has_join", true),
        ("nowhere", false),
        ("no_token", false),
        ("dialled", true),
        ("hung_up", false),
        ("hosting", true),
        ("a_token", false),
    ] {
        assert_eq!(
            yes(name),
            Some(PropertyValue::Bool(value)),
            "{type_name}.{name}"
        );
    }
    assert_eq!(yes("before"), Some(PropertyValue::I32(0)), "{type_name}");
    assert_eq!(yes("after"), Some(PropertyValue::I32(1)), "{type_name}");
}

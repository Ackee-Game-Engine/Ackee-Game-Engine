//! A thermal sight from gameplay code (`Gunner` in the Rust probe, `CppGunner` in the C++ one):
//! ABI 1.57, ADR 0159.

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_render::ThermalView;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// Switches the sight on, asks for one with no gain, and switches it off. `drawn`: the world has a
/// renderer that draws one; otherwise it is headless, and the frame stays lit.
pub fn check_gunner(host: &mut ScriptHost, world: &mut World, type_name: &str, drawn: bool) {
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, entity, type_name, name)
    };
    let yes = |b: bool| Some(PropertyValue::Bool(b));
    host.call_function(world, entity, type_name, "look", &[])
        .unwrap_or_else(|error| panic!("{type_name}.look: {error}"));
    assert_eq!(get(host, world, "has_thermal"), yes(true), "{type_name}");
    assert_eq!(get(host, world, "on"), yes(drawn), "{type_name}");
    assert_eq!(get(host, world, "no_gain"), yes(false), "{type_name}");
    let sight = ThermalView {
        white_hot: false,
        gain: 2.0,
        noise: 0.5,
        resolution: 0.5,
    };
    assert_eq!(
        world.resource::<ThermalView>(),
        drawn.then_some(&sight),
        "{type_name}"
    );
    host.call_function(world, entity, type_name, "look_up", &[])
        .unwrap_or_else(|error| panic!("{type_name}.look_up: {error}"));
    assert_eq!(get(host, world, "off"), yes(true), "{type_name}");
    assert!(world.resource::<ThermalView>().is_none(), "{type_name}");
}

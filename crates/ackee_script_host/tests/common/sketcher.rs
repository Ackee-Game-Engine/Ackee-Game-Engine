//! Filled triangles from gameplay code (`Sketcher` in the Rust probe, `CppSketcher` in the C++
//! one): ABI 1.58, ADR 0160.

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_scene::ui::{UiCanvas, UiCommand};
use ackee_script_host::ScriptHost;

/// Runs `sketch` and checks the screen's canvas got one triangle, each corner its colour, and
/// nothing for the point left over or the list with too few colours.
pub fn check_sketcher(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "sketch", &[])
        .unwrap_or_else(|error| panic!("{type_name}.sketch: {error}"));
    assert_eq!(
        host.get_property(world, entity, type_name, "has_triangles"),
        Some(PropertyValue::Bool(true)),
        "{type_name}"
    );
    let commands = &world.resource::<UiCanvas>().unwrap().commands;
    assert_eq!(
        commands,
        &[UiCommand::Triangles {
            points: vec![[10.0, 20.0], [110.0, 20.0], [10.0, 120.0]],
            colors: vec![
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0, 1.0],
                [0.0, 0.0, 1.0, 0.5],
            ],
        }],
        "{type_name}: the screen's draws"
    );
}

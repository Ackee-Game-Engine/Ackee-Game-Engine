//! The ABI 1.37 check both probes run (Phase 54): gameplay tags, attributes and effects, data
//! tables, smart objects and input contexts from gameplay code.

use std::collections::BTreeMap;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_gameplay::attributes::{AttributeDesc, Attributes};
use ackee_gameplay::smart_objects::{SlotDesc, SmartObject, SmartObjectDesc};
use ackee_platform::{Binding, Input, InputMap, KeyCode};
use ackee_reflect::PropertyValue;
use ackee_scene::gameplay::{self, GameplayAttributes, SmartObjectComponent};
use ackee_script_host::ScriptHost;

const HASTE: &str = "(duration: Timed(10.0), modifiers: [(attribute: \"speed\", value: 2.0), \
                     (attribute: \"speed\", op: Multiply, value: 1.5)], tags: [\"Status.Hasted\"])";
const HIT: &str = "(duration: Instant, modifiers: [(attribute: \"health\", value: -40.0)])";
const WEAPONS: &str = r#"(
    columns: [(name: "damage", type: Float), (name: "label", type: Text)],
    rows: [("rifle", [Float(12.5), Text("Rifle, \"M4\"")]), ("pistol", [Float(6.0), Text("Pistol")])],
)"#;
const CONTEXTS: &str = r#"(
    actions: { "Jump": [Key(Space)] },
    contexts: {
        "Vehicle": (priority: 10, vectors: { "Steer": (x: (negative: [Key(KeyA)], positive: [Key(KeyD)])) }),
    },
)"#;

/// Drives every ABI 1.37 call from `type_name`'s `rule`: an entity with health and speed, two
/// effects over it (the second a prediction the server rejects), a weapons table, a chair
/// turned a quarter round, and a vehicle context. Both probes must report the same numbers, and
/// the numbers the engine's own rules give.
pub fn check_frameworks(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let root = super::workspace_root()
        .join("target/ackee-test-scratch/frameworks")
        .join(type_name.replace('.', "_"));
    let _ = std::fs::remove_dir_all(&root);
    for (path, text) in [
        ("effects/haste.effect.ron", HASTE),
        ("effects/hit.effect.ron", HIT),
        ("tables/weapons.table.ron", WEAPONS),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    gameplay::install(world, &root);
    world.insert_resource(ron::from_str::<InputMap>(CONTEXTS).unwrap());
    // D held from an earlier frame (steering), J pressed on this one (the new jump key).
    let mut input = Input::default();
    input.set_key(KeyCode::KeyD, true);
    input.end_frame();
    input.set_key(KeyCode::KeyJ, true);
    world.insert_resource(input);

    let mut descs = BTreeMap::new();
    descs.insert(
        "health".to_owned(),
        AttributeDesc {
            base: 100.0,
            min: 0.0,
            max: 100.0,
        },
    );
    descs.insert(
        "speed".to_owned(),
        AttributeDesc {
            base: 5.0,
            ..Default::default()
        },
    );
    let entity = world.spawn_bundle((
        ackee_scene::Transform::default(),
        GameplayAttributes {
            attributes: Attributes::new(descs),
            effects: Default::default(),
        },
    ));
    let chair = world.spawn_bundle((
        ackee_scene::Transform {
            translation: Vec3::new(2.0, 0.0, 0.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        SmartObjectComponent(SmartObject::new(SmartObjectDesc {
            tags: vec!["Furniture.Chair".into()],
            slots: vec![SlotDesc {
                tags: vec!["Interaction.Sit".into()],
                offset: [0.0, 0.0, 0.5],
                ..Default::default()
            }],
        })),
    ));

    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "rule", &[])
        .unwrap_or_else(|error| panic!("{type_name}.rule: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    assert_eq!(get("has_status"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("effect_id"), PropertyValue::I32(1), "{type_name}");
    // (5 + 2) × 1.5, in the fixed order, whichever language asks.
    let speed = gameplay::attribute(world, entity, "speed").unwrap();
    assert_eq!(speed, 10.5);
    assert_eq!(get("speed"), PropertyValue::F32(speed), "{type_name}");
    assert_eq!(
        get("health_hit"),
        PropertyValue::F32(50.0),
        "{type_name}: predicted"
    );
    assert_eq!(
        get("health_rolled"),
        PropertyValue::F32(90.0),
        "{type_name}: rolled back"
    );
    assert_eq!(gameplay::attribute(world, entity, "health"), Some(90.0));
    assert!(
        gameplay::has_tag(world, entity, "Status.Hasted"),
        "the effect's tag"
    );
    assert_eq!(get("damage"), PropertyValue::F32(12.5), "{type_name}");
    assert_eq!(get("label_length"), PropertyValue::I32(11), "{type_name}");
    assert_eq!(get("rows"), PropertyValue::I32(2), "{type_name}");
    assert_eq!(get("slots"), PropertyValue::I32(1), "{type_name}");
    assert_eq!(
        get("slot_yaw"),
        PropertyValue::F32(90.0),
        "{type_name}: the chair's turn"
    );
    assert_eq!(get("claimed"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(gameplay::slot_user(world, chair, 0), Some(entity));
    assert_eq!(get("pushed"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("steer"), PropertyValue::F32(1.0), "{type_name}");
    assert_eq!(get("rebound"), PropertyValue::Bool(true), "{type_name}");
    let map = world.resource::<InputMap>().unwrap();
    assert_eq!(
        map.action_bindings(None, "Jump"),
        [Binding::Key(KeyCode::KeyJ)]
    );
    assert_eq!(map.active_contexts(), ["Vehicle"]);
    let _ = std::fs::remove_dir_all(&root);
}

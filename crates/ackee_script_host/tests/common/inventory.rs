//! The reflection v2 scenario for the `Inventory` (Rust) and `CppInventory` (C++) probe
//! components. It records what it observes as text lines, so the two languages can be
//! compared exactly.

use ackee_ecs::{Entity, World};
use ackee_reflect::{FieldFlags, PropertyValue, TypeDesc};
use ackee_scene::format::PropertyLiteral;
use ackee_scene::{EngineComponents, Name, Transform};
use ackee_script_host::ScriptHost;

fn s(text: &str) -> PropertyValue {
    PropertyValue::String(text.into())
}

fn stats(title: &str, health: f32, level: i32, mood: i32) -> PropertyValue {
    PropertyValue::Struct(vec![
        ("health".into(), PropertyValue::F32(health)),
        ("level".into(), PropertyValue::I32(level)),
        ("title".into(), s(title)),
        ("mood".into(), PropertyValue::Enum(mood)),
    ])
}

/// Runs the scenario on the component `type_name` (qualified) and returns the transcript.
pub fn inventory_transcript(
    host: &mut ScriptHost,
    world: &mut World,
    type_name: &str,
) -> Vec<String> {
    let mut out = Vec::new();

    // Descriptions: properties with types and metadata, functions, events.
    for field in host.fields(type_name) {
        let m = &field.meta;
        out.push(format!(
            "field {}: {} flags={:#x} range={:?} step={:?} quantize={:?} tooltip={:?} category={:?} notify={:?}",
            field.name, field.ty, m.flags.0, m.range, m.step, m.quantization, m.tooltip, m.category, m.notify
        ));
        if let TypeDesc::Enum(desc) = &field.ty {
            out.push(format!("  enum {}: {:?}", desc.name, desc.values));
        }
    }
    for function in host.functions(type_name) {
        out.push(format!("function {function} flags={:#x}", function.flags.0));
    }
    for event in host.events(type_name) {
        let params: Vec<String> = event
            .params
            .iter()
            .map(|p| format!("{}: {}", p.name, p.ty))
            .collect();
        out.push(format!("event {}({})", event.name, params.join(", ")));
    }

    // Defaults.
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let dump =
        |host: &ScriptHost, world: &World, entity: Entity, label: &str, out: &mut Vec<String>| {
            for (name, value) in host.properties(world, entity, type_name) {
                out.push(format!("{label} {name} = {value}"));
            }
        };
    dump(host, world, entity, "default", &mut out);

    // Writing every kind of value from the engine.
    let set = |host: &ScriptHost, world: &mut World, name: &str, value: PropertyValue| {
        host.set_property(world, entity, type_name, name, value)
            .map_err(|e| e.to_string())
    };
    set(host, world, "owner", s("Ackee")).unwrap();
    set(
        host,
        world,
        "icon",
        PropertyValue::Asset("textures/gold.png".into()),
    )
    .unwrap();
    set(
        host,
        world,
        "items",
        PropertyValue::Array(vec![
            s("bow"),
            s(""),
            s("a much longer item name than any buffer"),
        ]),
    )
    .unwrap();
    set(
        host,
        world,
        "counts",
        PropertyValue::Array(vec![
            PropertyValue::I32(4),
            PropertyValue::I32(5),
            PropertyValue::I32(6),
        ]),
    )
    .unwrap();
    set(host, world, "mood", PropertyValue::Enum(7)).unwrap();
    set(host, world, "stats", stats("Hero", 80.5, 9, 3)).unwrap();
    set(
        host,
        world,
        "history",
        PropertyValue::Array(vec![stats("Past", 1.0, 2, 0), stats("Older", 3.0, 4, 7)]),
    )
    .unwrap();
    set(
        host,
        world,
        "slots",
        PropertyValue::Array(vec![PropertyValue::U32(9); 3]),
    )
    .unwrap();
    set(
        host,
        world,
        "tint",
        PropertyValue::Color([0.25, 0.5, 0.75, 1.0]),
    )
    .unwrap();
    set(
        host,
        world,
        "target",
        PropertyValue::Entity(entity.to_bits()),
    )
    .unwrap();
    out.push(format!(
        "invalid enum: {:?}",
        set(host, world, "mood", PropertyValue::Enum(4)).is_err()
    ));
    out.push(format!(
        "wrong fixed length: {:?}",
        set(host, world, "slots", PropertyValue::Array(vec![])).is_err()
    ));
    out.push(format!(
        "wrong element: {:?}",
        set(
            host,
            world,
            "items",
            PropertyValue::Array(vec![PropertyValue::I32(1)])
        )
        .is_err()
    ));
    dump(host, world, entity, "set", &mut out);

    // Scenes and saves: every property that can be stored survives a round trip through
    // the scene literal form into a fresh object.
    let copy = world.spawn_bundle(Transform::default());
    host.add_script(world, copy, type_name).unwrap();
    let fields = host.fields(type_name);
    for (name, value) in host.properties(world, entity, type_name) {
        let field = fields.iter().find(|f| f.name == name).unwrap();
        if field.meta.flags.contains(FieldFlags::TRANSIENT) {
            continue;
        }
        match PropertyLiteral::from_value(&value, &field.ty) {
            Some(literal) => {
                let back = literal.to_value(&field.ty).expect("literal converts back");
                host.set_property(world, copy, type_name, &name, back)
                    .unwrap();
            }
            None => out.push(format!("not stored in scenes: {name}")),
        }
    }
    for (name, value) in host.properties(world, copy, type_name) {
        if name == "target" {
            continue;
        }
        let original = host.get_property(world, entity, type_name, &name).unwrap();
        if value != original {
            out.push(format!("scene copy differs: {name}: {value} != {original}"));
        }
    }

    // Functions called by the engine, with events.
    let call =
        |host: &mut ScriptHost, world: &mut World, function: &str, args: &[PropertyValue]| {
            match host.call_function(world, entity, type_name, function, args) {
                Ok(result) => format!("call {function} -> {result:?}"),
                Err(error) => format!("call {function} failed: {error}"),
            }
        };
    let _ = host.take_events();
    out.push(call(
        host,
        world,
        "add_item",
        &[s("shield"), PropertyValue::I32(2)],
    ));
    out.push(call(host, world, "total", &[]));
    out.push(call(host, world, "set_mood", &[PropertyValue::Enum(3)]));
    out.push(call(host, world, "on_mood", &[]));
    out.push(call(
        host,
        world,
        "aim",
        &[
            PropertyValue::Entity(copy.to_bits()),
            PropertyValue::F64(2.0),
            PropertyValue::Vec3([1.0, -2.0, 0.5]),
        ],
    ));
    out.push(call(host, world, "total", &[PropertyValue::I32(1)]));
    out.push(call(
        host,
        world,
        "add_item",
        &[PropertyValue::I32(1), PropertyValue::I32(2)],
    ));
    out.push(call(host, world, "set_mood", &[PropertyValue::Enum(5)]));
    out.push(call(host, world, "nope", &[]));
    for event in host.take_events() {
        assert_eq!(event.entity, entity);
        assert_eq!(event.component, type_name);
        out.push(format!("event {} {:?}", event.name, event.args));
    }
    dump(host, world, entity, "after calls", &mut out);
    let target = host.get_property(world, entity, type_name, "target");
    out.push(format!(
        "aim stored the target: {}",
        target == Some(PropertyValue::Entity(copy.to_bits()))
    ));

    // Engine functions reading and writing another component's fields.
    set_on(host, world, copy, "owner", s("Mirror"));
    set_on(host, world, copy, "gold", PropertyValue::I64(-1));
    out.push(call(
        host,
        world,
        "copy_owner_from",
        &[PropertyValue::Entity(copy.to_bits()), s(type_name)],
    ));
    out.push(format!(
        "copied: owner={:?} copy gold={:?}",
        host.get_property(world, entity, type_name, "owner"),
        host.get_property(world, copy, type_name, "gold")
    ));

    // Engine components through the same calls: `Transform` and `Name` from the registry.
    if world.resource::<EngineComponents>().is_none() {
        world.insert_resource(EngineComponents::with_scene_components());
    }
    world.insert(copy, Name("Crate".into())).unwrap();
    world.get_mut::<Transform>(copy).unwrap().translation.y = 1.0;
    out.push(call(
        host,
        world,
        "lift",
        &[
            PropertyValue::Entity(copy.to_bits()),
            PropertyValue::F32(2.5),
        ],
    ));
    out.push(format!(
        "lifted to {:?}",
        world.get::<Transform>(copy).unwrap().translation
    ));
    let bare = world.spawn();
    out.push(call(
        host,
        world,
        "lift",
        &[
            PropertyValue::Entity(bare.to_bits()),
            PropertyValue::F32(1.0),
        ],
    ));

    host.despawn(world, entity);
    host.despawn(world, copy);
    // Type names differ between the languages; everything else must not.
    out.iter()
        .map(|line| line.replace(type_name, "<type>"))
        .collect()
}

fn set_on(host: &ScriptHost, world: &mut World, entity: Entity, name: &str, value: PropertyValue) {
    let type_name = host
        .type_names()
        .into_iter()
        .find(|t| host.has_script(world, entity, t))
        .expect("the entity has a script");
    host.set_property(world, entity, &type_name, name, value)
        .unwrap();
}

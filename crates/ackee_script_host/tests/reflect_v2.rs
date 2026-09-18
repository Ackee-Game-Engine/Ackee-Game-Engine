//! Reflection v2 (ABI 1.4) with real modules: every property type and its metadata,
//! functions, events and field access, identical in Rust and C++, across hot reloads and
//! between the languages.
//!
//! The C++ half is skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

mod common;

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

const RUST: &str = "probe_rust.Inventory";

fn rust_transcript() -> Vec<String> {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, common::probe_rust("a"))
        .unwrap();
    let transcript = common::inventory_transcript(&mut host, &mut world, RUST);
    host.unload_all(&mut world);
    transcript
}

#[test]
fn rust_inventory_reflects_every_value_kind() {
    let transcript = rust_transcript();
    let has = |line: &str| {
        assert!(
            transcript.iter().any(|l| l == line),
            "missing `{line}` in:\n{}",
            transcript.join("\n")
        );
    };
    has(
        r#"field owner: string flags=0x0 range=None step=None quantize=None tooltip=Some("Who owns it") category=Some("Identity") notify=None"#,
    );
    has(
        r#"field mood: Mood flags=0x3 range=None step=None quantize=None tooltip=None category=None notify=Some("on_mood")"#,
    );
    has(r#"  enum Mood: [("Calm", 0), ("Angry", 3), ("Sleepy", 7)]"#);
    has(
        "field history: array<Stats> flags=0x0 range=None step=None quantize=None tooltip=None category=None notify=None",
    );
    has(
        "field slots: u32[3] flags=0x0 range=None step=None quantize=None tooltip=None category=None notify=None",
    );
    has(
        "field velocity: vec3 flags=0x0 range=None step=None quantize=Some(Quantization { min: -10.0, max: 10.0, bits: 12 }) tooltip=None category=None notify=None",
    );
    has("function add_item(name: string, count: i32) -> i32 flags=0x2");
    has("function aim(target: entity, scale: f64, direction: vec3) -> vec3 flags=0x24");
    has("event item_added(name: string, count: i32)");
    has(r#"default stats = {health: 100, level: 1, title: "Rookie", mood: 0}"#);
    has("invalid enum: true");
    has(r#"set items = ["bow", "", "a much longer item name than any buffer"]"#);
    has("not stored in scenes: target");
    has("call add_item -> Some(I32(4))");
    has("call total -> Some(I32(17))");
    has("call set_mood -> Some(Enum(7))");
    has("call aim -> Some(Vec3([2.0, -4.0, 1.0]))");
    has("call total failed: `total` takes 0 argument(s), got 1");
    has(r#"event item_added [String("shield"), I32(2)]"#);
    has("event mood_changed [Enum(3)]");
    has("after calls notified = true");
    has("aim stored the target: true");
    has("call copy_owner_from -> Some(Bool(true))");
    has(r#"copied: owner=Some(String("Mirror")) copy gold=Some(I64(250))"#);
    has("function lift(other: entity, height: f32) -> i32 flags=0x0");
    has("call lift -> Some(I32(5))");
    has("lifted to Vec3(0.0, 3.5, 0.0)");
    has("call lift -> Some(I32(-1))");
    assert!(
        !transcript
            .iter()
            .any(|l| l.starts_with("scene copy differs")),
        "{transcript:#?}"
    );
}

#[test]
fn cpp_inventory_matches_rust_line_for_line() {
    let Some(bin) = common::probe_cpp_bin() else {
        return;
    };
    let rust = rust_transcript();
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, common::module_path(&bin, target))
            .unwrap();
        let cpp =
            common::inventory_transcript(&mut host, &mut world, &format!("{target}.CppInventory"));
        host.unload_all(&mut world);
        for (i, (r, c)) in rust.iter().zip(&cpp).enumerate() {
            assert_eq!(r, c, "{target}, line {i}");
        }
        assert_eq!(rust.len(), cpp.len(), "{target}");
    }
}

#[test]
fn rust_and_cpp_components_call_each_other() {
    let Some(bin) = common::probe_cpp_bin() else {
        return;
    };
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, common::probe_rust("a"))
        .unwrap();
    host.load_module(&mut world, common::module_path(&bin, "probe_cpp20"))
        .unwrap();
    let cpp_type = "probe_cpp20.CppInventory";
    let rust = world.spawn_bundle(Transform::default());
    let cpp = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, rust, RUST).unwrap();
    host.add_script(&mut world, cpp, cpp_type).unwrap();
    host.set_property(
        &mut world,
        cpp,
        cpp_type,
        "counts",
        PropertyValue::Array(vec![PropertyValue::I32(20), PropertyValue::I32(22)]),
    )
    .unwrap();
    host.set_property(
        &mut world,
        rust,
        RUST,
        "owner",
        PropertyValue::String("Ferris".into()),
    )
    .unwrap();

    // Rust calls C++ (by short type name) and C++ calls Rust.
    let from_rust = host
        .call_function(
            &mut world,
            rust,
            RUST,
            "total_of",
            &[
                PropertyValue::Entity(cpp.to_bits()),
                PropertyValue::String("CppInventory".into()),
            ],
        )
        .unwrap();
    assert_eq!(from_rust, Some(PropertyValue::I32(42)));
    let from_cpp = host
        .call_function(
            &mut world,
            cpp,
            cpp_type,
            "total_of",
            &[
                PropertyValue::Entity(rust.to_bits()),
                PropertyValue::String("Inventory".into()),
            ],
        )
        .unwrap();
    assert_eq!(from_cpp, Some(PropertyValue::I32(1)));

    // C++ reads a Rust string field and writes a Rust integer field through the engine.
    let copied = host
        .call_function(
            &mut world,
            cpp,
            cpp_type,
            "copy_owner_from",
            &[
                PropertyValue::Entity(rust.to_bits()),
                PropertyValue::String(RUST.into()),
            ],
        )
        .unwrap();
    assert_eq!(copied, Some(PropertyValue::Bool(true)));
    assert_eq!(
        host.get_property(&world, cpp, cpp_type, "owner"),
        Some(PropertyValue::String("Ferris".into()))
    );

    // A component can't call itself through the engine while it is running.
    let own = host
        .call_function(
            &mut world,
            cpp,
            cpp_type,
            "total_of",
            &[
                PropertyValue::Entity(cpp.to_bits()),
                PropertyValue::String(cpp_type.into()),
            ],
        )
        .unwrap();
    assert_eq!(own, Some(PropertyValue::I32(-1)));

    // Engine subscribers see events from both languages.
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = seen.clone();
    host.subscribe("item_added", move |event| {
        sink.lock()
            .unwrap()
            .push((event.component.clone(), event.args.clone()));
    });
    for (entity, ty) in [(rust, RUST), (cpp, cpp_type)] {
        host.call_function(
            &mut world,
            entity,
            ty,
            "add_item",
            &[PropertyValue::String("gem".into()), PropertyValue::I32(3)],
        )
        .unwrap();
    }
    let args = vec![PropertyValue::String("gem".into()), PropertyValue::I32(3)];
    assert_eq!(
        *seen.lock().unwrap(),
        [(RUST.to_owned(), args.clone()), (cpp_type.to_owned(), args)]
    );
    host.unload_all(&mut world);
}

/// Strings, arrays, enums and structs survive a hot reload in both languages.
#[test]
fn rich_properties_survive_hot_reload() {
    let values = [
        ("owner", PropertyValue::String("kept".into())),
        (
            "items",
            PropertyValue::Array(vec![
                PropertyValue::String("a".into()),
                PropertyValue::String("b".into()),
            ]),
        ),
        ("mood", PropertyValue::Enum(7)),
        (
            "stats",
            PropertyValue::Struct(vec![
                ("health".into(), PropertyValue::F32(5.0)),
                ("level".into(), PropertyValue::I32(2)),
                ("title".into(), PropertyValue::String("Kept".into())),
                ("mood".into(), PropertyValue::Enum(3)),
            ]),
        ),
    ];
    let mut cases = vec![(
        common::probe_rust("a"),
        common::probe_rust("b"),
        RUST.to_owned(),
        "rust",
    )];
    if let Some(bin) = common::probe_cpp_bin() {
        cases.push((
            common::module_path(&bin, "probe_cpp20"),
            common::module_path(&bin, "probe_cpp20_b"),
            "probe_cpp20.CppInventory".to_owned(),
            "cpp",
        ));
    }
    for (a, b, ty, label) in cases {
        let dir = common::scratch_dir(&format!("reflect_v2_reload_{label}"));
        let module = dir.join(a.file_name().unwrap());
        common::copy(&a, &module);
        let mut world = World::new();
        let mut host = ScriptHost::new();
        let id = host.load_module(&mut world, &module).unwrap();
        let entity = world.spawn_bundle(Transform::default());
        host.add_script(&mut world, entity, &ty).unwrap();
        for (name, value) in &values {
            host.set_property(&mut world, entity, &ty, name, value.clone())
                .unwrap();
        }
        common::copy(&b, &module);
        host.reload_module(&mut world, id).unwrap();
        for (name, value) in &values {
            assert_eq!(
                host.get_property(&world, entity, &ty, name).as_ref(),
                Some(value),
                "{label}: {name}"
            );
        }
        host.unload_all(&mut world);
    }
}

#[test]
fn engine_functions_share_the_registry() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let names: Vec<String> = host
        .native_functions()
        .iter()
        .map(|f| f.to_string())
        .collect();
    assert!(
        names.contains(&"find_entity(name: string) -> entity".to_owned()),
        "{names:?}"
    );
    assert!(names.contains(&"set_global(name: string, value: f64)".to_owned()));
    host.call_native(
        &mut world,
        "set_global",
        &[
            PropertyValue::String("score".into()),
            PropertyValue::F64(12.0),
        ],
    )
    .unwrap();
    assert_eq!(
        host.call_native(
            &mut world,
            "global",
            &[PropertyValue::String("score".into())]
        )
        .unwrap(),
        Some(PropertyValue::F64(12.0))
    );
    let named = world.spawn_bundle((Transform::default(), ackee_scene::Name("Target".into())));
    assert_eq!(
        host.call_native(
            &mut world,
            "find_entity",
            &[PropertyValue::String("Target".into())]
        )
        .unwrap(),
        Some(PropertyValue::Entity(named.to_bits()))
    );
    assert!(host.call_native(&mut world, "global", &[]).is_err());
    assert!(host.call_native(&mut world, "nope", &[]).is_err());
}

/// ABI 1.10: a module library is loaded once per process, but its components live in worlds, so
/// a module keeping state per world (an Orchestrate program's runtime, a connection, a pool)
/// needs to tell them apart. The engine gives each world an id that is unique in the process,
/// never reused, and stable for the world's life.
#[test]
fn modules_can_tell_which_world_a_callback_belongs_to() {
    fn world_id(host: &mut ScriptHost, world: &mut World, entity: ackee_ecs::Entity) -> i64 {
        match host
            .call_function(world, entity, RUST, "world_id_of", &[])
            .unwrap()
        {
            Some(PropertyValue::I64(id)) => id,
            other => panic!("world_id returned {other:?}"),
        }
    }

    let mut world_a = World::new();
    let mut host_a = ScriptHost::new();
    host_a
        .load_module(&mut world_a, common::probe_rust("a"))
        .unwrap();
    let entity_a = world_a.spawn_bundle(Transform::default());
    host_a.add_script(&mut world_a, entity_a, RUST).unwrap();

    let mut world_b = World::new();
    let mut host_b = ScriptHost::new();
    host_b
        .load_module(&mut world_b, common::probe_rust("a"))
        .unwrap();
    let entity_b = world_b.spawn_bundle(Transform::default());
    host_b.add_script(&mut world_b, entity_b, RUST).unwrap();

    let a = world_id(&mut host_a, &mut world_a, entity_a);
    let b = world_id(&mut host_b, &mut world_b, entity_b);
    assert_ne!(a, b, "two worlds must not look like one to a module");
    assert_ne!(a, 0, "a real callback always has a world");

    // The id belongs to the world, not the call: asking again gives the same answer, and the
    // engine's own view of it agrees with what the module sees.
    assert_eq!(world_id(&mut host_a, &mut world_a, entity_a), a);
    assert_eq!(a as u64, host_a.world_id());
    assert_eq!(b as u64, host_b.world_id());

    host_a.unload_all(&mut world_a);
    host_b.unload_all(&mut world_b);
}

//! The ABI 1.47 check both probes run (Phase 66): components required and observed through
//! the host and the engine's bridge, and observers' functions called at the host's next update
//! or fixed update.

use std::sync::{Arc, Mutex};

use ackee_ecs::{Component, ComponentId, Entity, RequireFn, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{ReactivityApi, ScriptHost};

/// An engine component a requirement cannot add (it has nothing worth defaulting).
#[derive(Debug, Default, PartialEq)]
struct Ward;
impl Component for Ward {}

/// An engine component a requirement adds with its defaults.
#[derive(Debug, Default, PartialEq)]
struct Shield;
impl Component for Shield {}

/// A bridge that knows `Ward` and `Shield` and writes down each `Shield` it adds.
#[derive(Debug, Clone, Default)]
struct Recorded {
    calls: Arc<Mutex<Vec<String>>>,
}

impl ReactivityApi for Recorded {
    fn component(&self, world: &mut World, name: &str) -> Option<ComponentId> {
        match name {
            "Ward" => Some(world.register_component::<Ward>()),
            "Shield" => Some(world.register_component::<Shield>()),
            _ => None,
        }
    }

    fn inserter(&self, name: &str) -> Option<RequireFn> {
        if name != "Shield" {
            return None;
        }
        let calls = self.calls.clone();
        let insert: RequireFn = Arc::new(move |world: &mut World, entity: Entity| {
            calls.lock().unwrap().push("insert Shield".to_owned());
            let _ = world.insert(entity, Shield);
        });
        Some(insert)
    }
}

/// `type_name`'s `play` makes every 1.47 call; both probes must report the same, and their
/// observers must be called the same.
pub fn check_reactivity(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let recorded = Recorded::default();
    host.set_reactivity_api(Some(Box::new(recorded.clone())));
    let hero = world.spawn_bundle((Transform::default(),));
    let entity = world.spawn_bundle((Transform::default(),));
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(
        world,
        entity,
        type_name,
        "play",
        &[PropertyValue::Entity(hero.to_bits())],
    )
    .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let expected = [
        ("required", PropertyValue::Bool(true)),
        ("chained", PropertyValue::Bool(true)),
        ("itself", PropertyValue::Bool(false)),
        ("unknown", PropertyValue::Bool(false)),
        ("added", PropertyValue::Bool(true)),
        ("removed", PropertyValue::Bool(true)),
        ("event", PropertyValue::Bool(true)),
        ("no_function", PropertyValue::Bool(true)),
        ("no_subject", PropertyValue::Bool(true)),
        ("elsewhere", PropertyValue::Bool(true)),
        ("stopped", PropertyValue::Bool(true)),
        ("stale", PropertyValue::Bool(true)),
        ("triggered", PropertyValue::Bool(true)),
        ("unnamed", PropertyValue::Bool(false)),
        ("seen", PropertyValue::I32(0)),
        ("heard", PropertyValue::I32(0)),
        ("lost", PropertyValue::I32(0)),
    ];
    for (name, value) in expected {
        assert_eq!(get(host, world, name), value, "{type_name}.{name}");
    }
    // Added, removed and the event; the changed one was stopped.
    assert_eq!(world.observer_count(), 3, "{type_name}");

    // A ward brings a shield (the bridge's), and the shield this component (the module's), at
    // once.
    world.insert(hero, Ward).unwrap();
    assert!(world.has::<Shield>(hero), "{type_name}: the shield came");
    assert!(
        host.has_script(world, hero, type_name),
        "{type_name}: the shield brought the component"
    );
    assert_eq!(
        get(host, world, "seen"),
        PropertyValue::I32(0),
        "{type_name}"
    );

    // The stage ends: the event (triggered first) and the shield's arrival are observed, and
    // the host calls the functions at its next update.
    world.apply_commands();
    assert_eq!(
        get(host, world, "heard"),
        PropertyValue::I32(0),
        "{type_name}"
    );
    host.update(world, 0.1);
    assert_eq!(
        get(host, world, "heard"),
        PropertyValue::I32(1),
        "{type_name}.heard"
    );
    assert_eq!(
        get(host, world, "seen"),
        PropertyValue::I32(1),
        "{type_name}.seen"
    );
    assert_eq!(
        get(host, world, "subject"),
        PropertyValue::Entity(hero.to_bits()),
        "{type_name}.subject"
    );

    // A removal is observed at once, while the shield is still there, and called at the next
    // fixed update.
    assert!(world.remove::<Shield>(hero).is_some());
    assert_eq!(
        get(host, world, "lost"),
        PropertyValue::I32(0),
        "{type_name}"
    );
    host.fixed_update(world, 0.02);
    assert_eq!(
        get(host, world, "lost"),
        PropertyValue::I32(1),
        "{type_name}.lost"
    );
    assert_eq!(
        get(host, world, "seen"),
        PropertyValue::I32(1),
        "{type_name}: once"
    );
    assert_eq!(
        get(host, world, "heard"),
        PropertyValue::I32(1),
        "{type_name}: once"
    );

    // The observers end with their entity.
    assert!(host.despawn(world, entity));
    assert_eq!(world.observer_count(), 0, "{type_name}");
    assert_eq!(
        *recorded.calls.lock().unwrap(),
        ["insert Shield"],
        "{type_name}"
    );
    host.set_reactivity_api(None);
}

/// Unloads the modules after [`check_reactivity`]: what their gameplay declared a component
/// requires ends with them, an engine component's requirement as well as the one that made a
/// module component.
pub fn check_requirements_end_with_modules(host: &mut ScriptHost, world: &mut World) {
    let (ward, shield) = (
        world.register_component::<Ward>(),
        world.register_component::<Shield>(),
    );
    assert_eq!(world.requirements(ward), vec![shield], "declared by play");
    assert_eq!(
        world.requirements(shield).len(),
        1,
        "the module's component"
    );
    host.unload_all(world);
    assert!(world.requirements(ward).is_empty());
    assert!(world.requirements(shield).is_empty());
    let entity = world.spawn_bundle((Transform::default(),));
    world.insert(entity, Ward).unwrap();
    assert!(!world.has::<Shield>(entity), "nothing is required any more");
}

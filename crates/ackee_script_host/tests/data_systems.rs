//! Phase 26 end to end through the script host: data components, a module resource, systems,
//! commands, behaviours reaching data by type, and a hot reload that changes a layout.
//!
//! The same checks run against `data_rust` and `data_cpp` (at each C++ standard the compiler
//! builds), which declare the same types and systems. The host hands its systems to whatever
//! schedule the world has through `ExternalSystems`; here a small runner stands in for the
//! engine's, running a stage's systems in their declared order with their own change ticks (the
//! engine's own schedule is tested in `ackee_engine`).

mod common;

use std::collections::HashMap;
use std::path::PathBuf;

use ackee_ecs::{Entity, ExternalBody, ExternalSystems, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_scene::rules_file::RulesFile;
use ackee_script_api::{ACKEE_OBSERVE_ADDED, ACKEE_OBSERVE_REMOVED};
use ackee_script_host::ScriptHost;

/// Runs a stage of the world's external systems in an order that honours their `before` and
/// `after` among themselves, each with its own last-run tick, as the engine's schedule would.
#[derive(Default)]
struct Runner {
    last: HashMap<String, u64>,
}

impl Runner {
    fn run(&mut self, world: &mut World, stage: usize) {
        let systems: Vec<_> = world
            .resource::<ExternalSystems>()
            .map(|e| {
                e.systems()
                    .iter()
                    .filter(|s| s.stage == stage)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let mut order: Vec<usize> = Vec::new();
        let mut placed = vec![false; systems.len()];
        while order.len() < systems.len() {
            let before = order.len();
            for i in 0..systems.len() {
                if placed[i] {
                    continue;
                }
                let blocked = (0..systems.len()).any(|j| {
                    !placed[j]
                        && j != i
                        && (systems[i].after.contains(&systems[j].label)
                            || systems[j].before.contains(&systems[i].label))
                });
                if !blocked {
                    placed[i] = true;
                    order.push(i);
                }
            }
            assert!(
                order.len() > before,
                "an ordering cycle among the module's systems"
            );
        }
        for i in order {
            let system = &systems[i];
            let tick = world.change_tick();
            world.set_last_change_tick(self.last.get(&system.label).copied().unwrap_or(0));
            match &system.body {
                ExternalBody::Parallel(run) => {
                    let access = system.access.clone();
                    let mut queue = {
                        let mut view = world.system_view(&access, &system.label);
                        run(&mut view);
                        view.take_commands()
                    };
                    queue.apply(world);
                }
                ExternalBody::Exclusive(run) => run(world),
            }
            world.apply_commands();
            self.last.insert(system.label.clone(), tick);
            world.increment_change_tick();
        }
    }
}

/// One of the modules that declare the same data and systems.
#[derive(Clone, Debug)]
struct Lang {
    path: PathBuf,
    /// The module's name, which prefixes its types and systems.
    name: &'static str,
}

impl Lang {
    fn q(&self, short: &str) -> String {
        format!("{}.{short}", self.name)
    }
}

fn rust() -> Lang {
    Lang {
        path: common::data_rust("a"),
        name: "data_rust",
    }
}

/// The C++ module at each standard the compiler builds; none without CMake (unless
/// `ACKEE_REQUIRE_CPP` makes that a failure).
fn cpps() -> Vec<Lang> {
    let Some(bin) = common::data_cpp_bin() else {
        return Vec::new();
    };
    ["data_cpp20", "data_cpp23", "data_cpp26"]
        .into_iter()
        .map(|name| Lang {
            path: bin.join(format!("{name}{}", std::env::consts::DLL_SUFFIX)),
            name,
        })
        .filter(|lang| lang.path.is_file())
        .collect()
}

/// `check` against the Rust module and every C++ build.
fn both(check: impl Fn(&Lang)) {
    check(&rust());
    for lang in cpps() {
        check(&lang);
    }
}

/// A stand-in for the engine's crowd agent (Phase 67a): the ABI's layout, which the engine
/// registers as the query term `CrowdAgent`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct FakeAgent(ackee_script_api::AckeeCrowdAgentData);

impl ackee_ecs::Component for FakeAgent {}

/// What the engine does for its crowd agents, for a host without the engine.
fn add_crowd_agent_term(host: &mut ScriptHost) {
    host.add_engine_term(ackee_script_host::EngineTerm {
        name: "CrowdAgent",
        writable: true,
        insertable: false,
        size: size_of::<FakeAgent>(),
        register: |world| world.register_component::<FakeAgent>(),
        lookup: |world| world.component_id::<FakeAgent>(),
        fields: &[],
    });
}

fn world_with_module(lang: &Lang) -> World {
    let mut world = World::new();
    world.insert_resource(ackee_core::Time::default());
    world.insert_resource(ackee_core::FixedTime::default());
    let mut host = ScriptHost::new();
    add_crowd_agent_term(&mut host);
    host.load_module(&mut world, &lang.path)
        .unwrap_or_else(|e| panic!("{} loads: {e}", lang.name));
    world.insert_resource(host);
    world
}

fn host(world: &World) -> &ScriptHost {
    world
        .resource::<ScriptHost>()
        .expect("the host is in the world")
}

fn update(world: &mut World, runner: &mut Runner, dt: f32) {
    world
        .resource_mut::<ackee_core::Time>()
        .unwrap()
        .update_with_delta(std::time::Duration::from_secs_f32(dt));
    world.resource_scope::<ScriptHost, _>(|world, host| host.update(world, dt));
    runner.run(world, 2);
    runner.run(world, 3);
}

fn f32_of(value: Option<PropertyValue>) -> f32 {
    match value {
        Some(PropertyValue::F32(v)) => v,
        other => panic!("not an f32: {other:?}"),
    }
}

#[test]
fn a_module_declares_data_resources_and_systems() {
    both(check_declarations);
}

fn check_declarations(lang: &Lang) {
    let world = world_with_module(lang);
    let host = host(&world);
    let q = |s: &str| lang.q(s);
    assert_eq!(
        host.data_type_names(),
        [
            "Charge", "Health", "Lifetime", "Pulse", "Spawner", "Target", "Velocity"
        ]
        .map(q),
        "{lang:?}"
    );
    assert_eq!(host.resource_names(), [q("Heard"), q("Tally"), q("Totals")]);
    assert!(host.resource_persistent(&q("Totals")) && !host.resource_persistent(&q("Tally")));
    // Data components are component types like any other: scenes and the inspector name them.
    let names = host.type_names();
    assert!(names.contains(&q("Health")));
    assert!(names.contains(&q("Medic")));
    assert!(host.is_data_type(&q("Health")));
    assert!(!host.is_data_type(&q("Medic")));

    let systems = host.systems();
    let labels: Vec<_> = systems.iter().map(|s| s.label.clone()).collect();
    assert_eq!(
        labels,
        [
            "cap",
            "capped",
            "census",
            "count",
            "decay",
            "expire",
            "integrate",
            "on_beat",
            "on_echo",
            "on_fresh",
            "on_gone",
            "on_ping",
            "regroup",
            "spawn_children"
        ]
        .map(q),
        "systems in name order whatever order the module declared them"
    );
    let find = |name: &str| systems.iter().find(|s| s.label == q(name)).unwrap();
    let decay = find("decay");
    assert!(decay.parallel && !decay.main_thread);
    assert_eq!(decay.queries, [vec!["write Health".to_owned()]]);
    let count = find("count");
    assert_eq!(count.after, [q("decay")]);
    assert_eq!(count.resources, [format!("write {}", q("Tally"))]);
    assert_eq!(
        count.queries,
        [vec!["changed Health".to_owned()]],
        "an `Entity` term fetches nothing"
    );
    assert!(find("spawn_children").commands);
    assert!(find("census").main_thread);
    assert_eq!(find("integrate").stage, "FixedUpdate");
    assert_eq!(
        find("integrate").queries,
        [vec![
            "write Transform".to_owned(),
            "read Velocity".to_owned()
        ]]
    );
    assert_eq!(
        find("cap").queries,
        [vec!["write (marked) Charge".to_owned()]]
    );
    assert_eq!(
        find("regroup").queries,
        [vec!["write CrowdAgent".to_owned()]]
    );
    assert_eq!(
        world.resource::<ExternalSystems>().unwrap().systems().len(),
        14
    );
    // The triggers (ABI 1.58), and none for a system that runs every time.
    let trigger = |name: &str| find(name).trigger.clone();
    assert_eq!(trigger("on_ping"), "event ping");
    assert_eq!(trigger("on_fresh"), "added Pulse");
    assert_eq!(trigger("on_beat"), "changed Pulse");
    assert_eq!(trigger("on_gone"), "removed Pulse");
    assert_eq!(trigger("decay"), "");
    // The replicated flag on `Health.max` came through (a property option in Rust, an
    // `ACKEE_DATA_FIELD` in C++).
    let max = host
        .fields(&q("Health"))
        .into_iter()
        .find(|f| f.name == "max")
        .unwrap();
    assert!(
        max.meta
            .flags
            .contains(ackee_reflect::FieldFlags::REPLICATED)
    );
}

#[test]
fn data_starts_as_its_defaults_and_is_reflected_by_name() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let entity = world.spawn();
        let health = lang.q("Health");
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.add_script(world, entity, &health).unwrap();
            host.add_script(world, entity, &lang.q("Velocity")).unwrap();
            assert_eq!(
                f32_of(host.get_property(world, entity, &health, "hp")),
                100.0
            );
            host.set_property(world, entity, &health, "hp", PropertyValue::F32(40.0))
                .unwrap();
            assert_eq!(
                f32_of(host.get_property(world, entity, &health, "hp")),
                40.0
            );
            let fields: Vec<_> = host.fields(&health).into_iter().map(|f| f.name).collect();
            assert_eq!(fields, ["hp", "max"]);
            assert_eq!(
                host.scripts_on(world, entity),
                [health.clone(), lang.q("Velocity")]
            );
        });
        // Stored in its own column: a component named as the type, the size of the data.
        let id = world.component_id_by_name(&health).unwrap();
        assert_eq!(world.component_descriptor(id).unwrap().layout().size(), 8);
    });
    // A short name only one module uses resolves too.
    let world = world_with_module(&rust());
    assert_eq!(
        host(&world).resolve_type("Velocity").unwrap(),
        "data_rust.Velocity"
    );
}

#[test]
fn systems_move_change_count_spawn_and_despawn() {
    both(check_systems);
}

fn check_systems(lang: &Lang) {
    let mut world = world_with_module(lang);
    let mut runner = Runner::default();
    let (health, velocity, spawner_ty, target) = (
        lang.q("Health"),
        lang.q("Velocity"),
        lang.q("Spawner"),
        lang.q("Target"),
    );
    let hp = |world: &World, e: Entity| f32_of(host(world).get_property(world, e, &health, "hp"));

    let mover = world.spawn_bundle(Transform::default());
    let spawner = world.spawn();
    let healthy: Vec<Entity> = (0..3000).map(|_| world.spawn()).collect();
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.add_script(world, mover, &velocity).unwrap();
        host.set_property(
            world,
            mover,
            &velocity,
            "value",
            PropertyValue::Vec3([2.0, 0.0, 0.0]),
        )
        .unwrap();
        host.add_script(world, spawner, &spawner_ty).unwrap();
        host.set_property(
            world,
            spawner,
            &spawner_ty,
            "remaining",
            PropertyValue::U32(2),
        )
        .unwrap();
        for &e in &healthy {
            host.add_script(world, e, &health).unwrap();
        }
    });

    // The fixed step moves the mover.
    let step = world
        .resource::<ackee_core::FixedTime>()
        .unwrap()
        .step_secs();
    runner.run(&mut world, 1);
    let moved = world.get::<Transform>(mover).unwrap().translation.x;
    assert!(
        (moved - 2.0 * step).abs() < 1e-6,
        "{}: moved {moved}",
        lang.name
    );

    // A frame: the parallel `decay` runs down all 3000 healths over several pieces, `count`
    // sees each one changed, and the spawner queues two entities. (The clock clamps a frame to
    // 0.25 s, so that is the frame.)
    let dt = 0.25;
    update(&mut world, &mut runner, dt);
    let wrong = healthy
        .iter()
        .filter(|&&e| (hp(&world, e) - 99.75).abs() >= 1e-5)
        .count();
    assert_eq!(wrong, 0, "{}", lang.name);
    let tally = host(&world).resource_properties(&world, &lang.q("Tally"));
    // 3000 decayed, and the child `spawn_children` made before `count` ran (nothing orders the
    // two, and the runner put the spawner first), whose new `Health` counts as changed.
    assert_eq!(
        tally[0],
        ("changed".into(), PropertyValue::U32(3001)),
        "{}",
        lang.name
    );
    assert_eq!(tally[1], ("spawned".into(), PropertyValue::U32(2)));

    // The child targets the spawner, and the second spawn targets the child: a placeholder
    // inside a value, made the real entity when the queue was applied.
    let host_ref = host(&world);
    let target_id = world.component_id_by_name(&target).unwrap();
    let targets: Vec<(Entity, Entity)> = world
        .entities_with(target_id)
        .into_iter()
        .map(
            |e| match host_ref.get_property(&world, e, &target, "entity") {
                Some(PropertyValue::Entity(bits)) => (e, Entity::from_bits(bits)),
                other => panic!("{other:?}"),
            },
        )
        .collect();
    assert_eq!(targets.len(), 2, "{}", lang.name);
    let child = targets
        .iter()
        .find(|(_, t)| *t == spawner)
        .expect("a child targets its spawner")
        .0;
    assert!(
        targets.iter().any(|(_, t)| *t == child),
        "the second spawn targets the child"
    );
    assert!(world.has_by_id(
        child,
        world.component_id_by_name(&lang.q("Lifetime")).unwrap()
    ));

    // The children's lifetime (0.25 s) runs out in the next frame: `expire` despawns them.
    update(&mut world, &mut runner, dt);
    assert!(
        !world.is_alive(child),
        "{}: expired and despawned through a command",
        lang.name
    );
}

#[test]
fn a_behaviour_reaches_its_data_by_type() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let mut runner = Runner::default();
        let (health, medic) = (lang.q("Health"), lang.q("Medic"));
        let entity = world.spawn_bundle(Transform::default());
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.add_script(world, entity, &health).unwrap();
            host.add_script(world, entity, &medic).unwrap();
        });
        update(&mut world, &mut runner, 0.0);
        let host_ref = host(&world);
        assert_eq!(
            f32_of(host_ref.get_property(&world, entity, &medic, "seen_hp")),
            100.0
        );
        assert_eq!(
            f32_of(host_ref.get_property(&world, entity, &health, "hp")),
            50.0,
            "{}",
            lang.name
        );
        // Its insert was deferred to the end of the update, then applied.
        let velocity = world.component_id_by_name(&lang.q("Velocity")).unwrap();
        assert!(world.has_by_id(entity, velocity), "{}", lang.name);
        assert_eq!(
            host_ref.resource_properties(&world, &lang.q("Tally"))[1].1,
            PropertyValue::U32(1000)
        );
        update(&mut world, &mut runner, 0.0);
        update(&mut world, &mut runner, 0.0);
        assert!(
            !world.has_by_id(entity, velocity),
            "removed on its third tick"
        );
        // Its second tick persisted `Totals.best` by name and read it back: the resource's
        // field, through the ABI (Phase 87d).
        let host_ref = host(&world);
        assert_eq!(
            host_ref.get_property(&world, entity, &medic, "best"),
            Some(PropertyValue::I32(11)),
            "{}",
            lang.name
        );
        let best = host_ref
            .resource_properties(&world, &lang.q("Totals"))
            .into_iter()
            .find(|(n, _)| n == "best")
            .unwrap()
            .1;
        assert_eq!(best, PropertyValue::U32(11));
    });
}

#[test]
fn a_reload_migrates_data_by_field_and_drops_what_went() {
    let dir = common::scratch_dir("data_reload");
    let module = dir.join(common::library_file_name("data_rust"));
    common::copy(&common::data_rust("a"), &module);
    let mut world = World::new();
    world.insert_resource(ackee_core::Time::default());
    world.insert_resource(ackee_core::FixedTime::default());
    let mut host = ScriptHost::new();
    add_crowd_agent_term(&mut host);
    let id = host.load_module(&mut world, &module).unwrap();

    let entities: Vec<Entity> = (0..10).map(|_| world.spawn()).collect();
    for (i, &e) in entities.iter().enumerate() {
        host.add_script(&mut world, e, "data_rust.Health").unwrap();
        host.set_property(
            &mut world,
            e,
            "data_rust.Health",
            "hp",
            PropertyValue::F32(i as f32),
        )
        .unwrap();
        host.add_script(&mut world, e, "data_rust.Lifetime")
            .unwrap();
    }
    host.set_resource_property(
        &mut world,
        "data_rust.Tally",
        "changed",
        PropertyValue::U32(7),
    )
    .unwrap();
    let health = world.component_id_by_name("data_rust.Health").unwrap();
    let ticks: Vec<_> = entities
        .iter()
        .map(|&e| world.ticks_by_id(e, health).unwrap())
        .collect();
    // A requirement made before the reload (Phase 66 on Phase 26's data).
    assert!(host.require_component(&mut world, "data_rust.Target", "data_rust.Health"));

    common::copy(&common::data_rust("b"), &module);
    let report = host.reload_module(&mut world, id).unwrap();
    assert_eq!(report.data_migrated, 10);
    assert!(
        report
            .fields_added
            .iter()
            .any(|f| f == "data_rust.Health.armour"),
        "{report:?}"
    );
    assert!(
        report
            .types_removed
            .iter()
            .any(|t| t == "data_rust.Lifetime"),
        "{report:?}"
    );

    // Same id, same entities, same ticks; `hp` and `max` kept by name though they moved, and
    // `armour` takes its default.
    assert_eq!(world.component_id_by_name("data_rust.Health"), Some(health));
    for (i, &e) in entities.iter().enumerate() {
        assert!(world.is_alive(e));
        assert_eq!(
            f32_of(host.get_property(&world, e, "data_rust.Health", "hp")),
            i as f32
        );
        assert_eq!(
            f32_of(host.get_property(&world, e, "data_rust.Health", "max")),
            100.0
        );
        assert_eq!(
            f32_of(host.get_property(&world, e, "data_rust.Health", "armour")),
            5.0
        );
        assert_eq!(world.ticks_by_id(e, health).unwrap(), ticks[i]);
    }
    assert_eq!(
        world.component_descriptor(health).unwrap().layout().size(),
        12
    );
    // `Lifetime` went: off every entity, and no longer a type.
    let lifetime = world.component_id_by_name("data_rust.Lifetime").unwrap();
    assert!(entities.iter().all(|&e| !world.has_by_id(e, lifetime)));
    assert!(!host.is_data_type("data_rust.Lifetime"));
    // The resource gained a field and kept its value.
    assert_eq!(
        host.resource_properties(&world, "data_rust.Tally"),
        [
            ("changed".into(), PropertyValue::U32(7)),
            ("spawned".into(), PropertyValue::U32(0)),
            ("capped".into(), PropertyValue::U32(0)),
            ("reloaded".into(), PropertyValue::U32(0)),
        ]
    );
    // The requirement made before the reload inserts the new layout's defaults.
    let required = world.spawn();
    host.add_script(&mut world, required, "data_rust.Target")
        .unwrap();
    assert_eq!(
        f32_of(host.get_property(&world, required, "data_rust.Health", "armour")),
        5.0
    );
    // `expire` went with it.
    let labels: Vec<_> = host.systems().into_iter().map(|s| s.label).collect();
    assert!(!labels.iter().any(|l| l == "data_rust.expire"));
    assert_eq!(
        world.resource::<ExternalSystems>().unwrap().systems().len(),
        13
    );
    host.unload_all(&mut world);
    assert!(
        entities.iter().all(|&e| !world.has_by_id(e, health)),
        "unloading takes data off too"
    );
    assert!(
        world
            .resource::<ExternalSystems>()
            .unwrap()
            .systems()
            .is_empty()
    );
}

/// A `Marked` term stamps only the rows written through it: `cap` writes the charges above 1,
/// and `Changed<Charge>` after it sees those rows' ticks move and no others.
#[test]
fn a_marked_write_stamps_only_the_rows_it_changes() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let mut runner = Runner::default();
        let charge = lang.q("Charge");
        let entities: Vec<Entity> = (0..100).map(|_| world.spawn()).collect();
        let over = |i: usize| i % 10 < 3;
        world.resource_scope::<ScriptHost, _>(|world, host| {
            for (i, &e) in entities.iter().enumerate() {
                host.add_script(world, e, &charge).unwrap();
                let level = if over(i) { 5.0 } else { 0.5 };
                host.set_property(world, e, &charge, "level", PropertyValue::F32(level))
                    .unwrap();
            }
        });
        let id = world.component_id_by_name(&charge).unwrap();
        let ticks = |world: &World| -> Vec<u64> {
            entities
                .iter()
                .map(|&e| world.ticks_by_id(e, id).unwrap().changed)
                .collect()
        };
        let capped =
            |world: &World| host(world).resource_properties(world, &lang.q("Tally"))[2].clone();
        let before = ticks(&world);
        // The setup's writes are a tick of their own, as an engine frame's would be.
        world.increment_change_tick();

        // The first frame: `cap` writes the 30 above 1; `capped` sees all 100, which are new.
        update(&mut world, &mut runner, 1.0 / 60.0);
        assert_eq!(
            capped(&world),
            ("capped".into(), PropertyValue::U32(100)),
            "{}",
            lang.name
        );
        let after = ticks(&world);
        for (i, &e) in entities.iter().enumerate() {
            let level = f32_of(host(&world).get_property(&world, e, &charge, "level"));
            assert_eq!(level, if over(i) { 1.0 } else { 0.5 }, "{}", lang.name);
            assert_eq!(
                after[i] > before[i],
                over(i),
                "{}: row {i} stamped only if written",
                lang.name
            );
        }

        // The second: nothing is above 1, so nothing is written and nothing counts as changed.
        update(&mut world, &mut runner, 1.0 / 60.0);
        assert_eq!(
            capped(&world),
            ("capped".into(), PropertyValue::U32(100)),
            "{}",
            lang.name
        );
        assert_eq!(ticks(&world), after, "{}", lang.name);
    });
}

/// Phase 66's requirements reach data components (Phase 26): a data component requiring
/// another, a behaviour requiring a data component, and a data component requiring a
/// behaviour, each met with defaults the moment the requiring component arrives.
#[test]
fn data_components_require_and_are_required() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let q = |s: &str| lang.q(s);
        let (target, health, walker, velocity, spawner) = (
            q("Target"),
            q("Health"),
            q("Walker"),
            q("Velocity"),
            q("Spawner"),
        );
        world.resource_scope::<ScriptHost, _>(|world, host| {
            assert!(
                host.require_component(world, &target, &health),
                "{}",
                lang.name
            );
            // By short name, as gameplay may write it.
            assert!(host.require_component(world, &walker, "Velocity"));
            assert!(host.require_component(world, &spawner, &walker));
            assert!(
                !host.require_component(world, &health, &health),
                "not itself"
            );
            assert!(!host.require_component(world, &health, "Nothing"));
        });
        let a = world.spawn();
        let b = world.spawn();
        let c = world.spawn();
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.add_script(world, a, &target).unwrap();
            host.add_script(world, b, &walker).unwrap();
            host.add_script(world, c, &spawner).unwrap();
        });
        let id = |name: &str| world.component_id_by_name(name).unwrap();
        assert!(
            world.has_by_id(a, id(&health)),
            "{}: Target brought Health",
            lang.name
        );
        let hp = f32_of(host(&world).get_property(&world, a, &health, "hp"));
        assert_eq!(hp, 100.0, "with its defaults");
        assert!(world.has_by_id(b, id(&velocity)), "Walker brought Velocity");
        assert!(
            host(&world).has_script(&world, c, &walker),
            "Spawner brought Walker"
        );
        // Walker requires Velocity in turn.
        assert!(world.has_by_id(c, id(&velocity)), "and Walker its Velocity");
    });
}

/// Observers watch data components like any other: an Added observer hears the entities a
/// system's commands spawn with one, and a Removed observer a removal.
#[test]
fn observers_watch_data_components() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let mut runner = Runner::default();
        let q = |s: &str| lang.q(s);
        let (watcher, target, spawner) = (q("Watcher"), q("Target"), q("Spawner"));
        let me = world.spawn();
        let source = world.spawn();
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.add_script(world, me, &watcher).unwrap();
            let added =
                host.add_observer(world, me, &watcher, "seen", ACKEE_OBSERVE_ADDED, &target);
            let removed =
                host.add_observer(world, me, &watcher, "lost", ACKEE_OBSERVE_REMOVED, "Target");
            assert!(added.is_some() && removed.is_some(), "{}", lang.name);
            assert!(
                host.add_observer(world, me, &watcher, "seen", ACKEE_OBSERVE_ADDED, "Nothing")
                    .is_none()
            );
            host.add_script(world, source, &spawner).unwrap();
            host.set_property(world, source, &spawner, "remaining", PropertyValue::U32(1))
                .unwrap();
        });
        // `spawn_children` queues a child with a Target and a second entity with one; the calls
        // are queued at the flush and made at the next update.
        update(&mut world, &mut runner, 0.0);
        update(&mut world, &mut runner, 0.0);
        let get = |world: &World, name: &str| host(world).get_property(world, me, &watcher, name);
        assert_eq!(
            get(&world, "added"),
            Some(PropertyValue::I32(2)),
            "{}",
            lang.name
        );
        let target_id = world.component_id_by_name(&target).unwrap();
        let targets = world.entities_with(target_id);
        assert_eq!(targets.len(), 2);
        world.remove_by_id(targets[1], target_id);
        update(&mut world, &mut runner, 0.0);
        assert_eq!(
            get(&world, "removed"),
            Some(PropertyValue::I32(1)),
            "{}",
            lang.name
        );
        assert_eq!(
            get(&world, "subject"),
            Some(PropertyValue::Entity(targets[1].to_bits()))
        );
    });
}

/// A module system walks the engine's crowd agents as data (Phase 67a): `regroup` writes the
/// goal of every even-numbered agent, in place, and leaves the rest.
#[test]
fn a_module_system_writes_crowd_agents() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let mut runner = Runner::default();
        let crowd = world.spawn();
        let agents: Vec<Entity> = (0..4u32)
            .map(|slot| {
                world.spawn_bundle(FakeAgent(ackee_script_api::AckeeCrowdAgentData {
                    crowd: ackee_script_api::AckeeEntity {
                        index: crowd.index(),
                        generation: crowd.generation(),
                    },
                    position: ackee_script_api::AckeeVec2 { x: 0.0, y: 0.0 },
                    velocity: ackee_script_api::AckeeVec2 { x: 0.0, y: 0.0 },
                    goal: ackee_script_api::AckeeVec2 { x: 5.0, y: 5.0 },
                    radius: 0.3,
                    slot,
                    band: 0,
                    arrived: 0,
                }))
            })
            .collect();
        runner.run(&mut world, 1);
        for (slot, &agent) in agents.iter().enumerate() {
            let goal = world.get::<FakeAgent>(agent).unwrap().0.goal;
            let want = if slot % 2 == 0 {
                (0.0, 25.0)
            } else {
                (5.0, 5.0)
            };
            assert_eq!((goal.x, goal.y), want, "{}: slot {slot}", lang.name);
        }
    });
}

/// A scene change's reset (Phase 87d) puts a module resource back to its defaults, but not a
/// persistent one; a save's (`persistent_too`) resets both.
#[test]
fn a_reset_keeps_persistent_resources() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let (tally, totals) = (lang.q("Tally"), lang.q("Totals"));
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.set_resource_property(world, &tally, "changed", PropertyValue::U32(9))
                .unwrap();
            host.set_resource_property(world, &totals, "best", PropertyValue::U32(7))
                .unwrap();
            assert_eq!(host.reset_resources(world, false), 2, "{}", lang.name);
            let field = |world: &World, name: &str, field: &str| {
                host.resource_properties(world, name)
                    .into_iter()
                    .find(|(n, _)| n == field)
                    .unwrap()
                    .1
            };
            assert_eq!(field(world, &tally, "changed"), PropertyValue::U32(0));
            assert_eq!(
                field(world, &totals, "best"),
                PropertyValue::U32(7),
                "persistent"
            );
            assert_eq!(host.reset_resources(world, true), 3);
            assert_eq!(field(world, &totals, "best"), PropertyValue::U32(0));
        });
    });
}

/// ABI 1.58: a system with a trigger runs only when it fired, sees each event and change once,
/// reads what the event carries, and raises events of its own through its commands.
#[test]
fn triggered_systems_run_when_something_happened() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let mut runner = Runner::default();
        let pulse = lang.q("Pulse");
        let heard = |world: &World| -> Vec<(String, u32)> {
            host(world)
                .resource_properties(world, &lang.q("Heard"))
                .into_iter()
                .filter_map(|(name, value)| match value {
                    PropertyValue::U32(n) if n > 0 => Some((name, n)),
                    _ => None,
                })
                .collect()
        };
        let named = |pairs: &[(&str, u32)]| -> Vec<(String, u32)> {
            pairs.iter().map(|&(n, v)| (n.to_owned(), v)).collect()
        };
        let frame = |world: &mut World, runner: &mut Runner| update(world, runner, 1.0 / 60.0);

        // Nothing happened: nothing runs.
        frame(&mut world, &mut runner);
        assert_eq!(heard(&world), [], "{}", lang.name);

        // Two pings in one frame are one run, in order; the echoes reach the next stage.
        let e = world.spawn();
        world.send_event(Some(e), "ping", &5u32.to_ne_bytes());
        world.send_event(None, "ping", &7u32.to_ne_bytes());
        frame(&mut world, &mut runner);
        let after_pings = named(&[
            ("pings", 2),
            ("ping_runs", 1),
            ("amount", 12),
            ("unnamed", 1),
            ("echoes", 24),
        ]);
        assert_eq!(heard(&world), after_pings, "{}", lang.name);
        // Each is seen once, and data of another size is not taken for a `Ping`.
        frame(&mut world, &mut runner);
        assert_eq!(heard(&world), after_pings, "{}", lang.name);
        world.send_event(Some(e), "ping", &[1, 2]);
        frame(&mut world, &mut runner);
        let counts = [
            ("pings", 3),
            ("ping_runs", 2),
            ("amount", 12),
            ("unnamed", 1),
            ("echoes", 24),
        ];
        assert_eq!(heard(&world), named(&counts), "{}", lang.name);

        // Added is a change too; a write is a change only.
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.add_script(world, e, &pulse).unwrap();
            host.set_property(world, e, &pulse, "beats", PropertyValue::U32(3))
                .unwrap();
        });
        frame(&mut world, &mut runner);
        frame(&mut world, &mut runner);
        let with = |more: &[(&str, u32)]| named(&[&counts[..], more].concat());
        assert_eq!(
            heard(&world),
            with(&[("fresh", 1), ("beats", 3), ("beat_runs", 1)]),
            "{}",
            lang.name
        );
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.set_property(world, e, &pulse, "beats", PropertyValue::U32(4))
                .unwrap();
        });
        frame(&mut world, &mut runner);
        assert_eq!(
            heard(&world),
            with(&[("fresh", 1), ("beats", 7), ("beat_runs", 2)]),
            "{}",
            lang.name
        );

        // A despawn takes its components with it.
        world.despawn(e);
        frame(&mut world, &mut runner);
        frame(&mut world, &mut runner);
        assert_eq!(
            heard(&world),
            with(&[("fresh", 1), ("beats", 7), ("beat_runs", 2), ("gone", 1)]),
            "{}",
            lang.name
        );
    });
}

/// A rules file's text, with `MODULE` standing for the module's name.
fn rules(lang: &Lang, text: &str) -> RulesFile {
    RulesFile::parse(&text.replace("MODULE", lang.name)).expect("the rules read")
}

fn set_rules(world: &mut World, rules: &RulesFile) {
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.set_data_rules(world, "test.ron", rules);
    });
}

/// ADR 0159: rules in a file call a module's functions and a component's, for the entities and
/// on the events the file says.
#[test]
fn rules_in_data_call_functions_by_name() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let mut runner = Runner::default();
        let (pulse, walker) = (lang.q("Pulse"), lang.q("Walker"));
        let file = rules(
            lang,
            r#"(rules: [
                (name: "every", with: ["Pulse"], without: ["Health"], call: "MODULE.bump",
                 params: {"amount": 1}),
                (name: "pinged", on: Event("ping"), with: ["Pulse"], call: "MODULE.bump",
                 params: {"amount": 100}, after: ["rules.every"]),
                (name: "noted", on: Event("ping"), call: "MODULE.note",
                 params: {"by": 10, "loud": true, "name": "four"}),
                (name: "slow", on: Added("Walker"), call: "MODULE.Walker.scale",
                 params: {"factor": 0.5}),
            ])"#,
        );
        let (a, b, c) = (world.spawn(), world.spawn(), world.spawn());
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.add_script(world, a, &pulse).unwrap();
            host.add_script(world, b, &pulse).unwrap();
            host.add_script(world, b, &lang.q("Health")).unwrap();
            host.add_script(world, c, &walker).unwrap();
            let fast = PropertyValue::Vec3([8.0, 0.0, 0.0]);
            host.set_property(world, c, &walker, "velocity", fast)
                .unwrap();
        });
        set_rules(&mut world, &file);
        for status in host(&world).data_rules() {
            assert_eq!(status.problem, None, "{} {}", lang.name, status.desc.name);
        }
        let beats =
            |world: &World, e: Entity| match host(world).get_property(world, e, &pulse, "beats") {
                Some(PropertyValue::U32(n)) => n,
                other => panic!("{other:?}"),
            };
        let frame = |world: &mut World, runner: &mut Runner| update(world, runner, 1.0 / 60.0);

        frame(&mut world, &mut runner);
        frame(&mut world, &mut runner);
        assert_eq!(
            (beats(&world, a), beats(&world, b)),
            (2, 0),
            "{}",
            lang.name
        );
        // Added once, so scaled once.
        assert_eq!(
            host(&world).get_property(&world, c, &walker, "velocity"),
            Some(PropertyValue::Vec3([4.0, 0.0, 0.0])),
            "{}",
            lang.name
        );

        // An entity's event is for that entity; the world's is for every match; and one on an
        // entity the rule is not for calls nothing.
        world.send_event(Some(b), "ping", &5u32.to_ne_bytes());
        frame(&mut world, &mut runner);
        assert_eq!(
            (beats(&world, a), beats(&world, b)),
            (3, 105),
            "{}",
            lang.name
        );
        world.send_event(None, "ping", &7u32.to_ne_bytes());
        frame(&mut world, &mut runner);
        assert_eq!(
            (beats(&world, a), beats(&world, b)),
            (111, 212),
            "{}",
            lang.name
        );
        world.send_event(Some(c), "ping", &[]);
        frame(&mut world, &mut runner);
        assert_eq!(
            (beats(&world, a), beats(&world, b)),
            (112, 212),
            "{}",
            lang.name
        );
        // `on_ping` heard three pings, and `note` added 10, 1 and the name's length for each.
        assert_eq!(
            host(&world)
                .resource_properties(&world, &lang.q("Heard"))
                .into_iter()
                .find(|(name, _)| name == "pings")
                .map(|(_, value)| value),
            Some(PropertyValue::U32(3 + 3 * 15)),
            "{}",
            lang.name
        );

        // Gone with the scene.
        world.resource_scope::<ScriptHost, _>(|world, host| host.clear_data_rules(world));
        frame(&mut world, &mut runner);
        assert_eq!(beats(&world, a), 112, "{}", lang.name);
        assert!(host(&world).data_rules().is_empty());
    });
}

/// A rule that does not fit what is loaded says why, and the others run.
#[test]
fn a_bad_rule_is_refused_by_name_and_the_rest_run() {
    both(|lang| {
        let mut world = world_with_module(lang);
        let file = rules(
            lang,
            r#"(rules: [
                (name: "function", call: "MODULE.nothing"),
                (name: "missing", call: "MODULE.bump"),
                (name: "unknown", call: "MODULE.bump", params: {"amount": 1, "size": 2}),
                (name: "type", call: "MODULE.bump", params: {"amount": "lots"}),
                (name: "component", with: ["Plse"], call: "MODULE.bump", params: {"amount": 1}),
                (name: "entity", call: "MODULE.Watcher.seen", params: {"subject": 0}),
                (name: "order", after: ["rules.nobody"], call: "MODULE.bump", params: {"amount": 1}),
                (name: "trigger", on: Changed("Nobody"), call: "MODULE.bump", params: {"amount": 1}),
                (name: "good", with: ["Pulse"], call: "MODULE.bump", params: {"amount": 1}),
            ])"#,
        );
        set_rules(&mut world, &file);
        let wanted = [
            Some("which no loaded module has"),
            Some("needs the parameter `amount`"),
            Some("has no parameter `size`"),
            Some("the parameter `amount`"),
            Some("`Plse`, which is no component"),
            Some("takes an entity as `subject`"),
            Some("`rules.nobody`, which is no rule"),
            Some("its trigger names `Nobody`"),
            None,
        ];
        let statuses = host(&world).data_rules();
        assert_eq!(statuses.len(), wanted.len());
        for (status, wanted) in statuses.iter().zip(wanted) {
            match (&status.problem, wanted) {
                (None, None) => {}
                (Some(problem), Some(wanted)) if problem.contains(wanted) => {}
                other => panic!("{} {}: {other:?}", lang.name, status.desc.name),
            }
        }
        let labels: Vec<String> = world
            .resource::<ExternalSystems>()
            .unwrap()
            .systems()
            .iter()
            .map(|s| s.label.clone())
            .filter(|l| l.starts_with("rules."))
            .collect();
        assert_eq!(labels, ["rules.good"]);
    });
}

/// A rule follows its function through a reload: gone with it, and back with it, without an old
/// event firing it again.
#[test]
fn data_rules_are_checked_again_when_a_module_reloads() {
    let dir = common::scratch_dir("data_rules_reload");
    let module = dir.join(common::library_file_name("data_rust"));
    common::copy(&common::data_rust("a"), &module);
    let mut lang = rust();
    lang.path = module.clone();
    let mut world = world_with_module(&lang);
    let mut runner = Runner::default();
    let e = world.spawn();
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.add_script(world, e, "data_rust.Pulse").unwrap();
    });
    let file = rules(
        &lang,
        r#"(rules: [(name: "pinged", on: Event("ping"), with: ["Pulse"], call: "MODULE.bump",
                     params: {"amount": 1})])"#,
    );
    set_rules(&mut world, &file);
    world.send_event(Some(e), "ping", &[]);
    update(&mut world, &mut runner, 0.1);
    assert_eq!(host(&world).data_rules()[0].calls, 1);

    let id = host(&world)
        .modules()
        .find(|(_, info)| info.name == "data_rust")
        .unwrap()
        .0;
    // Build `b` has no `bump`.
    for (build, problem) in [("b", true), ("a", false)] {
        common::copy(&common::data_rust(build), &module);
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.reload_module(world, id).unwrap();
        });
        assert_eq!(host(&world).data_rules()[0].problem.is_some(), problem);
        update(&mut world, &mut runner, 0.1);
        assert_eq!(host(&world).data_rules()[0].calls, 1, "no old event again");
    }
    world.send_event(Some(e), "ping", &[]);
    update(&mut world, &mut runner, 0.1);
    assert_eq!(host(&world).data_rules()[0].calls, 2);
}

#[test]
fn rust_and_cpp_systems_make_the_same_world() {
    let digest = |lang: &Lang| -> Vec<(u32, u32)> {
        let mut world = world_with_module(lang);
        let mut runner = Runner::default();
        let health = lang.q("Health");
        let entities: Vec<Entity> = (0..500).map(|_| world.spawn()).collect();
        world.resource_scope::<ScriptHost, _>(|world, host| {
            for (i, &e) in entities.iter().enumerate() {
                host.add_script(world, e, &health).unwrap();
                host.set_property(world, e, &health, "hp", PropertyValue::F32(i as f32 * 0.5))
                    .unwrap();
            }
        });
        for _ in 0..5 {
            update(&mut world, &mut runner, 1.0 / 60.0);
        }
        entities
            .iter()
            .map(|&e| {
                (
                    e.index(),
                    f32_of(host(&world).get_property(&world, e, &health, "hp")).to_bits(),
                )
            })
            .collect()
    };
    let rust = digest(&rust());
    for lang in cpps() {
        assert_eq!(
            digest(&lang),
            rust,
            "{} and Rust agree to the bit",
            lang.name
        );
    }
}

//! Phase 26 end to end through the script host: data components, a module resource, systems,
//! commands, behaviours reaching data by type, and a hot reload that changes a layout.
//!
//! The host hands its systems to whatever schedule the world has through `ExternalSystems`;
//! here a small runner stands in for the engine's, running a stage's systems in their declared
//! order with their own change ticks (the engine's own schedule is tested in `ackee_engine`).

mod common;

use std::collections::HashMap;

use ackee_ecs::{Entity, ExternalBody, ExternalSystems, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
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
        // A plain topological sort over the labels they share.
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

fn world_with(variant: &'static str) -> (World, ackee_script_host::ModuleId) {
    let mut world = World::new();
    world.insert_resource(ackee_core::Time::default());
    world.insert_resource(ackee_core::FixedTime::default());
    let mut host = ScriptHost::new();
    let id = host
        .load_module(&mut world, common::data_rust(variant))
        .expect("data_rust loads");
    world.insert_resource(host);
    (world, id)
}

fn host(world: &World) -> &ScriptHost {
    world
        .resource::<ScriptHost>()
        .expect("the host is in the world")
}

fn update(world: &mut World, runner: &mut Runner, dt: f32) {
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
    let (world, _) = world_with("a");
    let host = host(&world);
    assert_eq!(
        host.data_type_names(),
        [
            "data_rust.Health",
            "data_rust.Lifetime",
            "data_rust.Spawner",
            "data_rust.Target",
            "data_rust.Velocity"
        ]
    );
    assert_eq!(host.resource_names(), ["data_rust.Tally"]);
    // Data components are component types like any other: scenes and the inspector name them.
    let names = host.type_names();
    assert!(names.iter().any(|n| n == "data_rust.Health"));
    assert!(names.iter().any(|n| n == "data_rust.Medic"));
    assert!(host.is_data_type("data_rust.Health"));
    assert!(!host.is_data_type("data_rust.Medic"));

    let systems = host.systems();
    let labels: Vec<_> = systems.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "data_rust.census",
            "data_rust.count",
            "data_rust.decay",
            "data_rust.expire",
            "data_rust.integrate",
            "data_rust.spawn_children"
        ]
    );
    let decay = systems
        .iter()
        .find(|s| s.label == "data_rust.decay")
        .unwrap();
    assert!(decay.parallel && !decay.main_thread);
    assert_eq!(decay.queries, [vec!["write Health".to_owned()]]);
    let count = systems
        .iter()
        .find(|s| s.label == "data_rust.count")
        .unwrap();
    assert_eq!(count.after, ["data_rust.decay"]);
    assert_eq!(count.resources, ["write data_rust.Tally"]);
    assert_eq!(
        count.queries,
        [vec!["changed Health".to_owned()]],
        "an `Entity` term fetches nothing; the filter is a term"
    );
    let spawn = systems
        .iter()
        .find(|s| s.label == "data_rust.spawn_children")
        .unwrap();
    assert!(spawn.commands);
    let census = systems
        .iter()
        .find(|s| s.label == "data_rust.census")
        .unwrap();
    assert!(census.main_thread);
    assert_eq!(
        systems
            .iter()
            .find(|s| s.label == "data_rust.integrate")
            .unwrap()
            .stage,
        "FixedUpdate"
    );

    // The schedule is handed every system.
    assert_eq!(
        world.resource::<ExternalSystems>().unwrap().systems().len(),
        6
    );
}

#[test]
fn data_starts_as_its_defaults_and_is_reflected_by_name() {
    let (mut world, _) = world_with("a");
    let entity = world.spawn();
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.add_script(world, entity, "data_rust.Health").unwrap();
        // A short name only one module uses works too.
        let qualified = host.resolve_type("Velocity").unwrap();
        assert_eq!(qualified, "data_rust.Velocity");
        host.add_script(world, entity, &qualified).unwrap();
        assert_eq!(
            f32_of(host.get_property(world, entity, "data_rust.Health", "hp")),
            100.0
        );
        host.set_property(
            world,
            entity,
            "data_rust.Health",
            "hp",
            PropertyValue::F32(40.0),
        )
        .unwrap();
        assert_eq!(
            f32_of(host.get_property(world, entity, "data_rust.Health", "hp")),
            40.0
        );
        let fields: Vec<_> = host
            .fields("data_rust.Health")
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(fields, ["hp", "max"]);
        assert!(
            host.fields("data_rust.Health")[1]
                .meta
                .flags
                .contains(ackee_reflect::FieldFlags::REPLICATED)
        );
        assert_eq!(
            host.scripts_on(world, entity),
            ["data_rust.Health", "data_rust.Velocity"]
        );
    });
    // Stored in its own column: the ECS has a component named as the type, the size of the data.
    let id = world.component_id_by_name("data_rust.Health").unwrap();
    assert_eq!(world.component_descriptor(id).unwrap().layout().size(), 8);
}

#[test]
fn systems_move_change_count_spawn_and_despawn() {
    let (mut world, _) = world_with("a");
    let mut runner = Runner::default();
    let health = |world: &World, e: Entity| {
        f32_of(host(world).get_property(world, e, "data_rust.Health", "hp"))
    };

    // Movers: Transform + Velocity.
    let mover = world.spawn_bundle(Transform::default());
    let spawner = world.spawn();
    let healthy: Vec<Entity> = (0..3000).map(|_| world.spawn()).collect();
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.add_script(world, mover, "data_rust.Velocity").unwrap();
        host.set_property(
            world,
            mover,
            "data_rust.Velocity",
            "value",
            PropertyValue::Vec3([2.0, 0.0, 0.0]),
        )
        .unwrap();
        host.add_script(world, spawner, "data_rust.Spawner")
            .unwrap();
        host.set_property(
            world,
            spawner,
            "data_rust.Spawner",
            "remaining",
            PropertyValue::U32(2),
        )
        .unwrap();
        for &e in &healthy {
            host.add_script(world, e, "data_rust.Health").unwrap();
        }
    });

    // The fixed step moves the mover.
    let step = world
        .resource::<ackee_core::FixedTime>()
        .unwrap()
        .step_secs();
    runner.run(&mut world, 1);
    let moved = world.get::<Transform>(mover).unwrap().translation.x;
    assert!((moved - 2.0 * step).abs() < 1e-6, "moved {moved}");

    // A frame: the parallel `decay` runs down all 3000 healths (over several pieces), `count`
    // sees each one changed, and the spawner queues two entities.
    world.insert_resource(ackee_core::Time::default());
    // The clock clamps a frame to 0.25 s; use exactly that.
    let dt = 0.25;
    world
        .resource_mut::<ackee_core::Time>()
        .unwrap()
        .update_with_delta(std::time::Duration::from_secs_f32(dt));
    update(&mut world, &mut runner, dt);
    let first: Vec<f32> = healthy.iter().take(3).map(|&e| health(&world, e)).collect();
    let wrong = healthy
        .iter()
        .filter(|&&e| (health(&world, e) - 99.75).abs() >= 1e-5)
        .count();
    assert_eq!(
        wrong,
        0,
        "first {first:?}, dt {}",
        world.resource::<ackee_core::Time>().unwrap().delta_secs()
    );
    let tally = host(&world).resource_properties(&world, "data_rust.Tally");
    // 3000 decayed, and the child `spawn_children` made before `count` ran (nothing orders the
    // two, and the runner put the spawner first), whose new `Health` counts as changed.
    assert_eq!(tally[0], ("changed".into(), PropertyValue::U32(3001)));
    assert_eq!(tally[1], ("spawned".into(), PropertyValue::U32(2)));

    // The spawned child targets the spawner, and the second spawn targets the child: a
    // placeholder inside a value, made the real entity when the queue was applied.
    let host_ref = host(&world);
    let target = world.component_id_by_name("data_rust.Target").unwrap();
    let targets: Vec<(Entity, Entity)> = world
        .entities_with(target)
        .into_iter()
        .map(
            |e| match host_ref.get_property(&world, e, "data_rust.Target", "entity") {
                Some(PropertyValue::Entity(bits)) => (e, Entity::from_bits(bits)),
                other => panic!("{other:?}"),
            },
        )
        .collect();
    assert_eq!(targets.len(), 2);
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
        world.component_id_by_name("data_rust.Lifetime").unwrap()
    ));

    // The children's lifetime (0.25 s) runs out in the next frame: `expire` despawns them.
    world
        .resource_mut::<ackee_core::Time>()
        .unwrap()
        .update_with_delta(std::time::Duration::from_secs_f32(dt));
    update(&mut world, &mut runner, dt);
    assert!(
        !world.is_alive(child),
        "expired and despawned through a command"
    );
}

#[test]
fn a_behaviour_reaches_its_data_by_type() {
    let (mut world, _) = world_with("a");
    let mut runner = Runner::default();
    let medic = world.spawn_bundle(Transform::default());
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.add_script(world, medic, "data_rust.Health").unwrap();
        host.add_script(world, medic, "data_rust.Medic").unwrap();
    });
    world.clear_trackers();
    update(&mut world, &mut runner, 0.0);
    let host_ref = host(&world);
    // It read 100 and halved it; `decay` (dt 0) and the behaviour's write both count as changes.
    assert_eq!(
        f32_of(host_ref.get_property(&world, medic, "data_rust.Medic", "seen_hp")),
        100.0
    );
    assert_eq!(
        f32_of(host_ref.get_property(&world, medic, "data_rust.Health", "hp")),
        50.0
    );
    // Its insert was deferred to the end of the update, then applied.
    let velocity = world.component_id_by_name("data_rust.Velocity").unwrap();
    assert!(world.has_by_id(medic, velocity));
    assert_eq!(
        host_ref.resource_properties(&world, "data_rust.Tally")[1].1,
        PropertyValue::U32(1000)
    );
    update(&mut world, &mut runner, 0.0);
    update(&mut world, &mut runner, 0.0);
    assert!(
        !world.has_by_id(medic, velocity),
        "removed on its third tick"
    );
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
            ("reloaded".into(), PropertyValue::U32(0)),
        ]
    );
    // `expire` went with it.
    let labels: Vec<_> = host.systems().into_iter().map(|s| s.label).collect();
    assert!(!labels.iter().any(|l| l == "data_rust.expire"));
    assert_eq!(
        world.resource::<ExternalSystems>().unwrap().systems().len(),
        5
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

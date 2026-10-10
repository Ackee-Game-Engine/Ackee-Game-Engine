//! Phase 66: required components and observers.

use std::sync::{Arc, Mutex};

use ackee_ecs::{Component, Entity, Trigger, World};

#[derive(Debug, Default, PartialEq)]
struct Body(u32);
impl Component for Body {}

#[derive(Debug, Default, PartialEq)]
struct Mass(f32);
impl Component for Mass {}

#[derive(Debug, Default, PartialEq)]
struct Velocity(f32);
impl Component for Velocity {}

#[derive(Debug, Default, PartialEq)]
struct Tag;
impl Component for Tag {}

/// Records what happened, in order.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<String>>>);

impl Log {
    fn push(&self, line: impl Into<String>) {
        self.0.lock().unwrap().push(line.into());
    }

    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

fn logging_requirement<T: Component + Default>(
    log: &Log,
    name: &'static str,
) -> ackee_ecs::RequireFn {
    let log = log.clone();
    Arc::new(move |world: &mut World, entity: Entity| {
        log.push(format!("insert {name}"));
        let _ = world.insert(entity, T::default());
    })
}

#[test]
fn adding_a_component_brings_its_requirements_once_in_order() {
    let mut world = World::new();
    let log = Log::default();
    let (body, mass, velocity) = (
        world.register_component::<Body>(),
        world.register_component::<Mass>(),
        world.register_component::<Velocity>(),
    );
    // Body needs Mass and Velocity; Mass needs Velocity too. Velocity arrives once.
    let insert_mass = logging_requirement::<Mass>(&log, "mass");
    let insert_velocity = logging_requirement::<Velocity>(&log, "velocity");
    world.require(body, mass, insert_mass);
    world.require(body, velocity, insert_velocity.clone());
    world.require(mass, velocity, insert_velocity);
    assert_eq!(world.requirements(body), vec![mass, velocity]);

    let entity = world.spawn();
    world.insert(entity, Body(1)).unwrap();
    assert_eq!(log.lines(), ["insert mass", "insert velocity"]);
    assert!(world.has::<Mass>(entity) && world.has::<Velocity>(entity));

    // A requirement already met is left as it is.
    let other = world.spawn_bundle(Mass(7.0));
    assert_eq!(log.lines().len(), 3, "mass brought its velocity");
    world.insert(other, Body(2)).unwrap();
    assert_eq!(world.get::<Mass>(other), Some(&Mass(7.0)));
    assert_eq!(log.lines().len(), 3, "nothing more was needed");

    // A bundle meets them too.
    let spawned = world.spawn_bundle(Body(3));
    assert!(world.has::<Mass>(spawned) && world.has::<Velocity>(spawned));
}

#[test]
fn require_default_makes_the_default() {
    let mut world = World::new();
    world.require_default::<Body, Mass>();
    let entity = world.spawn_bundle(Body(1));
    assert_eq!(world.get::<Mass>(entity), Some(&Mass(0.0)));
}

#[test]
fn added_observers_wait_for_the_flush_and_run_in_order() {
    let mut world = World::new();
    let log = Log::default();
    let body = world.register_component::<Body>();
    let tag = world.register_component::<Tag>();
    for name in ["first", "second"] {
        let log = log.clone();
        world.observe(
            Trigger::Added(body),
            Arc::new(move |world: &mut World, entity: Entity| {
                let value = world.get::<Body>(entity).map_or(0, |b| b.0);
                log.push(format!("{name} saw body {value}"));
            }),
        );
    }
    // A chain: a tag added by one observer is observed in the next round.
    {
        let log = log.clone();
        world.observe(
            Trigger::Added(body),
            Arc::new(move |world: &mut World, entity: Entity| {
                let _ = world.insert(entity, Tag);
                log.push("tagged");
            }),
        );
    }
    {
        let log = log.clone();
        world.observe(
            Trigger::Added(tag),
            Arc::new(move |_: &mut World, _: Entity| log.push("saw the tag")),
        );
    }
    let a = world.spawn_bundle(Body(1));
    let b = world.spawn_bundle(Body(2));
    assert!(log.lines().is_empty(), "nothing runs before the flush");
    world.apply_commands();
    assert_eq!(
        log.lines(),
        [
            "first saw body 1",
            "second saw body 1",
            "tagged",
            "first saw body 2",
            "second saw body 2",
            "tagged",
            "saw the tag",
            "saw the tag",
        ]
    );
    assert!(world.has::<Tag>(a) && world.has::<Tag>(b));
}

#[test]
fn removed_observers_run_before_the_component_goes_and_once_for_a_despawn() {
    let mut world = World::new();
    let log = Log::default();
    let body = world.register_component::<Body>();
    let mass = world.register_component::<Mass>();
    for (component, name) in [(body, "body"), (mass, "mass")] {
        let log = log.clone();
        world.observe(
            Trigger::Removed(component),
            Arc::new(move |world: &mut World, entity: Entity| {
                let still = world.get::<Body>(entity).map_or(0, |b| b.0);
                log.push(format!("{name} going, body {still}"));
            }),
        );
    }
    let entity = world.spawn_bundle((Body(5), Mass(1.0)));
    world.remove::<Mass>(entity);
    assert_eq!(log.lines(), ["mass going, body 5"]);

    // The engine's despawn asks first, frees what it holds, then despawns.
    world.insert(entity, Mass(2.0)).unwrap();
    world.notify_despawn(entity);
    assert_eq!(log.lines().len(), 3, "body and mass were told");
    assert!(world.is_alive(entity), "and the entity is still whole");
    world.despawn(entity);
    assert_eq!(log.lines().len(), 3, "the despawn does not tell them again");

    // A plain despawn tells them itself.
    let other = world.spawn_bundle(Body(9));
    world.despawn(other);
    assert_eq!(log.lines().last().unwrap(), "body going, body 9");
}

#[test]
fn changed_observers_see_changes_since_the_last_flush() {
    let mut world = World::new();
    let log = Log::default();
    let body = world.register_component::<Body>();
    {
        let log = log.clone();
        world.observe(
            Trigger::Changed(body),
            Arc::new(move |world: &mut World, entity: Entity| {
                log.push(format!(
                    "changed to {}",
                    world.get::<Body>(entity).unwrap().0
                ));
            }),
        );
    }
    let entity = world.spawn_bundle(Body(1));
    world.increment_change_tick();
    world.apply_commands();
    assert!(log.lines().is_empty(), "an addition is not a change");
    world.get_mut::<Body>(entity).unwrap().0 = 2;
    world.apply_commands();
    assert_eq!(log.lines(), ["changed to 2"]);
    world.apply_commands();
    assert_eq!(log.lines().len(), 1, "seen once");
}

#[test]
fn events_reach_their_observers_and_unobserving_stops_them() {
    let mut world = World::new();
    let log = Log::default();
    let id = {
        let log = log.clone();
        world.observe(
            Trigger::Event("hit".into()),
            Arc::new(move |_: &mut World, entity: Entity| {
                log.push(format!("hit {}", entity.to_bits()));
            }),
        )
    };
    let entity = world.spawn();
    world.trigger_event(entity, "hit");
    world.trigger_event(entity, "missed");
    world.apply_commands();
    assert_eq!(log.lines().len(), 1);
    assert!(world.unobserve(id));
    world.trigger_event(entity, "hit");
    world.apply_commands();
    assert_eq!(log.lines().len(), 1);
    assert_eq!(world.observer_count(), 0);
}

#[test]
fn a_world_with_nothing_reactive_behaves_as_before() {
    let mut world = World::new();
    let entity = world.spawn_bundle(Body(1));
    world.insert(entity, Mass(1.0)).unwrap();
    assert!(!world.has::<Velocity>(entity));
    world.remove::<Body>(entity);
    world.apply_commands();
    assert!(world.despawn(entity));
}

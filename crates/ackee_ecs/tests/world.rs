use std::alloc::Layout;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ackee_ecs::{
    Added, Changed, CommandQueue, Component, ComponentDescriptor, EcsError, Entity, With, Without,
    World,
};

#[derive(Debug, PartialEq, Clone, Copy)]
struct Position(f32, f32);
impl Component for Position {}

#[derive(Debug, PartialEq, Clone, Copy)]
struct Velocity(f32, f32);
impl Component for Velocity {}

#[derive(Debug, PartialEq, Clone)]
struct Name(String);
impl Component for Name {}

#[derive(Debug, PartialEq)]
struct Marker;
impl Component for Marker {}

/// Counts how many times values have been dropped.
struct DropCounter(Arc<AtomicUsize>);
impl Component for DropCounter {}
impl Drop for DropCounter {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[repr(align(64))]
#[derive(Debug, PartialEq)]
struct Aligned(u8);
impl Component for Aligned {}

#[test]
fn spawn_insert_get_remove_despawn() {
    let mut world = World::new();
    let e = world.spawn();
    assert!(world.is_alive(e));
    assert_eq!(world.get::<Position>(e), None);

    world.insert(e, Position(1.0, 2.0)).unwrap();
    world.insert(e, Name("player".into())).unwrap();
    assert_eq!(world.get::<Position>(e), Some(&Position(1.0, 2.0)));
    assert_eq!(world.get::<Name>(e).unwrap().0, "player");

    world.get_mut::<Position>(e).unwrap().0 = 5.0;
    assert_eq!(world.get::<Position>(e), Some(&Position(5.0, 2.0)));

    assert_eq!(world.remove::<Position>(e), Some(Position(5.0, 2.0)));
    assert!(!world.has::<Position>(e));
    assert_eq!(
        world.get::<Name>(e).unwrap().0,
        "player",
        "other components survive the move"
    );
    assert_eq!(world.remove::<Position>(e), None);

    assert!(world.despawn(e));
    assert!(!world.is_alive(e));
    assert!(!world.despawn(e));
    assert_eq!(world.entity_count(), 0);
}

#[test]
fn insert_replaces_existing_value() {
    let mut world = World::new();
    let e = world.spawn_bundle(Position(0.0, 0.0));
    world.insert(e, Position(3.0, 4.0)).unwrap();
    assert_eq!(world.get::<Position>(e), Some(&Position(3.0, 4.0)));
}

#[test]
fn stale_entity_is_rejected_after_reuse() {
    let mut world = World::new();
    let old = world.spawn_bundle(Position(1.0, 1.0));
    world.despawn(old);
    let new = world.spawn_bundle(Position(2.0, 2.0));
    assert_eq!(old.index(), new.index());
    assert_ne!(old, new);
    assert_eq!(world.get::<Position>(old), None);
    assert_eq!(
        world.insert(old, Velocity(0.0, 0.0)),
        Err(EcsError::NoSuchEntity(old))
    );
    assert!(!world.despawn(old));
    assert_eq!(world.get::<Position>(new), Some(&Position(2.0, 2.0)));
    assert_eq!(Entity::from_bits(new.to_bits()), new);
}

#[test]
fn swap_remove_keeps_other_entities_intact() {
    let mut world = World::new();
    let entities: Vec<Entity> = (0..10)
        .map(|i| world.spawn_bundle((Position(i as f32, 0.0), Name(format!("e{i}")))))
        .collect();

    // Remove from the middle, from the end, and move some to another archetype.
    world.despawn(entities[3]);
    world.despawn(entities[9]);
    world.insert(entities[0], Velocity(1.0, 1.0)).unwrap();
    world.remove::<Name>(entities[5]);

    for (i, &e) in entities.iter().enumerate() {
        match i {
            3 | 9 => assert!(!world.is_alive(e)),
            _ => {
                assert_eq!(
                    world.get::<Position>(e),
                    Some(&Position(i as f32, 0.0)),
                    "entity {i}"
                );
                let expected_name = (i != 5).then(|| Name(format!("e{i}")));
                assert_eq!(world.get::<Name>(e), expected_name.as_ref(), "entity {i}");
            }
        }
    }
    assert_eq!(
        world.get::<Velocity>(entities[0]),
        Some(&Velocity(1.0, 1.0))
    );
    assert_eq!(world.entity_count(), 8);
}

#[test]
fn every_value_is_dropped_exactly_once() {
    let drops = Arc::new(AtomicUsize::new(0));
    let counter = || DropCounter(drops.clone());
    let dropped = || drops.load(Ordering::SeqCst);

    let mut world = World::new();
    let a = world.spawn_bundle((counter(), Position(0.0, 0.0)));
    let b = world.spawn_bundle(counter());
    let c = world.spawn_bundle((counter(), Marker));
    let _d = world.spawn_bundle(counter());
    assert_eq!(dropped(), 0);

    world.despawn(a);
    assert_eq!(dropped(), 1, "despawn drops components");

    world.insert(b, counter()).unwrap();
    assert_eq!(dropped(), 2, "replacing a component drops the old value");

    world.insert(c, Position(1.0, 1.0)).unwrap();
    assert_eq!(dropped(), 2, "moving between archetypes does not drop");

    let removed = world.remove::<DropCounter>(c).unwrap();
    assert_eq!(dropped(), 2, "typed remove hands ownership back");
    drop(removed);
    assert_eq!(dropped(), 3);

    let id = world.component_id::<DropCounter>().unwrap();
    assert!(world.remove_by_id(b, id));
    assert_eq!(dropped(), 4, "remove_by_id drops");

    drop(world);
    assert_eq!(
        dropped(),
        5,
        "dropping the world drops remaining components"
    );
}

#[test]
fn failed_insert_drops_the_value() {
    let drops = Arc::new(AtomicUsize::new(0));
    let mut world = World::new();
    let e = world.spawn();
    world.despawn(e);
    assert!(world.insert(e, DropCounter(drops.clone())).is_err());
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn zero_sized_and_over_aligned_components() {
    let mut world = World::new();
    let entities: Vec<_> = (0..20)
        .map(|i| world.spawn_bundle((Marker, Aligned(i))))
        .collect();
    for (i, &e) in entities.iter().enumerate() {
        assert_eq!(world.get::<Marker>(e), Some(&Marker));
        let aligned = world.get::<Aligned>(e).unwrap();
        assert_eq!(aligned.0, i as u8);
        assert_eq!(
            (aligned as *const Aligned as usize) % 64,
            0,
            "alignment is respected"
        );
    }
    assert_eq!(world.query::<&Marker>().count(), 20);
}

#[test]
#[should_panic(expected = "duplicate component types")]
fn duplicate_bundle_components_panic() {
    World::new().spawn_bundle((Position(0.0, 0.0), Position(1.0, 1.0)));
}

// ----- Foreign (runtime-registered) components -----------------------------------------

static FOREIGN_DROPS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn foreign_drop(_ptr: *mut u8) {
    FOREIGN_DROPS.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn foreign_components_by_id() {
    let mut world = World::new();
    let layout = Layout::new::<[u64; 2]>();
    // SAFETY: values are two plain u64s; the drop function doesn't unwind.
    let descriptor =
        unsafe { ComponentDescriptor::new_foreign("cpp::Health", layout, Some(foreign_drop)) };
    let health = world.register_component_descriptor(descriptor).unwrap();
    assert_eq!(world.component_id_by_name("cpp::Health"), Some(health));
    assert_eq!(world.component_descriptor(health).unwrap().type_id(), None);

    let e = world.spawn_bundle(Position(0.0, 0.0));
    let mut value = [100u64, 7u64];
    // SAFETY: `value` is a valid [u64; 2]; ownership moves into the world (u64s need no drop).
    unsafe { world.insert_by_id(e, health, NonNull::from(&mut value).cast()) }.unwrap();
    assert!(world.has_by_id(e, health));

    let ptr = world.get_mut_by_id(e, health).unwrap().cast::<[u64; 2]>();
    // SAFETY: the component is a [u64; 2] and no other reference to it exists.
    unsafe { ptr.as_ptr().as_mut().unwrap()[0] -= 25 };
    // SAFETY: as above, read-only.
    let read = unsafe {
        *world
            .get_by_id(e, health)
            .unwrap()
            .cast::<[u64; 2]>()
            .as_ptr()
    };
    assert_eq!(read, [75, 7]);
    assert_eq!(world.get::<Position>(e), Some(&Position(0.0, 0.0)));

    let before = FOREIGN_DROPS.load(Ordering::SeqCst);
    world.despawn(e);
    assert_eq!(FOREIGN_DROPS.load(Ordering::SeqCst), before + 1);
}

#[test]
fn foreign_component_reregistration() {
    let mut world = World::new();
    let layout = Layout::new::<u32>();
    // SAFETY: plain u32 values, no destructor.
    let make = |layout| unsafe { ComponentDescriptor::new_foreign("cpp::Ammo", layout, None) };
    let first = world.register_component_descriptor(make(layout)).unwrap();
    let again = world.register_component_descriptor(make(layout)).unwrap();
    assert_eq!(
        first, again,
        "same name and layout keeps the id (module reload)"
    );
    assert_eq!(
        world.register_component_descriptor(make(Layout::new::<u64>())),
        Err(EcsError::ComponentLayoutMismatch("cpp::Ammo".into()))
    );
}

// ----- Queries ------------------------------------------------------------------------

#[test]
fn queries_match_archetypes_and_mutate() {
    let mut world = World::new();
    let moving = world.spawn_bundle((Position(0.0, 0.0), Velocity(1.0, 2.0)));
    let still = world.spawn_bundle(Position(10.0, 10.0));
    let named = world.spawn_bundle((Position(0.0, 0.0), Velocity(-1.0, 0.0), Name("n".into())));

    for (pos, vel) in world.query::<(&mut Position, &Velocity)>() {
        pos.0 += vel.0;
        pos.1 += vel.1;
    }
    assert_eq!(world.get::<Position>(moving), Some(&Position(1.0, 2.0)));
    assert_eq!(world.get::<Position>(still), Some(&Position(10.0, 10.0)));
    assert_eq!(world.get::<Position>(named), Some(&Position(-1.0, 0.0)));

    let mut with_names: Vec<(Entity, Option<String>)> = world
        .query_ref::<(Entity, &Position, Option<&Name>)>()
        .map(|(e, _, name)| (e, name.map(|n| n.0.clone())))
        .collect();
    with_names.sort_by_key(|(e, _)| e.index());
    assert_eq!(
        with_names,
        vec![(moving, None), (still, None), (named, Some("n".into()))]
    );

    assert_eq!(world.query_ref::<&Velocity>().count(), 2);
    assert_eq!(
        world.query_ref::<&Marker>().count(),
        0,
        "unregistered component matches nothing"
    );
    assert_eq!(world.query_ref::<Entity>().count(), 3);
}

#[test]
#[should_panic(expected = "aliasing")]
fn query_rejects_mutable_aliasing() {
    let mut world = World::new();
    world.spawn_bundle(Position(0.0, 0.0));
    let _ = world.query::<(&mut Position, &Position)>();
}

#[test]
fn with_and_without_filters() {
    let mut world = World::new();
    let moving = world.spawn_bundle((Position(0.0, 0.0), Velocity(1.0, 0.0)));
    let marked = world.spawn_bundle((Position(1.0, 0.0), Marker));
    let both = world.spawn_bundle((Position(2.0, 0.0), Velocity(1.0, 0.0), Marker));

    let entities = |world: &World| -> Vec<Entity> {
        let mut e: Vec<_> = world
            .query_ref_filtered::<Entity, (With<Position>, Without<Marker>)>()
            .collect();
        e.sort_by_key(|e| e.index());
        e
    };
    assert_eq!(entities(&world), vec![moving]);

    for pos in world.query_filtered::<&mut Position, With<Marker>>() {
        pos.1 = 5.0;
    }
    assert_eq!(world.get::<Position>(moving), Some(&Position(0.0, 0.0)));
    assert_eq!(world.get::<Position>(marked), Some(&Position(1.0, 5.0)));
    assert_eq!(world.get::<Position>(both), Some(&Position(2.0, 5.0)));

    assert_eq!(
        world.query_ref_filtered::<Entity, With<Name>>().count(),
        0,
        "With an unregistered component matches nothing"
    );
    assert_eq!(
        world.query_ref_filtered::<Entity, Without<Name>>().count(),
        3,
        "Without an unregistered component matches everything"
    );
}

#[test]
fn added_and_changed_track_ticks() {
    let mut world = World::new();
    let a = world.spawn_bundle(Position(0.0, 0.0));
    let b = world.spawn_bundle((Position(0.0, 0.0), Velocity(0.0, 0.0)));

    // Without a schedule, everything so far is new.
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Added<Position>>()
            .count(),
        2
    );

    world.clear_trackers();
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Added<Position>>()
            .count(),
        0
    );
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Changed<Position>>()
            .count(),
        0
    );

    // Mutable query access marks exactly the rows it yields.
    for pos in world.query_filtered::<&mut Position, With<Velocity>>() {
        pos.0 = 1.0;
    }
    let changed: Vec<_> = world
        .query_ref_filtered::<Entity, Changed<Position>>()
        .collect();
    assert_eq!(changed, vec![b]);
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Added<Position>>()
            .count(),
        0
    );

    // get_mut, insert-over and archetype moves keep or update ticks as expected.
    world.clear_trackers();
    world.get_mut::<Position>(a).unwrap().1 = 2.0;
    world.insert(b, Name("b".into())).unwrap(); // moves b; Position keeps its ticks
    let changed: Vec<_> = world
        .query_ref_filtered::<Entity, Changed<Position>>()
        .collect();
    assert_eq!(changed, vec![a]);
    let added: Vec<_> = world.query_ref_filtered::<Entity, Added<Name>>().collect();
    assert_eq!(added, vec![b]);

    world.clear_trackers();
    world.insert(a, Position(9.0, 9.0)).unwrap();
    let ticks = world.component_ticks::<Position>(a).unwrap();
    assert!(ticks.is_changed(world.last_change_tick()));
    assert!(!ticks.is_added(world.last_change_tick()));
}

#[test]
fn schedule_style_ticks_hide_a_systems_own_changes() {
    let mut world = World::new();
    let e = world.spawn_bundle(Position(0.0, 0.0));
    let mut writer_last_run = 0;
    let mut reader_last_run = 0;

    // Writer runs: sees the spawn as added, changes the value.
    world.set_last_change_tick(writer_last_run);
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Added<Position>>()
            .count(),
        1
    );
    world.get_mut::<Position>(e).unwrap().0 = 1.0;
    writer_last_run = world.increment_change_tick();

    // Reader runs after: sees the change.
    world.set_last_change_tick(reader_last_run);
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Changed<Position>>()
            .count(),
        1
    );
    reader_last_run = world.increment_change_tick();

    // Writer runs again: its own earlier change is not reported back to it.
    world.set_last_change_tick(writer_last_run);
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Changed<Position>>()
            .count(),
        0
    );
    world.increment_change_tick();

    // Reader again: nothing new.
    world.set_last_change_tick(reader_last_run);
    assert_eq!(
        world
            .query_ref_filtered::<Entity, Changed<Position>>()
            .count(),
        0
    );
}

#[test]
fn command_queues_apply_in_order() {
    let mut world = World::new();
    let e = world.spawn_bundle(Position(0.0, 0.0));
    let mut commands = CommandQueue::default();
    for (entity, _) in world.query::<(Entity, &Position)>() {
        commands.insert(entity, Velocity(3.0, 0.0));
        commands.remove::<Position>(entity);
    }
    commands.spawn_bundle((Position(7.0, 0.0), Marker));
    assert_eq!(commands.len(), 3);
    commands.apply(&mut world);
    assert!(commands.is_empty());
    assert_eq!(world.get::<Velocity>(e), Some(&Velocity(3.0, 0.0)));
    assert!(!world.has::<Position>(e));
    assert_eq!(
        world
            .query_ref_filtered::<&Position, With<Marker>>()
            .count(),
        1
    );

    // The world's own queue, including commands queued by commands.
    world.commands().push(move |world| {
        world.commands().despawn(e);
    });
    world.apply_commands();
    assert!(!world.is_alive(e));
    assert!(world.commands().is_empty());
}

#[test]
fn non_send_resources() {
    use std::rc::Rc;
    let mut world = World::new();
    let shared = Rc::new(5);
    assert!(world.insert_non_send(Rc::clone(&shared)).is_none());
    assert_eq!(**world.non_send::<Rc<i32>>().unwrap(), 5);
    let value = world.non_send_scope::<Rc<i32>, _>(|world, rc| {
        world.spawn_bundle(Position(**rc as f32, 0.0));
        **rc + 1
    });
    assert_eq!(value, 6);
    assert_eq!(Rc::strong_count(&shared), 2);
    world.remove_non_send::<Rc<i32>>();
    assert_eq!(Rc::strong_count(&shared), 1);
    assert!(world.non_send_mut::<Rc<i32>>().is_none());
}

#[test]
fn many_entities_stress() {
    let mut world = World::new();
    let entities: Vec<_> = (0..2000u32)
        .map(|i| world.spawn_bundle(Position(i as f32, 0.0)))
        .collect();
    for (i, &e) in entities.iter().enumerate() {
        if i % 2 == 0 {
            world.despawn(e);
        } else if i % 3 == 0 {
            world.insert(e, Velocity(i as f32, 0.0)).unwrap();
        }
    }
    let total: f32 = world.query_ref::<&Position>().map(|p| p.0).sum();
    let expected: f32 = (0..2000).filter(|i| i % 2 == 1).map(|i| i as f32).sum();
    assert_eq!(total, expected);
    for (pos, vel) in world.query::<(&Position, &Velocity)>() {
        assert_eq!(pos.0, vel.0);
    }
}

// ----- Resources ----------------------------------------------------------------------

#[derive(Debug, PartialEq)]
struct Gravity(f32);

#[test]
fn resources_and_scope() {
    let mut world = World::new();
    assert_eq!(world.insert_resource(Gravity(9.8)), None);
    assert_eq!(world.insert_resource(Gravity(1.6)), Some(Gravity(9.8)));
    world.resource_mut::<Gravity>().unwrap().0 *= 2.0;
    assert_eq!(world.resource::<Gravity>(), Some(&Gravity(3.2)));

    let e = world.spawn_bundle(Velocity(0.0, 0.0));
    world.resource_scope::<Gravity, _>(|world, gravity| {
        for vel in world.query::<&mut Velocity>() {
            vel.1 -= gravity.0;
        }
    });
    assert_eq!(world.get::<Velocity>(e), Some(&Velocity(0.0, -3.2)));
    assert_eq!(world.remove_resource::<Gravity>(), Some(Gravity(3.2)));
    assert_eq!(world.resource::<Gravity>(), None);
}

#[test]
fn non_send_resources_belong_to_the_worlds_own_thread() {
    struct Handle(u32);

    let mut world = World::new();
    world.insert_non_send(Handle(7));
    assert_eq!(world.non_send::<Handle>().unwrap().0, 7);

    // The world is `Sync`, so a worker may hold `&World` — but reaching a non-Send resource
    // from there panics instead of racing.
    let refused = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    world.non_send::<Handle>().is_some()
                }))
            })
            .join()
            .expect("the worker joins")
    });
    assert!(
        refused.is_err(),
        "a non-Send resource was reachable off-thread"
    );
    // The world is unharmed on its own thread.
    assert_eq!(world.non_send::<Handle>().unwrap().0, 7);
}

#[test]
fn splitting_a_query_visits_exactly_what_a_serial_walk_visits() {
    struct A(u32);
    impl Component for A {}
    struct B;
    impl Component for B {}

    let mut world = World::new();
    // Two archetypes, so the split has a boundary it must not cross.
    for i in 0..250u32 {
        world.spawn_bundle(A(i));
    }
    for i in 250..400u32 {
        world.spawn_bundle((A(i), B));
    }

    let serial: Vec<u32> = world.query_ref::<&A>().map(|a| a.0).collect();
    assert_eq!(serial.len(), 400);

    for chunk_size in [1, 7, 64, 250, 1000] {
        let chunks = world.query::<&A>().split(chunk_size);
        assert!(chunks.iter().all(|chunk| chunk.len() <= chunk_size));
        // Offsets are the serial walk's row numbers, in order.
        let mut expected_offset = 0;
        for chunk in &chunks {
            assert_eq!(chunk.offset(), expected_offset);
            expected_offset += chunk.len();
        }
        assert_eq!(expected_offset, 400);
        let walked: Vec<u32> = chunks.into_iter().flatten().map(|a| a.0).collect();
        assert_eq!(walked, serial, "chunk size {chunk_size}");
    }
}

#[test]
fn a_parallel_walk_builds_what_a_serial_walk_builds() {
    struct Value(i64);
    impl Component for Value {}

    let mut world = World::new();
    for i in 0..5000i64 {
        world.spawn_bundle(Value(i));
    }

    // Collect per chunk and concatenate: the order is the serial order, whatever ran first.
    let parallel: Vec<i64> = world
        .query::<&Value>()
        .par_map(97, |chunk| chunk.map(|v| v.0).collect::<Vec<_>>())
        .into_iter()
        .flatten()
        .collect();
    let serial: Vec<i64> = world.query_ref::<&Value>().map(|v| v.0).collect();
    assert_eq!(parallel, serial);

    // And writing through the chunks reaches the world.
    world.query::<&mut Value>().par_for_each(97, |chunk| {
        for value in chunk {
            value.0 *= 2;
        }
    });
    let doubled: Vec<i64> = world.query_ref::<&Value>().map(|v| v.0).collect();
    assert_eq!(doubled, serial.iter().map(|v| v * 2).collect::<Vec<_>>());
}

#[test]
fn a_split_keeps_the_filter() {
    struct Value(u32);
    impl Component for Value {}
    struct Tagged;
    impl Component for Tagged {}

    let mut world = World::new();
    for i in 0..100u32 {
        if i % 3 == 0 {
            world.spawn_bundle((Value(i), Tagged));
        } else {
            world.spawn_bundle(Value(i));
        }
    }
    let walked: Vec<u32> = world
        .query_filtered::<&Value, With<Tagged>>()
        .split(8)
        .into_iter()
        .flatten()
        .map(|v| v.0)
        .collect();
    let serial: Vec<u32> = world
        .query_ref_filtered::<&Value, With<Tagged>>()
        .map(|v| v.0)
        .collect();
    assert_eq!(walked, serial);
    assert_eq!(walked.len(), 34);
}

#[test]
#[should_panic(expected = "split a query before iterating it")]
fn splitting_part_way_through_is_refused() {
    struct Value(#[allow(dead_code)] u32);
    impl Component for Value {}

    let mut world = World::new();
    world.spawn_bundle(Value(1));
    world.spawn_bundle(Value(2));
    let mut query = world.query::<&Value>();
    let _first = query.next();
    let _ = query.split(1);
}

/// `entities_with` follows components through archetype moves and lists archetypes in the
/// order they were created, which is the order callbacks run in.
#[test]
fn entities_with_follows_components_across_archetypes() {
    let mut world = World::new();
    let id = world.register_component::<Position>();
    assert!(
        world.entities_with(id).is_empty(),
        "no archetype has it yet"
    );

    let a = world.spawn_bundle((Position(1.0, 0.0),));
    let b = world.spawn_bundle((Position(2.0, 0.0), Name("b".into())));
    let c = world.spawn_bundle((Name("c".into()),));
    assert_eq!(world.entities_with(id), vec![a, b]);

    // Adding the component moves `c` into an archetype that has it; removing it moves `a` out.
    world.insert(c, Position(3.0, 0.0)).unwrap();
    assert_eq!(world.entities_with(id), vec![a, b, c]);
    world.remove::<Position>(a);
    assert_eq!(world.entities_with(id), vec![b, c]);
    world.despawn(b);
    assert_eq!(world.entities_with(id), vec![c]);
}

/// What a script's transform write costs in lookups. `host_set_transform` asks
/// `has::<Parent>` and then `get_mut::<Transform>` for the same entity in the same
/// archetype, so each of the two pays a `TypeId` hash, an entity location and a binary
/// search over the archetype's components. This prints what each step costs, so a fused
/// lookup can be judged against the crossing it would sit in.
///
/// `cargo test -p ackee_ecs --release --test world benchmark_component_lookup -- --ignored --nocapture`
#[test]
#[ignore = "a benchmark"]
fn benchmark_component_lookup() {
    /// The size of a `Transform`: three vectors and a quaternion.
    #[derive(Debug, Clone, Copy, Default)]
    struct Pose([f32; 10]);
    impl Component for Pose {}

    /// Stands in for `Parent`: what the write checks for and a root does not have.
    #[derive(Debug, Clone, Copy)]
    struct Parented;
    impl Component for Parented {}

    // Enough entities across a few archetypes that a lookup is not answered from one cache
    // line, as a scene's would not be.
    let mut world = World::new();
    world.register_component::<Pose>();
    world.register_component::<Parented>();
    let mut roots = Vec::new();
    for i in 0..10_000u64 {
        match i % 4 {
            0 => roots.push(world.spawn_bundle((Pose::default(),))),
            1 => {
                world.spawn_bundle((Pose::default(), Parented));
            }
            2 => {
                world.spawn_bundle((Pose::default(), Position(1.0, 2.0)));
            }
            _ => {
                world.spawn_bundle((Position(1.0, 2.0), Velocity(0.0, 0.0)));
            }
        }
    }

    let mut time = |name: &str, f: &mut dyn FnMut(&mut World, Entity) -> u64| {
        let mut best = f64::MAX;
        for _ in 0..7 {
            let start = std::time::Instant::now();
            let mut acc = 0u64;
            for &entity in &roots {
                acc += f(&mut world, entity);
            }
            let ns = start.elapsed().as_nanos() as f64 / roots.len() as f64;
            std::hint::black_box(acc);
            best = best.min(ns);
        }
        println!("BENCH {name:34} {best:.2} ns");
    };

    time("has::<Parented> (absent)", &mut |w, e| {
        u64::from(w.has::<Parented>(e))
    });
    time("get_mut::<Pose>", &mut |w, e| {
        w.get_mut::<Pose>(e).map_or(0, |p| p.0[0] as u64)
    });
    time("both, as set_transform does", &mut |w, e| {
        let parented = w.has::<Parented>(e);
        let wrote = w.get_mut::<Pose>(e).map_or(0, |p| {
            p.0[0] += 1.0;
            1
        });
        u64::from(parented) + wrote
    });
    time("get::<Pose> (shared, no mark)", &mut |w, e| {
        w.get::<Pose>(e).map_or(0, |p| p.0[0] as u64)
    });
}

#[test]
fn any_with_answers_without_collecting() {
    let mut world = World::new();
    let id = world.register_component::<Position>();
    let other = world.register_component::<Velocity>();
    assert!(!world.any_with(id), "no entity has it yet");

    let a = world.spawn_bundle((Position(1.0, 0.0),));
    let b = world.spawn_bundle((Position(2.0, 0.0), Velocity(0.0, 0.0)));
    assert!(world.any_with(id));
    assert!(world.any_with(other));

    // An archetype stays indexed after its last entity leaves, so the answer has to come
    // from the rows rather than from the index alone.
    world.despawn(b);
    assert!(world.any_with(id), "`a` still has it");
    assert!(!world.any_with(other), "the archetype is indexed but empty");

    world.remove::<Position>(a);
    assert!(!world.any_with(id));
    assert!(world.entities_with(id).is_empty(), "and it agrees");

    // A component nothing ever registered an archetype for.
    let unused = world.register_component::<Name>();
    assert!(!world.any_with(unused));
}

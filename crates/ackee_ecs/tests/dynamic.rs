//! Phase 26's groundwork: queries built from component ids, re-laying out a component type,
//! several components in one move, and resources keyed by id.
#![expect(unsafe_code, reason = "dynamic queries hand out raw column pointers")]

use std::alloc::Layout;
use std::ptr::NonNull;

use ackee_ecs::{
    Access, Changed, Component, ComponentDescriptor, ComponentId, DynamicQuery, DynamicTerm,
    Entity, SystemAccess, TermAccess, With, Without, World,
};

#[derive(Debug, Clone, Copy, PartialEq)]
struct Position(f32);
impl Component for Position {}
#[derive(Debug, Clone, Copy, PartialEq)]
struct Velocity(f32);
impl Component for Velocity {}
#[derive(Debug, Clone, Copy, PartialEq)]
struct Tag;
impl Component for Tag {}
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frozen;
impl Component for Frozen {}

/// A world of several archetypes with some rows changed since the last tick.
fn world() -> World {
    let mut world = World::new();
    for i in 0..37 {
        let e = world.spawn_bundle((Position(i as f32), Velocity(1.0)));
        if i % 3 == 0 {
            world.insert(e, Tag).unwrap();
        }
        if i % 5 == 0 {
            world.insert(e, Frozen).unwrap();
        }
    }
    world.clear_trackers();
    // Change every fourth velocity, so `Changed<Velocity>` is sparse.
    let changed: Vec<Entity> = world
        .query_ref::<Entity>()
        .enumerate()
        .filter(|(i, _)| i % 4 == 1)
        .map(|(_, e)| e)
        .collect();
    for e in changed {
        world.get_mut::<Velocity>(e).unwrap().0 = 2.0;
    }
    world
}

fn ids(world: &World) -> (ComponentId, ComponentId, ComponentId, ComponentId) {
    (
        world.component_id::<Position>().unwrap(),
        world.component_id::<Velocity>().unwrap(),
        world.component_id::<Tag>().unwrap(),
        world.component_id::<Frozen>().unwrap(),
    )
}

fn query(world: &World) -> DynamicQuery {
    let (position, velocity, tag, frozen) = ids(world);
    DynamicQuery::new(vec![
        DynamicTerm::new(position, TermAccess::Write),
        DynamicTerm::new(velocity, TermAccess::Read),
        DynamicTerm::new(tag, TermAccess::With),
        DynamicTerm::new(frozen, TermAccess::Without),
        DynamicTerm::new(velocity, TermAccess::Changed),
    ])
    .unwrap()
}

#[test]
fn a_dynamic_query_matches_the_typed_one_row_for_row_and_chunk_for_chunk() {
    for chunk_size in [1, 2, 5, 64] {
        let mut typed_world = world();
        typed_world.set_last_change_tick(typed_world.change_tick() - 1);
        let typed: Vec<(usize, usize, Vec<Entity>)> = typed_world
            .query_filtered::<(Entity, &mut Position, &Velocity), (With<Tag>, Without<Frozen>, Changed<Velocity>)>()
            .split(chunk_size)
            .into_iter()
            .map(|chunk| {
                let (offset, len) = (chunk.offset(), chunk.len());
                (offset, len, chunk.map(|(e, _, _)| e).collect())
            })
            .collect();

        let mut dynamic_world = world();
        dynamic_world.set_last_change_tick(dynamic_world.change_tick() - 1);
        let mut q = query(&dynamic_world);
        let mut columns = Vec::new();
        let dynamic: Vec<(usize, usize, Vec<Entity>)> = dynamic_world
            .query_dynamic(&mut q)
            .split(chunk_size)
            .into_iter()
            .map(|mut chunk| {
                let (offset, len) = (chunk.offset(), chunk.len());
                let mut rows = Vec::new();
                while let Some(run) = chunk.next_run(usize::MAX, &mut columns) {
                    assert_eq!(columns.len(), 2, "one column per fetched term");
                    rows.extend_from_slice(run.entities);
                }
                (offset, len, rows)
            })
            .collect();
        assert_eq!(typed, dynamic, "chunk size {chunk_size}");
        assert!(typed.iter().any(|(_, _, rows)| !rows.is_empty()));
    }
}

#[test]
fn a_dynamic_query_stamps_change_ticks_as_the_typed_one_does() {
    let ticks_of = |world: &World| -> Vec<(u64, u64)> {
        world
            .query_ref::<Entity>()
            .map(|e| {
                let t = world.component_ticks::<Position>(e).unwrap();
                (t.added, t.changed)
            })
            .collect()
    };

    let mut typed_world = world();
    typed_world.set_last_change_tick(typed_world.change_tick() - 1);
    typed_world.set_change_tick(typed_world.change_tick() + 10);
    for (position, _) in typed_world
        .query_filtered::<(&mut Position, &Velocity), (With<Tag>, Without<Frozen>, Changed<Velocity>)>()
    {
        position.0 += 1.0;
    }

    let mut dynamic_world = world();
    dynamic_world.set_last_change_tick(dynamic_world.change_tick() - 1);
    dynamic_world.set_change_tick(dynamic_world.change_tick() + 10);
    let mut q = query(&dynamic_world);
    let mut columns = Vec::new();
    for mut chunk in dynamic_world.query_dynamic(&mut q).split(3) {
        while let Some(run) = chunk.next_run(usize::MAX, &mut columns) {
            let p = columns[0].cast::<Position>();
            for row in 0..run.len {
                // SAFETY: column 0 is `Position`, `run.len` rows.
                unsafe { (*p.add(row)).0 += 1.0 };
            }
        }
    }
    assert_eq!(ticks_of(&typed_world), ticks_of(&dynamic_world));
    let positions = |w: &World| w.query_ref::<&Position>().map(|p| p.0).collect::<Vec<_>>();
    assert_eq!(positions(&typed_world), positions(&dynamic_world));
}

#[test]
fn a_marked_write_stamps_only_the_rows_it_marks() {
    let mut world = world();
    let (position, ..) = ids(&world);
    world.clear_trackers();
    let mut q =
        DynamicQuery::new(vec![DynamicTerm::new(position, TermAccess::WriteMarked)]).unwrap();
    let mut columns = Vec::new();
    let mut marked = 0;
    for mut chunk in world.query_dynamic(&mut q).chunks() {
        while let Some(run) = chunk.next_run(usize::MAX, &mut columns) {
            // Mark the first row of each run only.
            marked += chunk.mark_changed(0, 0, 1);
            assert!(run.len >= 1);
        }
    }
    let changed = world
        .query_ref_filtered::<Entity, Changed<Position>>()
        .count();
    assert_eq!(changed, marked);
    assert!(marked > 0 && marked < world.entity_count());
}

#[test]
fn an_aliasing_query_is_refused() {
    let world = world();
    let (position, ..) = ids(&world);
    let refused = DynamicQuery::new(vec![
        DynamicTerm::new(position, TermAccess::Write),
        DynamicTerm::new(position, TermAccess::Read),
    ]);
    assert!(refused.is_err());
    // A filter on the written component is not an alias.
    assert!(
        DynamicQuery::new(vec![
            DynamicTerm::new(position, TermAccess::Write),
            DynamicTerm::new(position, TermAccess::Changed),
        ])
        .is_ok()
    );
}

#[test]
fn the_archetype_cache_picks_up_archetypes_made_later() {
    let mut world = world();
    let (position, ..) = ids(&world);
    let mut q = DynamicQuery::new(vec![DynamicTerm::new(position, TermAccess::Read)]).unwrap();
    let before = world.query_dynamic(&mut q).entities().len();
    struct Late;
    impl Component for Late {}
    world.spawn_bundle((Position(0.0), Late));
    let after = world.query_dynamic(&mut q).entities().len();
    assert_eq!(after, before + 1);
    assert_eq!(
        q.matched_archetypes(),
        world
            .archetype_rows()
            .iter()
            .filter(|(c, _)| c.contains(&position))
            .count()
    );
}

#[test]
fn the_component_index_finds_what_a_full_scan_finds_in_the_same_order() {
    let world = world();
    let (position, _, tag, frozen) = ids(&world);
    for id in [position, tag, frozen] {
        let scanned: Vec<Entity> = world
            .query_ref::<Entity>()
            .filter(|&e| world.has_by_id(e, id))
            .collect();
        let mut indexed = world.entities_with(id);
        let mut scanned_sorted = scanned.clone();
        // Both walk archetypes in creation order; the typed walk does too.
        assert_eq!(indexed, scanned);
        assert_eq!(world.count_with(id), scanned.len());
        indexed.sort_by_key(|e| e.to_bits());
        scanned_sorted.sort_by_key(|e| e.to_bits());
        assert_eq!(indexed, scanned_sorted);
    }
}

/// A foreign data type: two floats, later three.
fn register_foreign(world: &mut World) -> ComponentId {
    // SAFETY: plain floats, no destructor.
    let descriptor =
        unsafe { ComponentDescriptor::new_foreign("game.Vec2", Layout::new::<[f32; 2]>(), None) };
    world.register_component_descriptor(descriptor).unwrap()
}

#[test]
fn a_relayout_keeps_every_entity_and_every_tick() {
    let mut world = World::new();
    let id = register_foreign(&mut world);
    let mut spawned = Vec::new();
    for i in 0..20 {
        let value = [i as f32, -(i as f32)];
        let ptr = NonNull::from(&value).cast::<u8>();
        // SAFETY: the value is a `[f32; 2]`, copied in.
        let e = unsafe { world.spawn_by_ids(&[(id, ptr)]) }.unwrap();
        if i % 2 == 0 {
            world.insert(e, Tag).unwrap();
        }
        world.increment_change_tick();
        spawned.push(e);
    }
    let ticks_before: Vec<_> = spawned
        .iter()
        .map(|&e| world.ticks_by_id(e, id).unwrap())
        .collect();

    let new_layout = Layout::new::<[f32; 3]>();
    let mut migrate = |old: *const u8, new: *mut u8| {
        // SAFETY: old is a `[f32; 2]`, new has room for a `[f32; 3]`.
        unsafe {
            let old = old.cast::<[f32; 2]>().read_unaligned();
            new.cast::<[f32; 3]>()
                .write_unaligned([old[0], old[1], 7.0]);
        }
    };
    // SAFETY: the migration writes a valid `[f32; 3]` for each old value; no destructors.
    let moved = unsafe { world.relayout_component(id, new_layout, None, &mut migrate) }.unwrap();
    assert_eq!(moved, 20);
    assert_eq!(world.component_descriptor(id).unwrap().layout(), new_layout);

    for (i, &e) in spawned.iter().enumerate() {
        assert!(world.is_alive(e));
        let ptr = world.get_by_id(e, id).unwrap();
        // SAFETY: the column now stores `[f32; 3]`s.
        let value = unsafe { ptr.cast::<[f32; 3]>().read() };
        assert_eq!(value, [i as f32, -(i as f32), 7.0]);
        assert_eq!(
            world.ticks_by_id(e, id).unwrap(),
            ticks_before[i],
            "entity {i}'s ticks"
        );
        assert_eq!(world.has::<Tag>(e), i % 2 == 0);
    }
    // New values take the new layout.
    let value = [1.0f32, 2.0, 3.0];
    // SAFETY: a `[f32; 3]` now.
    let e = unsafe { world.spawn_by_ids(&[(id, NonNull::from(&value).cast())]) }.unwrap();
    // SAFETY: as above.
    assert_eq!(
        unsafe { world.get_by_id(e, id).unwrap().cast::<[f32; 3]>().read() },
        value
    );
}

#[test]
fn a_rust_type_cannot_be_relaid_out() {
    let mut world = world();
    let (position, ..) = ids(&world);
    let mut migrate = |_: *const u8, _: *mut u8| {};
    // SAFETY: refused before anything moves.
    let result = unsafe {
        world.relayout_component(position, Layout::new::<[f32; 2]>(), None, &mut migrate)
    };
    assert!(result.is_err());
}

#[test]
fn several_components_go_in_with_one_move() {
    let mut world = World::new();
    let a = register_foreign(&mut world);
    world.register_component::<Position>();
    let position = world.component_id::<Position>().unwrap();
    let value = [1.0f32, 2.0];
    let p = Position(3.0);
    // SAFETY: values of each id's type, copied in.
    let e = unsafe {
        world.spawn_by_ids(&[
            (a, NonNull::from(&value).cast()),
            (position, NonNull::from(&p).cast()),
        ])
    }
    .unwrap();
    assert_eq!(world.get::<Position>(e), Some(&Position(3.0)));
    let before = world.archetype_rows().len();

    world.register_component::<Velocity>();
    world.register_component::<Tag>();
    let velocity = world.component_id::<Velocity>().unwrap();
    let tag = world.component_id::<Tag>().unwrap();
    let v = Velocity(4.0);
    let p2 = Position(5.0);
    // SAFETY: as above; Position is replaced, Velocity and Tag added.
    unsafe {
        world
            .insert_by_ids(
                e,
                &[
                    (velocity, NonNull::from(&v).cast()),
                    (position, NonNull::from(&p2).cast()),
                    (tag, NonNull::from(&Tag).cast()),
                ],
            )
            .unwrap();
    }
    assert_eq!(world.get::<Position>(e), Some(&Position(5.0)));
    assert_eq!(world.get::<Velocity>(e), Some(&Velocity(4.0)));
    assert!(world.has::<Tag>(e));
    // One new archetype, not one per component.
    assert_eq!(world.archetype_rows().len(), before + 1);

    // A duplicate is refused and nothing is taken.
    // SAFETY: refused before anything moves.
    let refused = unsafe {
        world.spawn_by_ids(&[
            (position, NonNull::from(&p).cast()),
            (position, NonNull::from(&p).cast()),
        ])
    };
    assert!(refused.is_err());
}

#[test]
fn dynamic_resources_are_keyed_by_id_and_kept_across_replacement() {
    let mut world = World::new();
    let layout = Layout::new::<u64>();
    let value = 41u64;
    // SAFETY: a plain u64.
    let id = unsafe {
        world.insert_dynamic_resource("game.Score", layout, (&raw const value).cast(), None)
    }
    .unwrap();
    assert_eq!(world.dynamic_resource_id("game.Score"), Some(id));
    // SAFETY: the resource is a u64.
    unsafe {
        *world
            .dynamic_resource_mut(id)
            .unwrap()
            .cast::<u64>()
            .as_ptr() += 1
    };
    // SAFETY: as above.
    assert_eq!(
        unsafe { world.dynamic_resource(id).unwrap().cast::<u64>().read() },
        42
    );

    // Replacing keeps the id; a different layout is refused.
    let value = 7u64;
    // SAFETY: a u64.
    let again = unsafe {
        world.insert_dynamic_resource("game.Score", layout, (&raw const value).cast(), None)
    }
    .unwrap();
    assert_eq!(again, id);
    let small = 1u8;
    // SAFETY: a u8, refused.
    assert!(
        unsafe {
            world.insert_dynamic_resource("game.Score", Layout::new::<u8>(), &raw const small, None)
        }
        .is_err()
    );

    // A re-layout widens it.
    let mut migrate = |old: *const u8, new: *mut u8| {
        // SAFETY: old is a u64, new has room for two.
        unsafe {
            let old = old.cast::<u64>().read();
            new.cast::<[u64; 2]>().write([old, 99]);
        }
    };
    // SAFETY: the migration writes a valid `[u64; 2]`.
    unsafe { world.relayout_dynamic_resource(id, Layout::new::<[u64; 2]>(), None, &mut migrate) }
        .unwrap();
    // SAFETY: now a `[u64; 2]`.
    assert_eq!(
        unsafe {
            world
                .dynamic_resource(id)
                .unwrap()
                .cast::<[u64; 2]>()
                .read()
        },
        [7, 99]
    );

    assert!(world.remove_dynamic_resource(id));
    assert!(world.dynamic_resource(id).is_none());
    assert_eq!(
        world.dynamic_resource_id("game.Score"),
        Some(id),
        "the id stays reserved"
    );
}

#[test]
fn dynamic_resources_conflict_like_typed_ones() {
    let mut world = World::new();
    let value = 0u32;
    // SAFETY: a plain u32.
    let id = unsafe {
        world.insert_dynamic_resource(
            "game.Count",
            Layout::new::<u32>(),
            (&raw const value).cast(),
            None,
        )
    }
    .unwrap();
    let mut reader = Access::default();
    reader.dynamic_resource_read(id);
    let mut reader_too = Access::default();
    reader_too.dynamic_resource_read(id);
    let mut writer = Access::default();
    writer.dynamic_resource_write(id);
    assert!(!reader.conflicts_with(&reader_too));
    assert!(reader.conflicts_with(&writer));
    assert!(writer.conflicts_with(&reader));

    // Through a view: a read-only declaration gets no write pointer.
    let access =
        SystemAccess::from_access(reader.clone(), vec!["game.Count".into()]).resolve(&mut world);
    let mut view = world.system_view(&access, "reader");
    assert!(view.dynamic_resource(id).is_some());
    assert!(view.dynamic_resource_mut(id).is_none());
}

#[test]
fn a_view_walks_a_dynamic_query_it_declared() {
    let mut world = world();
    let (position, velocity, ..) = ids(&world);
    let mut q = DynamicQuery::new(vec![
        DynamicTerm::new(position, TermAccess::Write),
        DynamicTerm::new(velocity, TermAccess::Read),
    ])
    .unwrap();
    let access = SystemAccess::from_access(q.access().clone(), vec![]).resolve(&mut world);
    let mut view = world.system_view(&access, "move");
    assert_eq!(view.query_dynamic(&mut q).entities().len(), 37);
}

#[test]
#[should_panic(expected = "did not declare")]
fn a_view_refuses_an_undeclared_dynamic_query() {
    let mut world = world();
    let (position, velocity, ..) = ids(&world);
    let mut q = DynamicQuery::new(vec![DynamicTerm::new(position, TermAccess::Write)]).unwrap();
    let mut declared = Access::default();
    declared.read(velocity);
    let access = SystemAccess::from_access(declared, vec![]).resolve(&mut world);
    let mut view = world.system_view(&access, "move");
    let _ = view.query_dynamic(&mut q).entities();
}

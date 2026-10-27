//! Replication at scale (Phase 88c): field conditions, groups and connection filters,
//! spectators, dormancy, arrays sent element by element, adaptive budgets, and the parallel
//! per-client pass, which must make the bytes the serial one does.

use std::sync::Arc;
use std::time::Instant;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_net::registry::{FieldCondition, ReplicationRegistry, ReplicationSource};
use ackee_net::snapshot::{
    EntityValues, MAX_BUDGET_BYTES, ReplicatedEntity, SNAPSHOT_BUDGET_BYTES, ScaleSettings,
    SnapshotClient, Snapshotter,
};
use ackee_net::{NetId, Owner, PeerId, Relevancy, Replicated};
use ackee_reflect::{FieldDesc, FieldFlags, FieldMeta, PropertyValue, TypeDesc};

#[derive(Debug, Clone)]
struct Values(Vec<PropertyValue>);
impl Component for Values {}

#[derive(Debug)]
struct Source;

impl ReplicationSource for Source {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<Values>(entity)
    }
    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        world.get::<Values>(entity).map(|v| v.0.clone())
    }
    fn write(&self, _: &mut World, _: Entity, _: usize, _: &PropertyValue) -> Result<(), String> {
        Ok(())
    }
}

fn field(name: &str, ty: TypeDesc, flags: FieldFlags) -> FieldDesc {
    FieldDesc {
        name: name.into(),
        ty,
        offset: 0,
        meta: FieldMeta {
            flags: FieldFlags::REPLICATED | flags,
            ..FieldMeta::default()
        },
    }
}

/// A pawn: `aim` (skip owner), `ammo` (owner only), `hp`, `skin` (initial only), sorted so.
fn pawn_registry() -> ReplicationRegistry {
    let mut registry = ReplicationRegistry::new();
    registry.register(
        "Pawn",
        vec![
            field("hp", TypeDesc::I32, FieldFlags::default()),
            field("ammo", TypeDesc::I32, FieldFlags::REP_OWNER_ONLY),
            field("aim", TypeDesc::F32, FieldFlags::REP_SKIP_OWNER),
            field("skin", TypeDesc::String, FieldFlags::REP_INITIAL_ONLY),
        ],
        Source,
    );
    registry
}

fn pawn(owner: PeerId, aim: f32, ammo: i32, hp: i32, skin: &str) -> ReplicatedEntity {
    ReplicatedEntity::new(
        NetId(1),
        Vec3::ZERO,
        Replicated {
            owner: Owner::Client(owner),
            ..Replicated::default()
        },
        vec![(
            0,
            vec![
                PropertyValue::F32(aim),
                PropertyValue::I32(ammo),
                PropertyValue::I32(hp),
                PropertyValue::String(skin.into()),
            ],
        )],
    )
}

/// What a client holds for entity `id`.
fn held(client: &SnapshotClient, id: u32) -> Vec<PropertyValue> {
    client.values(NetId(id)).expect("held")[0].1.clone()
}

#[test]
fn a_field_condition_shows_each_client_what_it_may_have() {
    let registry = pawn_registry();
    assert_eq!(registry.condition(0, 0), FieldCondition::SkipOwner);
    assert_eq!(registry.condition(0, 1), FieldCondition::OwnerOnly);
    assert_eq!(registry.condition(0, 2), FieldCondition::Always);
    assert_eq!(registry.condition(0, 3), FieldCondition::InitialOnly);
    let world = World::new();
    let (owner, other) = (PeerId(1), PeerId(2));
    let mut server = Snapshotter::new();
    let mut clients = [SnapshotClient::new(), SnapshotClient::new()];

    let mut tick = 1;
    let mut send = |server: &mut Snapshotter, entities: &[ReplicatedEntity], tick: u64| {
        server.begin(entities);
        for (peer, client) in [owner, other].into_iter().zip(&mut clients) {
            let built = server.build(peer, tick, None, entities, &registry, &world);
            client.decode(&built.bytes, &registry, &world).unwrap();
            server.ack(peer, tick);
        }
        [held(&clients[0], 1), held(&clients[1], 1)]
    };
    let first = send(&mut server, &[pawn(owner, 0.5, 30, 100, "red")], tick);
    assert_eq!(
        first[0],
        [
            PropertyValue::F32(0.5),
            PropertyValue::I32(30),
            PropertyValue::I32(100),
            PropertyValue::String("red".into())
        ],
        "the owner gets everything the first time"
    );
    assert_eq!(
        first[1][1],
        PropertyValue::I32(0),
        "the others never see the ammo"
    );

    tick += 1;
    let later = send(&mut server, &[pawn(owner, 0.9, 12, 80, "blue")], tick);
    assert_eq!(
        later[0],
        [
            PropertyValue::F32(0.5),
            PropertyValue::I32(12),
            PropertyValue::I32(80),
            PropertyValue::String("red".into())
        ],
        "the owner keeps its own aim and the first skin"
    );
    assert_eq!(
        later[1],
        [
            PropertyValue::F32(0.9),
            PropertyValue::I32(0),
            PropertyValue::I32(80),
            PropertyValue::String("red".into())
        ],
        "the others follow the aim, never the ammo, and keep the first skin"
    );

    // Set by name, a condition holds over the flags.
    let mut registry = pawn_registry();
    registry.set_condition("Pawn", "hp", FieldCondition::OwnerOnly);
    assert_eq!(registry.condition(0, 2), FieldCondition::OwnerOnly);
    registry.set_condition("Pawn", "aim", FieldCondition::Always);
    assert_eq!(registry.condition(0, 0), FieldCondition::Always);
}

/// A thing at `x` along the x axis, with one integer.
fn thing(id: u32, x: f32, n: i32) -> ReplicatedEntity {
    ReplicatedEntity::new(
        NetId(id),
        Vec3::new(x, 0.0, 0.0),
        Replicated::default(),
        vec![(0, vec![PropertyValue::I32(n)])],
    )
}

fn number_registry() -> ReplicationRegistry {
    let mut registry = ReplicationRegistry::new();
    registry.register(
        "Number",
        vec![field("n", TypeDesc::I32, FieldFlags::default())],
        Source,
    );
    registry
}

fn sent_ids(registry: &ReplicationRegistry, bytes: &[u8]) -> Vec<NetId> {
    let mut client = SnapshotClient::new();
    let mut ids = client.decode(bytes, registry, &World::new()).unwrap().new;
    ids.sort();
    ids
}

#[test]
fn groups_a_filter_and_spectators_decide_who_gets_an_entity() {
    let registry = number_registry();
    let world = World::new();
    let (red, blue, spectator) = (PeerId(1), PeerId(2), PeerId(3));
    let mut entities = vec![
        thing(1, 0.0, 1),
        thing(2, 0.0, 2),
        thing(3, 0.0, 3),
        thing(4, 0.0, 4),
    ];
    entities[1].groups = 1; // red team's marker
    entities[2].groups = 2; // blue team's marker
    entities[3].groups = 2;
    entities[3].replicated.owner = Owner::Client(red); // a blue thing red owns
    let mut server = Snapshotter::new();
    server.set_groups(red, 1);
    server.set_groups(blue, 2 | 4);
    server.set_sees_everything(spectator, true);
    server.begin(&entities);
    let build = |server: &mut Snapshotter, peer| {
        server
            .build(peer, 1, None, &entities, &registry, &world)
            .bytes
    };
    let ids = |list: &[u32]| list.iter().map(|&i| NetId(i)).collect::<Vec<_>>();
    assert_eq!(
        sent_ids(&registry, &build(&mut server, red)),
        ids(&[1, 2, 4])
    );
    assert_eq!(
        sent_ids(&registry, &build(&mut server, blue)),
        ids(&[1, 3, 4])
    );
    assert_eq!(
        sent_ids(&registry, &build(&mut server, spectator)),
        ids(&[1, 2, 3, 4])
    );
    assert_eq!(server.groups(blue), 6);

    // A connection filter: blue may not have thing 1; owners and spectators are not asked.
    server.set_filter(Some(Arc::new(move |peer, entity: &ReplicatedEntity| {
        !(peer == blue && entity.id == NetId(1))
    })));
    assert_eq!(sent_ids(&registry, &build(&mut server, blue)), ids(&[3, 4]));
    assert_eq!(
        sent_ids(&registry, &build(&mut server, spectator)),
        ids(&[1, 2, 3, 4])
    );
}

#[test]
fn a_dormant_entity_costs_nothing_until_it_wakes_or_is_flushed() {
    let registry = number_registry();
    let world = World::new();
    let peer = PeerId(1);
    let mut server = Snapshotter::new();
    let mut client = SnapshotClient::new();
    let mut entities: Vec<ReplicatedEntity> = (1..=50).map(|i| thing(i, 0.0, 0)).collect();
    for entity in &mut entities {
        entity.dormant = Some(0);
    }
    let mut step = |server: &mut Snapshotter, entities: &[ReplicatedEntity], tick: u64| {
        server.begin(entities);
        let built = server.build(peer, tick, None, entities, &registry, &world);
        client.decode(&built.bytes, &registry, &world).unwrap();
        server.ack(peer, tick);
        (
            built.changed,
            client.values(NetId(7)).unwrap()[0].1[0].clone(),
        )
    };
    step(&mut server, &entities, 1);
    // Compared once against what the client holds, then settled.
    assert_eq!(step(&mut server, &entities, 2).0, 0);
    // A dormant entity's values are frozen; were they to differ, the settled one is not even
    // compared, which is what makes sleeping cheap.
    entities[6].values[0].1[0] = PropertyValue::I32(77);
    assert_eq!(
        step(&mut server, &entities, 3),
        (0, PropertyValue::I32(0)),
        "not compared while it sleeps"
    );
    // A flush sends what it is now, and it sleeps again.
    entities[6].dormant = Some(1);
    assert_eq!(step(&mut server, &entities, 4), (1, PropertyValue::I32(77)));
    assert_eq!(step(&mut server, &entities, 5), (0, PropertyValue::I32(77)));
    entities[6].values[0].1[0] = PropertyValue::I32(78);
    assert_eq!(step(&mut server, &entities, 6), (0, PropertyValue::I32(77)));
    // Awake, every change goes.
    entities[6].dormant = None;
    assert_eq!(step(&mut server, &entities, 7), (1, PropertyValue::I32(78)));
}

#[test]
fn a_dormant_entity_whose_change_waited_for_room_is_not_lost() {
    // The budget defers a change of an entity that then sleeps: its frozen values must still
    // reach the client once there is room.
    let registry = number_registry();
    let world = World::new();
    let peer = PeerId(1);
    let mut server = Snapshotter::new();
    let mut client = SnapshotClient::new();
    let mut entities: Vec<ReplicatedEntity> = (1..=400).map(|i| thing(i, 0.0, 0)).collect();
    let mut tick = 0;
    let mut step = |server: &mut Snapshotter, entities: &[ReplicatedEntity]| {
        tick += 1;
        server.begin(entities);
        let built = server.build(peer, tick, None, entities, &registry, &world);
        client.decode(&built.bytes, &registry, &world).unwrap();
        server.ack(peer, tick);
        built.deferred
    };
    step(&mut server, &entities);
    for entity in &mut entities {
        entity.values[0].1[0] = PropertyValue::I32(1_000_000);
        entity.dormant = Some(0);
    }
    assert!(step(&mut server, &entities) > 0, "more changes than room");
    for _ in 0..20 {
        step(&mut server, &entities);
    }
    for id in 1..=400 {
        assert_eq!(
            client.values(NetId(id)).unwrap()[0].1[0],
            PropertyValue::I32(1_000_000),
            "entity {id}"
        );
    }
}

fn list_registry(fixed: bool) -> ReplicationRegistry {
    let element = Box::new(TypeDesc::Vec3);
    let ty = match fixed {
        true => TypeDesc::FixedArray(element, 64),
        false => TypeDesc::Array(element),
    };
    let desc = field("points", ty, FieldFlags::default());
    let mut registry = ReplicationRegistry::new();
    registry.register("Path", vec![desc], Source);
    registry
}

fn path(points: &[[f32; 3]]) -> ReplicatedEntity {
    ReplicatedEntity::new(
        NetId(9),
        Vec3::ZERO,
        Replicated::default(),
        vec![(
            0,
            vec![PropertyValue::Array(
                points.iter().map(|p| PropertyValue::Vec3(*p)).collect(),
            )],
        )],
    )
}

#[test]
fn a_changed_array_goes_element_by_element() {
    for fixed in [false, true] {
        let registry = list_registry(fixed);
        let world = World::new();
        let peer = PeerId(1);
        let mut server = Snapshotter::new();
        let mut client = SnapshotClient::new();
        let mut points: Vec<[f32; 3]> = (0..64).map(|i| [i as f32, 0.5, -(i as f32)]).collect();
        let mut tick = 0;
        let mut send = |server: &mut Snapshotter, points: &[[f32; 3]]| {
            tick += 1;
            let entities = [path(points)];
            server.begin(&entities);
            let built = server.build(peer, tick, None, &entities, &registry, &world);
            client.decode(&built.bytes, &registry, &world).unwrap();
            server.ack(peer, tick);
            let held = client.values(NetId(9)).unwrap()[0].1[0].clone();
            (built.bytes.len(), held)
        };
        let (whole, _) = send(&mut server, &points);
        points[17] = [9.0, 9.0, 9.0];
        let (one, held) = send(&mut server, &points);
        assert!(one * 8 < whole, "one element: {one} bytes against {whole}");
        let PropertyValue::Array(items) = held else {
            panic!("an array")
        };
        assert_eq!(items[17], PropertyValue::Vec3([9.0, 9.0, 9.0]));
        assert_eq!(items[16], PropertyValue::Vec3([16.0, 0.5, -16.0]));
        if !fixed {
            // Longer and shorter arrays come right too.
            points.push([1.0, 2.0, 3.0]);
            let (_, held) = send(&mut server, &points);
            assert_eq!(held, path(&points).values[0].1[0]);
            points.truncate(10);
            points[3] = [-4.0, -4.0, -4.0];
            let (_, held) = send(&mut server, &points);
            assert_eq!(held, path(&points).values[0].1[0]);
        }
        // Everything changed: whole is shorter, and is what goes.
        for p in &mut points {
            p[1] += 1.0;
        }
        let (all, held) = send(&mut server, &points);
        assert!(all <= whole + 4, "{all} against {whole}");
        assert_eq!(held, path(&points).values[0].1[0]);
    }
}

#[test]
fn adaptive_budgets_grow_while_entities_wait_and_shrink_when_acks_fall_behind() {
    let registry = number_registry();
    let world = World::new();
    let peer = PeerId(1);
    let mut server = Snapshotter::new();
    server.set_settings(ScaleSettings {
        adaptive_budget: true,
        ..ScaleSettings::default()
    });
    assert_eq!(server.budget(peer), SNAPSHOT_BUDGET_BYTES);
    let mut entities: Vec<ReplicatedEntity> = (1..=2000).map(|i| thing(i, 0.0, 0)).collect();
    server.begin(&entities);
    server.build(peer, 1, None, &entities, &registry, &world);
    server.ack(peer, 1);
    let mut tick = 1;
    for round in 1..=40 {
        tick += 1;
        for entity in &mut entities {
            entity.values[0].1[0] = PropertyValue::I32(round * 100_000);
        }
        server.begin(&entities);
        let built = server.build(peer, tick, None, &entities, &registry, &world);
        assert!(built.bytes.len() <= built.budget + 8);
        server.ack(peer, tick);
    }
    assert_eq!(server.budget(peer), MAX_BUDGET_BYTES, "grown to the most");
    // No acknowledgements for a while: it backs off.
    for _ in 0..12 {
        tick += 1;
        server.begin(&entities);
        server.build(peer, tick, None, &entities, &registry, &world);
    }
    assert!(server.budget(peer) < MAX_BUDGET_BYTES / 2);
    // And a lossy link keeps it down.
    server.ack(peer, tick);
    server.set_link_loss(peer, 0.2);
    let before = server.budget(peer);
    tick += 1;
    server.begin(&entities);
    server.build(peer, tick, None, &entities, &registry, &world);
    assert!(server.budget(peer) < before);
    // Off, every snapshot has the fixed budget.
    let mut fixed = Snapshotter::new();
    assert_eq!(fixed.budget(peer), SNAPSHOT_BUDGET_BYTES);
    fixed.begin(&entities);
    assert_eq!(
        fixed
            .build(peer, 1, None, &entities, &registry, &world)
            .budget,
        SNAPSHOT_BUDGET_BYTES
    );
}

/// `count` entities on a 400 m square, half of them distance-relevant, moving a little each
/// tick; and `clients` players among them.
fn crowd(count: u32, clients: u64, tick: u64) -> Vec<ReplicatedEntity> {
    (1..=count)
        .map(|i| {
            let angle = i as f32 * 2.399 + tick as f32 * 0.01;
            let radius = (i as f32).sqrt() * 9.0;
            let mut entity = ReplicatedEntity::new(
                NetId(i),
                Vec3::new(angle.cos() * radius, 0.0, angle.sin() * radius),
                Replicated::default(),
                vec![(
                    0,
                    vec![PropertyValue::I32(((i as u64 * 7 + tick) % 50) as i32)],
                )],
            );
            if i % 2 == 0 {
                entity.replicated.relevancy = Relevancy::Distance(60.0);
            }
            if u64::from(i) <= clients {
                entity.replicated.owner = Owner::Client(PeerId(u64::from(i)));
            }
            entity
        })
        .collect()
}

fn view(peer: PeerId, entities: &[ReplicatedEntity]) -> Option<Vec3> {
    entities
        .iter()
        .find(|e| e.replicated.owner == Owner::Client(peer))
        .map(|e| e.position)
}

#[test]
fn the_parallel_pass_makes_the_bytes_the_serial_one_does() {
    let registry = number_registry();
    let world = World::new();
    let clients = 64u64;
    let mut serial = Snapshotter::new();
    serial.set_settings(ScaleSettings {
        parallel_from: 0,
        ..ScaleSettings::default()
    });
    let mut parallel = Snapshotter::new();
    parallel.set_settings(ScaleSettings {
        parallel_from: 2,
        adaptive_budget: false,
    });
    for tick in 1..=12u64 {
        let entities = crowd(800, clients, tick);
        let requests: Vec<(PeerId, Option<Vec3>)> = (1..=clients)
            .map(|c| (PeerId(c), view(PeerId(c), &entities)))
            .collect();
        serial.begin(&entities);
        parallel.begin(&entities);
        let a = serial.build_all(&requests, tick, &entities, &registry, &world, None);
        let b = parallel.build_all(&requests, tick, &entities, &registry, &world, None);
        for ((peer, _), (a, b)) in requests.iter().zip(a.iter().zip(&b)) {
            assert_eq!(a.bytes, b.bytes, "client {} at tick {tick}", peer.0);
        }
        // Each client acknowledges every other snapshot.
        if tick % 2 == 0 {
            for &(peer, _) in &requests {
                serial.ack(peer, tick);
                parallel.ack(peer, tick);
            }
        }
    }
    // And one client at a time makes the same bytes as all at once.
    let mut one = Snapshotter::new();
    let entities = crowd(800, clients, 1);
    one.begin(&entities);
    let built = one.build(
        PeerId(5),
        1,
        view(PeerId(5), &entities),
        &entities,
        &registry,
        &world,
    );
    let mut all = Snapshotter::new();
    all.begin(&entities);
    let requests: Vec<_> = (1..=clients)
        .map(|c| (PeerId(c), view(PeerId(c), &entities)))
        .collect();
    assert_eq!(
        all.build_all(&requests, 1, &entities, &registry, &world, None)[4].bytes,
        built.bytes
    );
}

/// A level's worth: `clients` players moving every tick, and props of which one in twenty
/// changes each tick and none moves.
fn arena(count: u32, clients: u64, tick: u64) -> Vec<ReplicatedEntity> {
    let mut entities = crowd(count, clients, 0);
    for entity in &mut entities {
        let i = u64::from(entity.id.0);
        let player = i <= clients;
        let n = match player {
            true => (i * 7 + tick) % 50,
            false => (i * 7 + (tick + i) / 20) % 50,
        };
        entity.values[0].1[0] = PropertyValue::I32(n as i32);
        if player {
            let angle = i as f32 + tick as f32 * 0.02;
            entity.position = Vec3::new(angle.cos() * 150.0, 0.0, angle.sin() * 150.0);
        }
    }
    entities
}

/// The snapshot pass's cost at 64 and 128 clients, for `docs/perf.md`: run with
/// `cargo nextest run -p ackee_net --release --test scale --run-ignored only --no-capture`.
#[test]
#[ignore = "a measurement; run on a quiet machine"]
fn snapshot_pass_cost_at_64_and_128_clients() {
    let registry = number_registry();
    let world = World::new();
    type Scene = fn(u32, u64, u64) -> Vec<ReplicatedEntity>;
    let scenes: [(&str, Scene); 2] = [
        ("an arena (players move, 5% of props change a tick)", arena),
        ("everything changing every tick", crowd),
    ];
    for (what, scene) in scenes {
        for clients in [64u64, 128] {
            for parallel_from in [0usize, 8] {
                let mut server = Snapshotter::new();
                server.set_settings(ScaleSettings {
                    parallel_from,
                    adaptive_budget: true,
                });
                let mut times = Vec::new();
                for tick in 1..=120u64 {
                    let entities = scene(2000, clients, tick);
                    let requests: Vec<_> = (1..=clients)
                        .map(|c| (PeerId(c), view(PeerId(c), &entities)))
                        .collect();
                    let started = Instant::now();
                    server.begin(&entities);
                    let built =
                        server.build_all(&requests, tick, &entities, &registry, &world, None);
                    times.push(started.elapsed().as_secs_f64() * 1000.0);
                    assert_eq!(built.len(), clients as usize);
                    for &(peer, _) in &requests {
                        server.ack(peer, tick);
                    }
                }
                // The first second is joining: everything is new to everyone.
                let mut steady = times.split_off(60);
                steady.sort_by(f64::total_cmp);
                let median = steady[steady.len() / 2];
                let worst = steady[steady.len() - 1];
                println!(
                    "{what}: {clients} clients, 2000 entities, {}: median {median:.3} ms ({:.0} fps), worst {worst:.3} ms",
                    if parallel_from == 0 {
                        "serial"
                    } else {
                        "parallel"
                    },
                    1000.0 / median
                );
            }
        }
    }
}

#[test]
fn values_held_match_values_sent_for_a_whole_crowd() {
    // A whole crowd's snapshots, applied, leave each client with exactly the values of the
    // entities relevant to it.
    let registry = number_registry();
    let world = World::new();
    let mut server = Snapshotter::new();
    let mut client = SnapshotClient::new();
    let peer = PeerId(3);
    let mut last: Vec<ReplicatedEntity> = Vec::new();
    // Ten ticks of everything changing, more than a snapshot holds; then still, until every
    // change that waited has gone.
    for tick in 1..=60u64 {
        let entities = crowd(500, 8, tick.min(10));
        server.begin(&entities);
        let built = server.build_all(
            &[(peer, view(peer, &entities))],
            tick,
            &entities,
            &registry,
            &world,
            None,
        );
        client.decode(&built[0].bytes, &registry, &world).unwrap();
        server.ack(peer, tick);
        last = entities;
    }
    let held_values: Vec<(NetId, EntityValues)> = last
        .iter()
        .filter(|e| server.is_relevant(peer, e.id))
        .filter_map(|e| Some((e.id, client.values(e.id)?.clone())))
        .collect();
    assert!(held_values.len() > 100);
    for (id, values) in held_values {
        let entity = last.iter().find(|e| e.id == id).unwrap();
        assert_eq!(values, entity.values, "{id:?}");
    }
}

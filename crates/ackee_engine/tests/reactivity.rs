//! Phase 66b: observers in the game's schedule.
//!
//! Two parallel systems queue structural changes from their own command queues; observers react
//! to them, and to each other, at the stage's flush. The chain gives the same world and the same
//! order of reactions with one worker thread and with four: each test is its own process under
//! nextest, so each configures the pool before anything starts it, and both must give the log
//! below.

use std::sync::{Arc, Mutex};

use ackee_ecs::{Component, Entity, SystemAccess, Trigger, World};
use ackee_engine::schedule::{Schedule, Stage, parallel_system};

#[derive(Debug, Default)]
struct Seed(u32);
impl Component for Seed {}

#[derive(Debug, Default)]
struct Sprout(u32);
impl Component for Sprout {}

#[derive(Debug, Default)]
struct Bloom;
impl Component for Bloom {}

/// Required by `Sprout`; only its presence is checked.
#[derive(Debug, Default)]
struct Health;
impl Component for Health {}

type Log = Arc<Mutex<Vec<String>>>;

fn chain() -> Vec<String> {
    let mut world = World::new();
    let log: Log = Log::default();
    let sprout = world.register_component::<Sprout>();
    let bloom = world.register_component::<Bloom>();
    // A sprout always comes with its health.
    world.require_default::<Sprout, Health>();
    {
        let log = log.clone();
        world.observe(
            Trigger::Added(sprout),
            Arc::new(move |world: &mut World, entity: Entity| {
                let n = world.get::<Sprout>(entity).map_or(0, |s| s.0);
                log.lock().unwrap().push(format!("sprout {n}"));
                if n.is_multiple_of(2) {
                    let _ = world.insert(entity, Bloom);
                }
            }),
        );
    }
    {
        let log = log.clone();
        world.observe(
            Trigger::Added(bloom),
            Arc::new(move |world: &mut World, entity: Entity| {
                let n = world.get::<Sprout>(entity).map_or(0, |s| s.0);
                let health = world.has::<Health>(entity);
                log.lock()
                    .unwrap()
                    .push(format!("bloom {n} health {health}"));
            }),
        );
    }
    for n in 0..8 {
        world.spawn_bundle(Seed(n));
    }

    let mut schedule = Schedule::new();
    // Two systems that cannot see each other's components, so they share a layer and run on
    // different workers where there are several; each sprouts half the seeds.
    for (label, parity) in [("sprout evens", 0), ("sprout odds", 1)] {
        schedule.add_system(
            Stage::Update,
            parallel_system(
                SystemAccess::new().reads::<Seed>().commands(),
                move |view: &mut ackee_ecs::SystemWorld<'_>| {
                    let seeds: Vec<(Entity, u32)> = view
                        .query::<(Entity, &Seed)>()
                        .filter(|(_, seed)| seed.0 % 2 == parity)
                        .map(|(entity, seed)| (entity, seed.0))
                        .collect();
                    for (entity, n) in seeds {
                        view.commands().insert(entity, Sprout(n));
                    }
                },
            )
            .label(label),
        );
    }
    schedule.run_stage(Stage::Update, &mut world);
    log.lock().unwrap().clone()
}

/// What the chain must say: the evens' system first in the serial order, then the odds', each
/// sprout's observers in the order its command was queued, and the blooms in the round after.
fn expected() -> Vec<String> {
    let mut lines: Vec<String> = [0, 2, 4, 6, 1, 3, 5, 7]
        .iter()
        .map(|n| format!("sprout {n}"))
        .collect();
    lines.extend(
        [0, 2, 4, 6]
            .iter()
            .map(|n| format!("bloom {n} health true")),
    );
    lines
}

#[test]
fn an_observer_chain_is_the_same_on_one_thread() {
    let _ = ackee_engine::core::tasks::configure(1);
    assert_eq!(chain(), expected());
}

#[test]
fn an_observer_chain_is_the_same_on_four_threads() {
    let _ = ackee_engine::core::tasks::configure(4);
    assert_eq!(chain(), expected());
}

fn headless_renderer() -> Option<ackee_engine::render::Renderer> {
    use ackee_engine::render::{RenderError, Renderer};
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// Phase 66b: a despawn through the engine (`game::despawn_entity`) runs the Removed observers
/// before Phase 30a's cleanup gives back what the entity holds. The observer reads the entity's
/// material from the renderer and its scene id from the map, and finds both; after the despawn
/// both are gone.
#[test]
fn a_despawn_runs_removed_observers_before_the_cleanup() {
    use ackee_engine::asset::MeshData;
    use ackee_engine::render::{MaterialDesc, MeshRenderer, Renderer};
    use ackee_engine::scene::Transform;
    use ackee_engine::scene::ids::{EntityMap, assign_scene_id};

    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mesh = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc::default());
    let mut world = World::new();
    world.insert_resource(renderer);
    let entity = world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    let id = assign_scene_id(&mut world, entity, Some(7));
    let log: Log = Log::default();
    let mesh_renderer = world.register_component::<MeshRenderer>();
    {
        let log = log.clone();
        world.observe(
            Trigger::Removed(mesh_renderer),
            Arc::new(move |world: &mut World, gone: Entity| {
                let held = world.get::<MeshRenderer>(gone).unwrap().material;
                let material = world
                    .resource::<Renderer>()
                    .unwrap()
                    .material_desc(held)
                    .is_some();
                let mapped = world
                    .resource::<EntityMap>()
                    .unwrap()
                    .entity(world, id)
                    .is_some_and(|e| e == gone);
                log.lock()
                    .unwrap()
                    .push(format!("material {material}, id mapped {mapped}"));
            }),
        );
    }
    assert!(ackee_engine::game::despawn_entity(&mut world, entity));
    assert_eq!(
        *log.lock().unwrap(),
        ["material true, id mapped true"],
        "the observer ran once, before the cleanup"
    );
    assert!(!world.is_alive(entity));
    assert!(
        world
            .resource::<Renderer>()
            .unwrap()
            .material_desc(material)
            .is_none(),
        "the cleanup freed the material after"
    );
    assert!(
        world
            .resource::<EntityMap>()
            .unwrap()
            .entity(&world, id)
            .is_none()
    );
}

//! Phase 67: crowds that walk, in the engine.
//!
//! A VAT crowd with a `walk` section becomes agents: spawned in their rectangle, sent to their
//! goals, steered around each other, and drawn as the crowd's members walking at their pace.
//! Gameplay's calls add, send and read agents. The same scene stepped the same way gives the same
//! members to the bit, with no renderer.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::crowds::{
    CrowdSim, NO_AGENT, activate_crowds, crowd_agent, crowd_agent_add, crowd_agent_count,
    crowd_agent_set_goal, crowd_arrived_count, step_crowds,
};
use ackee_engine::game::{GameAssets, clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render_extras::{VatCrowd, activate_vat_crowds, step_vat_crowds};
use ackee_engine::scene::format::SceneFile;

const SCENE: &str = r#"(
    entities: [
        (
            name: Some("Market"),
            vat_crowd: Some((
                vat: "robots.vat.ron",
                walk: Some((
                    agents: 200,
                    spawn: ((-10.0, -10.0), (10.0, 10.0)),
                    area: Some(((-30.0, -30.0), (30.0, 30.0))),
                    goals: [(20.0, 0.0), (-20.0, 0.0), (0.0, 20.0)],
                    seed: 7,
                )),
            )),
        ),
    ],
)"#;

fn assets() -> PathBuf {
    assets_named("market")
}

/// The market's assets in a scratch directory of their own, so tests running at once in
/// processes of their own do not clear each other's.
fn assets_named(name: &str) -> PathBuf {
    let dir = support::scratch("crowds", name);
    let models = dir.join("models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::copy(
        support::root().join("samples/ragdoll_playground_assets/models/robot.gltf"),
        models.join("robot.gltf"),
    )
    .unwrap();
    std::fs::copy(
        support::root().join("samples/ragdoll_playground_assets/robots.vat.ron"),
        dir.join("robots.vat.ron"),
    )
    .unwrap();
    dir
}

fn load(world: &mut World, dir: &Path) {
    clear_scene(world);
    world.insert_resource(GameAssets {
        root: dir.to_owned(),
        scene: dir.join("scene.ron"),
        save_dir: dir.join("saves"),
    });
    let file = SceneFile::parse(SCENE, &dir.join("scene.ron")).expect("the scene parses");
    spawn_scene(world, &file, dir).expect("the scene spawns");
    activate_vat_crowds(world);
    activate_crowds(world);
}

fn step(world: &mut World, steps: usize) {
    for _ in 0..steps {
        step_crowds(world);
        step_vat_crowds(world);
    }
}

#[test]
fn a_walking_crowd_spawns_heads_for_its_goals_and_repeats_to_the_bit() {
    let dir = assets();
    let mut world = World::new();
    load(&mut world, &dir);
    let market = support::named(&world, "Market");
    assert_eq!(crowd_agent_count(&world, market), 200);
    let walk = world
        .get::<VatCrowd>(market)
        .unwrap()
        .clip_index("Walk")
        .unwrap();
    assert_eq!(world.get::<VatCrowd>(market).unwrap().members.len(), 200);

    step(&mut world, 120);
    let vat = world.get::<VatCrowd>(market).unwrap();
    let walking = vat.members.iter().filter(|m| m.clip == walk).count();
    assert!(walking > 150, "most are walking: {walking}");
    // Agent 0 walks towards goal 0, its member with it.
    let agent = crowd_agent(&world, market, 0).unwrap();
    let sim = world.get::<CrowdSim>(market).unwrap();
    let member = &vat.members[sim.member_of(0).unwrap()];
    assert_eq!(agent.goal, Vec2::new(20.0, 0.0));
    assert_eq!(member.position.x, agent.position.x);
    assert_eq!(member.position.z, agent.position.y);

    // Gameplay adds one and sends it somewhere.
    let added = crowd_agent_add(
        &mut world,
        market,
        Vec2::new(0.0, -5.0),
        Vec2::new(0.0, -25.0),
    );
    assert_ne!(added, NO_AGENT);
    assert_eq!(crowd_agent_count(&world, market), 201);
    assert!(crowd_agent_set_goal(
        &mut world,
        market,
        added,
        Vec2::new(5.0, -25.0)
    ));
    let plain = world.spawn();
    assert_eq!(
        crowd_agent_add(&mut world, plain, Vec2::ZERO, Vec2::ZERO),
        NO_AGENT
    );

    // The rest of a minute: the farthest start is about 32 m from its goal at 1.4 m/s, and two
    // of the goals are on opposite sides, so two streams have to pass each other.
    step(&mut world, 3480);
    // About 67 agents share each goal point and none overlaps another, so only the first one
    // or two are within the half metre that counts as arrived; the rest stand packed round it,
    // which 67 agents of 0.3 m do within about 2.6 m.
    let sim = world.get::<CrowdSim>(market).unwrap();
    let farthest = sim
        .crowd
        .agents()
        .map(|(_, a)| a.position.distance(a.goal))
        .fold(0.0f32, f32::max);
    assert!(
        farthest < 6.0,
        "after a minute everyone is at their goal: {farthest} m"
    );
    let arrived = crowd_arrived_count(&world, market);
    assert!(arrived >= 4, "one at least at each goal: {arrived}");
    let hash = world.get::<VatCrowd>(market).unwrap().hash();

    // A second world stepped the same way agrees to the bit.
    let mut again = World::new();
    load(&mut again, &dir);
    let market_again = support::named(&again, "Market");
    step(&mut again, 120);
    let added_again = crowd_agent_add(
        &mut again,
        market_again,
        Vec2::new(0.0, -5.0),
        Vec2::new(0.0, -25.0),
    );
    crowd_agent_set_goal(&mut again, market_again, added_again, Vec2::new(5.0, -25.0));
    step(&mut again, 3480);
    assert_eq!(again.get::<VatCrowd>(market_again).unwrap().hash(), hash);
}

/// Phase 67: a removed agent's member stops where it stood and stands there, the idle clip at
/// its own pace, rather than walking on the spot; a new agent takes the freed slot and its
/// member; and the crowd's last member is freed outright.
#[test]
fn a_removed_agents_member_stands_and_the_last_is_freed() {
    use ackee_engine::crowds::crowd_agent_remove;
    let dir = assets_named("removed");
    let mut world = World::new();
    load(&mut world, &dir);
    let market = support::named(&world, "Market");
    step(&mut world, 60);
    let (walk, idle) = {
        let vat = world.get::<VatCrowd>(market).unwrap();
        (
            vat.clip_index("Walk").unwrap(),
            vat.clip_index("Idle").unwrap(),
        )
    };
    let member_of = |world: &World, agent: u32| {
        world
            .get::<CrowdSim>(market)
            .unwrap()
            .member_of(agent)
            .unwrap()
    };
    let index = member_of(&world, 5);
    assert_eq!(
        world.get::<VatCrowd>(market).unwrap().members[index].clip,
        walk
    );

    assert!(crowd_agent_remove(&mut world, market, 5));
    assert!(!crowd_agent_remove(&mut world, market, 5), "only once");
    let stood = world.get::<VatCrowd>(market).unwrap().members[index];
    assert_eq!((stood.clip, stood.speed), (idle, 1.0));
    step(&mut world, 30);
    let still = world.get::<VatCrowd>(market).unwrap().members[index];
    assert_eq!(still.position, stood.position, "it stays where it stood");
    assert_eq!(
        (still.clip, still.speed),
        (idle, 1.0),
        "standing, not walking"
    );

    // The slot and its member are used again.
    let again = crowd_agent_add(
        &mut world,
        market,
        Vec2::new(1.0, 1.0),
        Vec2::new(20.0, 0.0),
    );
    assert_eq!(again, 5);
    assert_eq!(member_of(&world, again), index);
    assert_eq!(world.get::<VatCrowd>(market).unwrap().members.len(), 200);

    // The last member goes with its agent.
    assert!(crowd_agent_remove(&mut world, market, 199));
    assert_eq!(world.get::<VatCrowd>(market).unwrap().members.len(), 199);
    let readded = crowd_agent_add(&mut world, market, Vec2::ZERO, Vec2::new(0.0, 20.0));
    assert_eq!(readded, 199);
    assert_eq!(member_of(&world, readded), 199);
    assert_eq!(world.get::<VatCrowd>(market).unwrap().members.len(), 200);
}

/// Phase 67: stepping a crowd and adding to it change its `CrowdSim` where it is. Taking it out
/// and putting it back each tick told observers it was removed and added (Phase 66) and moved
/// the entity between archetypes.
#[test]
fn stepping_a_crowd_keeps_its_sim_in_place() {
    let dir = assets_named("in_place");
    let mut world = World::new();
    load(&mut world, &dir);
    let market = support::named(&world, "Market");
    let added = world.component_ticks::<CrowdSim>(market).unwrap().added;
    for _ in 0..5 {
        world.increment_change_tick();
        step(&mut world, 1);
    }
    world.increment_change_tick();
    crowd_agent_add(&mut world, market, Vec2::ZERO, Vec2::new(0.0, 20.0));
    let ticks = world.component_ticks::<CrowdSim>(market).unwrap();
    assert_eq!(ticks.added, added, "never added again");
    assert!(ticks.changed > added, "but changed");
}

/// The members and agents of the market after two seconds, as text.
fn market_run() -> String {
    let threads = std::env::var("ACKEE_THREADS").unwrap_or_default();
    let dir = assets_named(&format!("threads{threads}"));
    let mut world = World::new();
    load(&mut world, &dir);
    let market = support::named(&world, "Market");
    let mut text = String::new();
    for second in 0..4 {
        step(&mut world, 30);
        let sims = ackee_engine::crowds::crowd_sim_hashes(&world);
        let vat = world.get::<VatCrowd>(market).unwrap().hash();
        text += &format!("{second} {vat:016x} {sims:?};");
    }
    text
}

/// Phase 67: the same crowd stepped on one thread and on four gives the same agents and
/// members to the bit: velocities are chosen in parallel and applied in slot order.
#[test]
fn a_crowd_is_the_same_at_one_thread_and_four() {
    let first = market_run();
    if std::env::var_os("ACKEE_CROWD_CHILD").is_some() {
        println!("CROWD {first}");
        return;
    }
    // `ackee_core::tasks` reads `ACKEE_THREADS` once per process.
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "a_crowd_is_the_same_at_one_thread_and_four",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_CROWD_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("CROWD "))
            .unwrap_or_else(|| panic!("no run with {threads} threads:\n{text}"));
        assert_eq!(
            line.trim_start_matches("CROWD ").trim(),
            first.trim(),
            "with ACKEE_THREADS={threads}"
        );
    }
}

//! Phase 87d: game rules, players and possession in a real headless run, and the state that
//! survives a scene change.
//!
//! The arena's rules start with its scene; its pawn sections join two players and possess their
//! pawns. A kill scores and lets the victim's pawn go; the respawn spawns the rules' pawn
//! prefab at a player start and possesses it. Then the game changes scene: the match, its
//! scores and the persistent values go on, and the new scene's pawns are possessed again by
//! the same players. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::game_rules::{
    self, MatchPhase, PersistentValue, RuleEvent, pawn_of, persist, persisted, player_state,
};
use ackee_engine::prelude::*;
use ackee_engine::scene::{EngineRequests, Name};
use ackee_engine::{App, Simulation};

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/game_rules")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    for (path, text) in [
        (
            "arena.rules.ron",
            r#"(min_players: 2, warmup: 0.5, score_limit: Some(3), respawn_delay: 0.25, pawn: Some("prefabs/pawn.ron"))"#,
        ),
        (
            "prefabs/pawn.ron",
            r#"(name: Some("Respawned"), tags: Some(["Pawn"]))"#,
        ),
        (
            "arena.ron",
            r#"(environment: (rules: Some("arena.rules.ron")), entities: [
                (name: Some("Camera"), camera: Some(())),
                (name: Some("Start"), transform: (translation: (4.0, 0.0, 2.0)), tags: Some(["Rules.PlayerStart"])),
                (name: Some("Red"), pawn: Some((player: 0))),
                (name: Some("Blue"), pawn: Some((player: 1))),
            ])"#,
        ),
        (
            "harbour.ron",
            r#"(environment: (rules: Some("arena.rules.ron")), entities: [
                (name: Some("Camera"), camera: Some(())),
                (name: Some("RedBoat"), pawn: Some((player: 0))),
                (name: Some("BlueBoat"), pawn: Some((player: 1))),
            ])"#,
        ),
    ] {
        std::fs::write(dir.join(path), text).unwrap();
    }
    dir
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("arena.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

#[test]
fn rules_players_and_possession_survive_a_scene_change() {
    let dir = assets("arena");
    let mut sim = game(&dir);
    sim.step().unwrap();
    let world = sim.world();
    assert_eq!(pawn_of(world, 0), Some(find(world, "Red")));
    assert_eq!(pawn_of(world, 1), Some(find(world, "Blue")));
    assert_eq!(player_state(world, 1).unwrap().name, "Player 2");
    for _ in 0..40 {
        sim.step().unwrap();
    }
    assert_eq!(game_rules::phase(sim.world()), Some(MatchPhase::Playing));

    // Red kills Blue: a point, Blue's pawn let go, and a respawn at the start a quarter second
    // later with the rules' pawn.
    assert!(game_rules::killed(sim.world_mut(), 1, Some(0)));
    assert_eq!(pawn_of(sim.world(), 1), None);
    for _ in 0..20 {
        sim.step().unwrap();
    }
    let world = sim.world();
    let respawned = pawn_of(world, 1).expect("a new pawn");
    assert_eq!(find(world, "Respawned"), respawned);
    let at = ackee_engine::scene::hierarchy::world_transform(world, respawned).unwrap();
    assert_eq!(
        at.translation,
        Vec3::new(4.0, 0.0, 2.0),
        "at the player start"
    );
    assert_eq!(player_state(world, 0).unwrap().score, 1);
    let events = game_rules::take_rule_events(sim.world_mut());
    assert!(events.contains(&RuleEvent::Respawn(1)), "{events:?}");

    // What gameplay keeps, and a scene change.
    persist(sim.world_mut(), "keys_found", PersistentValue::Int(2));
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .load_scene = Some("harbour.ron".into());
    for _ in 0..3 {
        sim.step().unwrap();
    }
    let world = sim.world();
    assert_eq!(pawn_of(world, 0), Some(find(world, "RedBoat")));
    assert_eq!(pawn_of(world, 1), Some(find(world, "BlueBoat")));
    assert_eq!(
        player_state(world, 0).unwrap().score,
        1,
        "the match went on"
    );
    assert_eq!(game_rules::phase(world), Some(MatchPhase::Playing));
    assert_eq!(
        persisted(world, "keys_found"),
        Some(PersistentValue::Int(2))
    );
    assert_eq!(
        world
            .resource::<ackee_engine::scene::Globals>()
            .map(|g| g.0.len()),
        Some(0),
        "the scene's globals went with it"
    );

    // Two more kills end it.
    for _ in 0..2 {
        assert!(game_rules::killed(sim.world_mut(), 1, Some(0)));
        for _ in 0..20 {
            sim.step().unwrap();
        }
    }
    let world = sim.world();
    assert_eq!(game_rules::phase(world), Some(MatchPhase::Ended));
    assert_eq!(
        world.resource::<game_rules::Match>().unwrap().rules.winner,
        Some(ackee_engine::game_rules::Winner::Player(0))
    );
}

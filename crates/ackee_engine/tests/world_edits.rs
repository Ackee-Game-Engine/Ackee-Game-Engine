//! Changes to the ground kept in saves (ABI 1.62, ADR 0162): a game digs, builds and pours, the
//! save is written and read as a player's would be, and a world with none of the game's code in
//! it has the same ground, tunnels and water.

mod support;

use ackee_engine::App;
use ackee_engine::ecs::World;
use ackee_engine::game::{
    GameAssets, GamePlugin, InputReplay, SaveSettings, capture_scene, spawn_scene,
};
use ackee_engine::platform::InputRecording;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::save_slot;
use ackee_engine::scene::world_edits::WorldEditsDesc;
use ackee_script_host::{RoadData, RoadJunctionData, TunnelData, WaterBodyData};
use ackee_terrain::TerrainStream;

/// Plays a sample for `frames` and writes a save; the slot's path.
fn play_and_save(sample: &str, scene: &str, frames: u64, keep: bool) -> std::path::PathBuf {
    let dir = support::scratch("world_edits", &format!("{sample}_{keep}"));
    let scene = support::root().join("samples/terrain_assets").join(scene);
    let mut app = App::new();
    app.load_module(support::rust_module(sample))
        .unwrap_or_else(|e| panic!("{e}"));
    app.world_mut().insert_resource(SaveSettings {
        version: 1,
        world_edits: keep,
    });
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: scene.parent().unwrap().to_owned(),
            scene,
            save_dir: dir.clone(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut()
        .insert_resource(InputReplay(InputRecording::default()));
    let world = app.run_simulation(frames).unwrap();
    let slot = save_slot::slot_path(&dir, "game");
    save_slot::write(&slot, &capture_scene(&world), 1).unwrap();
    slot
}

/// The save in a world of its own, without the game.
fn load(slot: &std::path::Path) -> (World, SceneFile) {
    let scene = save_slot::load(slot).unwrap().scene;
    let mut world = World::new();
    world.insert_resource(SaveSettings {
        version: 1,
        world_edits: true,
    });
    let assets = support::root().join("samples/terrain_assets");
    spawn_scene(&mut world, &scene, &assets).unwrap();
    (world, scene)
}

/// Saved twice, the same: what the first save kept is all there again.
fn same_again(world: &World, first: &SceneFile) -> WorldEditsDesc {
    let first = first.world_edits.as_deref().expect("edits were saved");
    let again = capture_scene(world).world_edits.expect("and are again");
    assert_eq!(first.terrains, again.terrains, "the ground");
    assert_eq!(first.tunnels, again.tunnels, "the tunnels");
    assert_eq!(first.placed_water, again.placed_water, "the scene's water");
    assert_eq!(first.poured_water, again.poured_water, "the poured water");
    assert_eq!(first.roads, again.roads, "the roads");
    assert_eq!(first.junctions, again.junctions, "the junctions");
    assert_eq!(first.bounds, again.bounds, "the bounds");
    first.clone()
}

fn holes(world: &World) -> u32 {
    let (stream,) = world.query_ref::<(&TerrainStream,)>().next().unwrap();
    let tiles = stream.0.manifest().tile_coords().collect::<Vec<_>>();
    tiles
        .into_iter()
        .filter_map(|(x, z)| stream.0.tile_wherever(x, z))
        .map(|tile| tile.hole_bits().iter().map(|b| b.count_ones()).sum::<u32>())
        .sum()
}

#[test]
fn a_tunnel_comes_back_and_still_fills_the_hill_when_it_goes() {
    let slot = play_and_save("tunnels_rust", "tunnels.ron", 30, true);
    let size = std::fs::metadata(&slot).unwrap().len();
    println!("the tunnel's save is {size} bytes");
    assert!(size < 200_000, "{size} bytes");
    let (mut world, scene) = load(&slot);
    let edits = same_again(&world, &scene);
    assert_eq!(edits.tunnels.len(), 1);
    let built: Vec<TunnelData> = world.query_ref::<&TunnelData>().copied().collect();
    assert!(
        built[0].length > 150.0 && built[0].openings == 2,
        "{built:?}"
    );
    assert!(holes(&world) > 0);

    let tunnel = world
        .query_ref::<(ackee_engine::ecs::Entity, &TunnelData)>()
        .next()
        .unwrap()
        .0;
    world.despawn(tunnel);
    ackee_script_host::update_tunnels(&mut world);
    assert_eq!(holes(&world), 0, "its openings were its own to fill");
}

#[test]
fn roads_and_their_junction_come_back_on_the_ground_they_levelled() {
    let slot = play_and_save("roads_rust", "roads.ron", 30, true);
    println!("{} bytes", std::fs::metadata(&slot).unwrap().len());
    let (mut world, scene) = load(&slot);
    let edits = same_again(&world, &scene);
    assert_eq!((edits.roads.len(), edits.junctions.len()), (3, 1));
    assert!(!edits.terrains.is_empty());
    let mut raised = 0.0;
    for road in world.query_ref::<&RoadData>() {
        raised += road.raised;
    }
    assert!(raised > 100.0, "the bridge: {raised}");
    let junctions: Vec<_> = world.query_ref::<&RoadJunctionData>().copied().collect();
    assert!(junctions.len() == 1 && junctions[0].roads == 3);
    ackee_engine::game::clear_scene(&mut world);
    assert_eq!(world.query_ref::<&RoadData>().count(), 0);
}

#[test]
fn water_comes_back_at_its_level_and_goes_on_rising() {
    for (frames, name) in [(330, "filling"), (620, "full")] {
        let slot = play_and_save("canal_rust", "canal.ron", frames, true);
        let size = std::fs::metadata(&slot).unwrap().len();
        println!("the {name} dock's save is {size} bytes");
        let (mut world, scene) = load(&slot);
        let edits = same_again(&world, &scene);
        let saved = edits.poured_water.last().expect("the dock was filled");
        let dry = edits
            .placed_water
            .iter()
            .map(|w| w.dry.len())
            .sum::<usize>();
        assert!(dry > 0, "the sea is still kept out");
        for _ in 0..1200 {
            ackee_script_host::update_water_bodies(&mut world, 1.0 / 60.0);
        }
        let now: Vec<WaterBodyData> = world.query_ref::<&WaterBodyData>().copied().collect();
        let there = now.iter().any(|w| w.area > 1500.0 && w.level == w.target);
        assert!(there, "{name}: {saved:?} became {now:?}");
    }
}

#[test]
fn a_project_that_does_not_ask_saves_as_it_did() {
    let slot = play_and_save("tunnels_rust", "tunnels.ron", 30, false);
    assert!(save_slot::load(&slot).unwrap().scene.world_edits.is_none());
    let text = std::fs::read_to_string(&slot).unwrap();
    assert!(!text.contains("world_edits"));
}

#[test]
fn a_scene_that_goes_takes_its_tunnels_and_water_with_it() {
    let slot = play_and_save("tunnels_rust", "tunnels.ron", 31, true);
    let (mut world, scene) = load(&slot);
    ackee_engine::game::clear_scene(&mut world);
    assert_eq!(world.query_ref::<&TunnelData>().count(), 0);
    let assets = support::root().join("samples/terrain_assets");
    spawn_scene(&mut world, &scene, &assets).unwrap();
    same_again(&world, &scene);
    assert_eq!(world.query_ref::<&TunnelData>().count(), 1);
}

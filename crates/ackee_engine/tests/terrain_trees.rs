//! Painted trees that fall (ADR 0156): to a body heavy and fast enough, which hardly slows; to
//! gameplay; kept by a save; the same on every machine of a networked game, whenever it joined;
//! and drawn lying on both render tiers, in a wood of tens of thousands.
//!
//! The drawing tests skip (pass with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

mod support;

use std::path::{Path, PathBuf};

use support::named;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin, capture_scene, load_scene_file};
use ackee_engine::net::{LoopbackHub, NetRole};
use ackee_engine::netplay::{start_client, start_server};
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::render::{FoliageRenderer, RenderError, Tier};
use ackee_engine::terrain::{Fall, TerrainAsset, TerrainLayer, TerrainTrees, TreeId, TreeInstance};
use ackee_engine::terrain_foliage::update_terrain_foliage;
use ackee_engine::terrain_streaming::{stream_terrain, terrain_hash};
use ackee_script_host::{fell_trees, tree_at, trees_felled};

/// The ground of every test's terrain: 16384 of 65535 of 20 m.
const GROUND: f32 = 5.000_076;

fn tree(x: f32, z: f32, scale: f32) -> TreeInstance {
    // Cells of 0.25 m on a 64 m tile round the origin.
    TreeInstance {
        column: (x + 32.0) * 4.0,
        row: (z + 32.0) * 4.0,
        yaw: 0.3,
        scale,
        layer: 0,
    }
}

/// A 64 m terrain with `trees` on it, whose layer is a half-metre trunk six metres tall that
/// falls to 5,000 kg·m/s.
fn woods(dir: &Path, trees: Vec<TreeInstance>) {
    std::fs::create_dir_all(dir.join("foliage")).unwrap();
    std::fs::copy(
        support::root().join("samples/demo_assets/models/cube.gltf"),
        dir.join("foliage/cube.gltf"),
    )
    .unwrap();
    std::fs::write(
        dir.join("foliage/tree.foliage.ron"),
        r#"(version: 1, lods: [(mesh: "foliage/cube.gltf", distance: 200.0)], cull_distance: 200.0,
            shadows: true, collider: Some((radius: 0.5, height: 6.0)), fell: Some((momentum: 5000.0)),
            wind: (strength: 0.2))"#,
    )
    .unwrap();
    let mut terrain =
        TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 16384);
    terrain.manifest.trees = vec!["foliage/tree.foliage.ron".into()];
    terrain.tile_mut(0, 0).set_trees(trees);
    terrain
        .save(&dir.join("terrain/woods.terrain.ron"))
        .unwrap();
}

/// The level: the woods, something to keep their colliders there, and a block of `mass` at
/// x = `x` moving towards -x at 10 m/s, out of gravity's way.
fn level(dir: &Path, block: Option<(f32, f32)>) -> PathBuf {
    let block = block.map_or(String::new(), |(mass, x)| {
        format!(
            r#"(
                id: Some(3), name: Some("Block"), transform: (translation: ({x}, 7.0, -16.0)),
                rigid_body: Some((mass: Some({mass:?}), linear_velocity: (-10.0, 0.0, 0.0), gravity_scale: 0.0)),
                collider: Some((shape: Cuboid(half_extents: (1.5, 0.5, 1.5)))),
            ),"#
        )
    });
    let text = format!(
        r#"(entities: [
            (id: Some(1), name: Some("Woods"), terrain: Some((asset: "terrain/woods.terrain.ron", world_size: 64.0, height_scale: 20.0))),
            (id: Some(2), name: Some("Watcher"), transform: (translation: (0.0, 8.0, 0.0)), streaming_source: Some((collider_radius: 64.0))),
            {block}
        ])"#
    );
    let path = dir.join("woods.ron");
    std::fs::write(&path, text).unwrap();
    path
}

fn game(dir: &Path, scene: PathBuf) -> Simulation {
    let mut app = App::new();
    app.set_fixed_delta(Some(std::time::Duration::from_secs_f64(1.0 / 60.0)));
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene,
            save_dir: dir.to_owned(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

fn steps(game: &mut Simulation, count: usize) {
    for _ in 0..count {
        game.step().unwrap();
    }
}

const fn id(index: u32) -> TreeId {
    TreeId {
        tile: (0, 0),
        index,
    }
}

fn fall(game: &Simulation, index: u32) -> Option<Fall> {
    let woods = named(game.world(), "Woods");
    game.world()
        .get::<TerrainTrees>(woods)
        .unwrap()
        .fall(id(index))
}

/// Whether a ray along -x at chest height meets a trunk between x = -10 and -22 at `z`.
fn trunk_at(game: &Simulation, z: f32) -> bool {
    game.world()
        .resource::<Physics>()
        .unwrap()
        .raycast(Vec3::new(-10.0, GROUND + 1.5, z), Vec3::NEG_X, 12.0, None)
        .is_some()
}

#[test]
fn a_heavy_body_goes_through_trees_and_a_light_one_stops_at_them() {
    let dir = support::scratch("terrain_trees", "momentum");
    woods(&dir, vec![tree(-16.0, -16.0, 1.0), tree(-22.0, -16.0, 1.0)]);
    let before = {
        // 2 t at 10 m/s against trees that fall to 5 t·m/s and take a tenth of that.
        let mut game = game(&dir, level(&dir, Some((2000.0, -8.0))));
        steps(&mut game, 1);
        let hash = terrain_hash(game.world());
        let block = named(game.world(), "Block");
        assert_ne!(hash, 0);
        steps(&mut game, 119);
        let physics = game.world().resource::<Physics>().unwrap();
        let velocity = physics.linear_velocity(block).unwrap();
        let (position, _) = physics.body_pose(block).unwrap();
        assert!(
            (velocity.x - -9.5).abs() < 0.02 && velocity.y.abs() < 0.01 && velocity.z.abs() < 0.01,
            "each tree takes a quarter of a metre a second and nothing else: {velocity}"
        );
        assert!(position.x < -27.0 && position.y == 7.0, "{position}");
        assert!(fall(&game, 0).is_some() && fall(&game, 1).is_some());
        let direction = fall(&game, 0).unwrap().direction();
        assert!(direction.x < -0.99, "along its way: {direction}");
        assert_eq!(terrain_hash(game.world()), hash, "the terrain is as it was");
        hash
    };
    // 200 kg at the same speed does not fell one, and is stopped by it.
    let mut game = game(&dir, level(&dir, Some((200.0, -8.0))));
    steps(&mut game, 1);
    assert_eq!(terrain_hash(game.world()), before);
    let block = named(game.world(), "Block");
    steps(&mut game, 120);
    let physics = game.world().resource::<Physics>().unwrap();
    let (position, _) = physics.body_pose(block).unwrap();
    assert!(position.x > -15.0, "{position}");
    assert!(fall(&game, 0).is_none());
}

#[test]
fn gameplay_tells_a_tree_from_the_ground_and_fells_it() {
    let dir = support::scratch("terrain_trees", "gameplay");
    // The second is twice the size, and so takes four times the blow.
    woods(&dir, vec![tree(-16.0, -16.0, 1.0), tree(-16.0, -13.0, 2.0)]);
    let mut game = game(&dir, level(&dir, None));
    steps(&mut game, 3);
    let woods = named(game.world(), "Woods");
    let hit = game
        .world()
        .resource::<Physics>()
        .unwrap()
        .raycast(
            Vec3::new(-10.0, GROUND + 1.5, -16.0),
            Vec3::NEG_X,
            12.0,
            None,
        )
        .expect("the first trunk");
    let found = tree_at(game.world(), hit.point, 0.05).expect("a tree, not the ground");
    assert_eq!((found.terrain, found.id, found.layer), (woods, id(0), 0));
    assert!(found.base.distance(Vec3::new(-16.0, GROUND, -16.0)) < 0.01);
    assert!(found.falling.is_none());
    let ground = Vec3::new(-10.0, GROUND, -16.0);
    assert!(tree_at(game.world(), ground, 0.05).is_none(), "the ground");

    let blast = Vec3::new(-12.0, GROUND + 1.0, -14.5);
    let world = game.world_mut();
    assert_eq!(fell_trees(world, blast, 6.0, Vec3::ZERO, 4000.0), 0);
    assert_eq!(fell_trees(world, blast, 1.0, Vec3::ZERO, f32::INFINITY), 0);
    assert_eq!(fell_trees(world, blast, 6.0, Vec3::ZERO, 6000.0), 1);
    let felled = trees_felled(world);
    assert_eq!(felled.len(), 1);
    assert_eq!(felled[0].id, id(0));
    assert!(
        felled[0].falling.unwrap().dot(Vec3::NEG_X) > 0.9,
        "away from the blast"
    );
    assert_eq!(fell_trees(world, blast, 6.0, Vec3::Z, 30_000.0), 1);
    assert_eq!(fell_trees(world, blast, 6.0, Vec3::Z, f32::INFINITY), 0);
    assert!(fall(&game, 1).unwrap().direction().z > 0.99);
    assert!(trunk_at(&game, -16.0), "until the end of the tick");
    steps(&mut game, 1);
    assert!(!trunk_at(&game, -16.0) && !trunk_at(&game, -13.0));
    assert!(tree_at(game.world(), hit.point, 0.05).is_none());
    assert!(trees_felled(game.world()).is_empty(), "last frame's news");

    // A save keeps them, and a load has them lying.
    steps(&mut game, 200);
    let saved = capture_scene(game.world());
    let save = dir.join("save.ron");
    std::fs::write(&save, saved.to_ron()).unwrap();
    let mut again = self::game(&dir, save);
    steps(&mut again, 2);
    assert!(fall(&again, 0).unwrap().lies() && fall(&again, 1).unwrap().lies());
    assert_eq!(
        fall(&again, 0).unwrap().heading,
        fall(&game, 0).unwrap().heading
    );
    assert!(!trunk_at(&again, -16.0));
    assert!(trees_felled(again.world()).is_empty());
    assert_eq!(terrain_hash(again.world()), terrain_hash(game.world()));
}

/// The server fells a tree; the clients see it fall, one that joins afterwards finds it lying,
/// and neither can fell one of its own.
#[test]
fn every_machine_has_the_servers_trees() {
    let dir = support::scratch("terrain_trees", "net");
    woods(&dir, vec![tree(-16.0, -16.0, 1.0), tree(-16.0, -10.0, 1.0)]);
    let scene = level(&dir, None);
    let mut server = game(&dir, scene.clone());
    let mut early = game(&dir, scene.clone());
    let mut late = game(&dir, scene);
    let hub = LoopbackHub::new();
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(early.world_mut(), hub.client()).unwrap();
    for _ in 0..10 {
        steps(&mut server, 1);
        steps(&mut early, 1);
    }
    let at = Vec3::new(-16.0, GROUND + 1.0, -16.0);
    assert_eq!(
        fell_trees(early.world_mut(), at, 1.0, Vec3::X, f32::INFINITY),
        0,
        "the server's to fell"
    );
    assert_eq!(
        fell_trees(server.world_mut(), at, 1.0, Vec3::NEG_Z, 9000.0),
        1
    );
    let mut heard = 0;
    for _ in 0..10 {
        steps(&mut server, 1);
        steps(&mut early, 1);
        heard += trees_felled(early.world()).len();
    }
    assert_eq!(heard, 1, "gameplay on the client hears of it once");
    let seen = fall(&early, 0).expect("the client's tree falls");
    assert!(!seen.lies() && seen.direction().z < -0.99);
    assert!(!trunk_at(&early, -16.0) && trunk_at(&early, -10.0));
    for _ in 0..200 {
        steps(&mut server, 1);
        steps(&mut early, 1);
    }
    assert!(fall(&early, 0).unwrap().lies());

    start_client(late.world_mut(), hub.client()).unwrap();
    for _ in 0..10 {
        steps(&mut server, 1);
        steps(&mut late, 1);
    }
    assert!(fall(&late, 0).expect("down before it came").lies());
    assert!(fall(&late, 1).is_none());
    assert!(!trunk_at(&late, -16.0));
    assert!(trees_felled(late.world()).is_empty());
}

fn renderer(tier: Tier) -> Option<Renderer> {
    let mut renderer = match pollster::block_on(Renderer::headless(160, 120)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return None;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if renderer.caps().tier != tier
        && let Err(message) = renderer.set_tier(tier)
    {
        eprintln!("skipping {tier:?}: {message}");
        return None;
    }
    Some(renderer)
}

/// A wood of 48,000 trees, seen from above its edge.
fn seen(dir: &Path, tier: Tier) -> Option<World> {
    let renderer = renderer(tier)?;
    let path = dir.join("view.ron");
    std::fs::write(
        &path,
        r#"(entities: [
            (transform: (translation: (0.0, 14.0, 31.0), look_at: Some((0.0, 6.0, 20.0))), camera: Some(())),
            (directional_light: Some(())),
            (id: Some(1), name: Some("Woods"), terrain: Some((asset: "terrain/woods.terrain.ron", world_size: 64.0, height_scale: 20.0))),
        ])"#,
    )
    .unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load_scene_file(&mut world, &path).unwrap();
    for _ in 0..3 {
        stream_terrain(&mut world);
        update_terrain_foliage(&mut world);
    }
    Some(world)
}

fn draw(world: &mut World) -> Vec<u8> {
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(world).unwrap();
    let pixels = renderer.read_pixels().unwrap();
    world.insert_resource(renderer);
    pixels.rgba8
}

/// Pixels that differ by more than a little between two frames.
fn changed(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 12))
        .count()
}

#[test]
fn a_felled_tree_is_drawn_lying_in_a_wood_of_thousands() {
    let dir = support::scratch("terrain_trees", "drawn");
    // One big tree in the camera's clearing, and the wood behind it.
    let mut trees = vec![tree(0.0, 20.0, 2.0)];
    for i in 0..48_000u32 {
        let (x, z) = ((i % 240) as f32, (i / 240) as f32);
        trees.push(tree(-31.0 + x * 0.25, -31.0 + z * 0.2, 0.12));
    }
    woods(&dir, trees);
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut world) = seen(&dir, tier) else {
            continue;
        };
        let woods = named(&world, "Woods");
        let foliage = world.get::<FoliageRenderer>(woods).unwrap().foliage;
        let count = |world: &World| {
            let renderer = world.resource::<Renderer>().unwrap();
            let set = renderer.foliage(foliage).unwrap();
            (set.patch_count(), set.instance_count())
        };
        assert_eq!(count(&world), (1, 48_001), "{tier:?}");
        let standing = draw(&mut world);
        let same = draw(&mut world);
        assert_eq!(changed(&standing, &same), 0, "{tier:?}: a still frame");

        let trees = world.get_mut::<TerrainTrees>(woods).unwrap();
        assert!(trees.fell(id(0), Fall::heading_of(Vec3::X), false));
        update_terrain_foliage(&mut world);
        assert_eq!(count(&world), (2, 48_001), "{tier:?}: one apart");
        let starts = draw(&mut world);
        // Moving: only its own patch is made again.
        let mut spent = std::time::Duration::ZERO;
        for _ in 0..60 {
            world
                .get_mut::<TerrainTrees>(woods)
                .unwrap()
                .advance(1.0 / 60.0);
            let now = std::time::Instant::now();
            update_terrain_foliage(&mut world);
            spent += now.elapsed();
        }
        println!("{tier:?}: {:?} a frame while one falls", spent / 60);
        let falling = draw(&mut world);
        for _ in 0..120 {
            world
                .get_mut::<TerrainTrees>(woods)
                .unwrap()
                .advance(1.0 / 60.0);
        }
        update_terrain_foliage(&mut world);
        let lying = draw(&mut world);
        assert!(
            changed(&standing, &starts) < 40,
            "{tier:?}: it starts upright"
        );
        assert!(changed(&standing, &falling) > 60, "{tier:?}: on its way");
        assert!(changed(&falling, &lying) > 60, "{tier:?}: and down");
        // At rest nothing of it is made again, and it does not sway.
        update_terrain_foliage(&mut world);
        assert_eq!(changed(&lying, &draw(&mut world)), 0, "{tier:?}: at rest");
        assert_eq!(count(&world), (2, 48_001), "{tier:?}");
    }
}

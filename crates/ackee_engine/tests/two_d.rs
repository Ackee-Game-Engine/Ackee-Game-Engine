//! Phase 58 in a game: a 2D scene's tilemap is drawn in chunks and its solid tiles become one
//! chain that 2D physics collides with and 2D lights are blocked by; a 2D body lands on it,
//! the same way every run.

mod support;

use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::two_d::{
    Occluder2d, Physics2d, Tilemap2d, TilemapDrawCache, TilemapRender, step_physics_2d, update_2d,
};

const TILES: &str = r#"(
    sheet: "tiles.png",
    tile_size: (16, 16),
    columns: 8,
    count: 64,
    tiles: { 1: (collision: Full), 2: (collision: Polygon([(0.0, 1.0), (1.0, 1.0), (1.0, 0.0)])) },
)"#;

const LEVEL: &str = r#"(
    environment: (physics_2d: Some(()), ambient_2d: Some((0.1, 0.1, 0.1))),
    entities: [
        (name: Some("Map"), tilemap: Some((
            tileset: "tiles.tileset.ron",
            layers: [(name: "ground", collision: true, navigation: true, chunks: [
                (at: (0, 0), runs: [(1, 20), (65535, 1004)]),
            ])],
        ))),
        (name: Some("Crate"), transform: (translation: (5.0, 3.0, 0.0)),
         physics_2d: Some((body: Some(()), collider: Some((shape: Box(half_extents: (0.25, 0.25))))))),
        (name: Some("Lamp"), transform: (translation: (2.0, 2.0, 0.0)), light_2d: Some((radius: 6.0))),
    ],
)"#;

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn play() -> (World, u64) {
    let root = support::scratch("two_d", "level");
    std::fs::write(root.join("tiles.tileset.ron"), TILES).unwrap();
    std::fs::write(root.join("level.ron"), LEVEL).unwrap();
    let scene = SceneFile::parse(LEVEL, &root.join("level.ron")).unwrap();
    let mut world = World::new();
    spawn_scene(&mut world, &scene, &root).unwrap();
    update_2d(&mut world);
    for _ in 0..120 {
        step_physics_2d(&mut world);
    }
    let hash = world.resource::<Physics2d>().unwrap().world_hash();
    (world, hash)
}

#[test]
fn a_2d_scene_draws_collides_and_repeats() {
    let (world, hash) = play();
    let map = find(&world, "Map");
    let render = world.get::<TilemapRender>(map).unwrap();
    let quads: usize = render
        .layers
        .iter()
        .flat_map(|l| &l.chunks)
        .map(|c| c.quads.len())
        .sum();
    assert_eq!(quads, 20, "a quad a tile");
    let occluder = world.get::<Occluder2d>(map).unwrap();
    assert_eq!(occluder.segments.len(), 4, "twenty tiles, one rectangle");
    let y = world
        .get::<Transform>(find(&world, "Crate"))
        .unwrap()
        .translation
        .y;
    assert!((y - 0.25).abs() < 0.02, "the crate rests on the tiles: {y}");
    assert_eq!(play().1, hash, "the same bits every run");
}

#[test]
fn a_painted_tile_draws_its_chunk_and_the_outline_again() {
    let (mut world, _) = play();
    let map = find(&world, "Map");
    // A solid tile in a chunk of its own, painted as a script paints: the cell touched.
    let state = world.get_mut::<Tilemap2d>(map).unwrap();
    state.map.layers[0].set(40, 3, 1);
    state.touch(0, (40, 3), (40, 3));
    update_2d(&mut world);
    let state = world.get::<Tilemap2d>(map).unwrap();
    assert!(!state.changed());
    assert_eq!(
        world.get::<TilemapRender>(map).unwrap(),
        &state.render(0.0),
        "drawn as from scratch"
    );
    assert_eq!(world.get::<TilemapDrawCache>(map).unwrap().chunks(), 2);
    let occluder = world.get::<Occluder2d>(map).unwrap();
    assert_eq!(
        occluder.segments.len(),
        8,
        "the row's rectangle and the new tile's"
    );
}

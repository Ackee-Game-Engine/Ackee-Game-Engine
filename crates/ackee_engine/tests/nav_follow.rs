//! Navigation that follows the ground (ADR 0162): a trench dug across a field is gone round, and
//! walked over again once filled, without the game asking; and what is baked around it is what a
//! bake of the whole changed world would have made.

mod support;

use std::path::Path;

use ackee_engine::game::spawn_scene;
use ackee_engine::nav_follow::follow;
use ackee_engine::navigation::{bake_world, serve_rebuilds};
use ackee_engine::prelude::*;
use ackee_engine::runtime_meshes::update_runtime_meshes;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::scene::world_edits::RoadEditDesc;
use ackee_engine::terrain::{TerrainAsset, TerrainLayer};
use ackee_engine::terrain_edits::apply_terrain_edits;
use ackee_nav::NavWorld;
use ackee_physics::WaterBodyComponent;
use ackee_terrain::TerrainStream;
use ackee_terrain::edit::{Changed, Clearing, Sculpt, SculptTool, TerrainEdits, set_holes};
use ackee_water::Shape;

/// A field of 1 m cells, 32 m of it for walking, 20 m up of a possible 100.
fn field(name: &str, follow_edits: bool) -> (World, Entity, SceneFile) {
    let dir = support::scratch("nav_follow", name);
    let flat = (65535.0f32 * 0.2) as u16;
    TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| flat)
        .save(&dir.join("field.terrain.ron"))
        .unwrap();
    let scene = format!(
        r#"(
        environment: (navigation: Some((
            agents: [(name: "walker")],
            areas: [(name: "water", id: 2, cost: 20.0)],
            bounds: Some((min: (-16.0, 0.0, -16.0), max: (16.0, 40.0, 16.0))),
            tile_size: 32,
            follow_edits: {follow_edits},
        ))),
        entities: [(name: Some("Field"),
            terrain: Some((asset: "field.terrain.ron", world_size: 256.0, height_scale: 100.0)))],
    )"#
    );
    let scene = SceneFile::parse(&scene, Path::new("field.ron")).unwrap();
    let mut world = World::new();
    let terrain = spawn_scene(&mut world, &scene, &dir).unwrap()[0];
    (world, terrain, scene)
}

fn note(world: &mut World, terrain: Entity, changed: &Changed) {
    if world.resource::<TerrainEdits>().is_none() {
        world.insert_resource(TerrainEdits::default());
    }
    let edits = world.resource_mut::<TerrainEdits>().unwrap();
    edits.note(terrain, changed);
    apply_terrain_edits(world);
}

/// Flattens discs of ground along x = 0 to `height`, from z = -16 to `to`.
fn trench(world: &mut World, terrain: Entity, height: f32, to: f32) {
    let mut z = -18.0;
    while z <= to {
        let stream = world.get_mut::<TerrainStream>(terrain).unwrap();
        let changed = ackee_terrain::edit::sculpt(
            &mut stream.0,
            &Sculpt {
                tool: SculptTool::Flatten,
                center: (0.0, z.into()),
                radius: 3.0,
                hardness: 1.0,
                amount: 1.0,
                target: height,
                noise_size: 1.0,
                seed: 0,
                clear: Clearing::default(),
            },
        );
        note(world, terrain, &changed);
        z += 1.0;
    }
}

/// Frames, and how many tiles were baked again in them.
fn frames(world: &mut World, count: usize) -> usize {
    (0..count)
        .map(|_| {
            follow(world);
            serve_rebuilds(world)
        })
        .sum()
}

fn across(world: &World) -> (f32, bool) {
    let nav = world.resource::<NavWorld>().unwrap();
    let (from, to) = (Vec3::new(-10.0, 20.0, -10.0), Vec3::new(10.0, 20.0, -10.0));
    let path = nav.find_path(0, from, to).unwrap();
    let metres = (path.points.windows(2))
        .map(|w| (w[1].pos - w[0].pos).length())
        .sum();
    (metres, path.partial)
}

fn is_a_whole_bake(world: &mut World, scene: &SceneFile) {
    let desc = scene.environment.navigation.clone().unwrap();
    let mut whole = bake_world(world, &desc).1;
    let here = &world.resource::<NavWorld>().unwrap().data;
    // The stamps of when each tile was baked differ, and nothing else may.
    let strip = |data: &ackee_nav::NavData| {
        let mut out = Vec::new();
        for nav in &data.navs {
            if let ackee_nav::AgentNav::Walk(mesh) = nav {
                for tile in &mesh.tiles {
                    out.push((tile.verts.clone(), tile.polys.len()));
                }
            }
        }
        out
    };
    whole.input_hash = here.input_hash;
    assert!(strip(here) == strip(&whole), "not what a whole bake makes");
}

#[test]
fn a_trench_is_gone_round_and_walked_over_once_filled() {
    let (mut world, terrain, scene) = field("trench", true);
    let (straight, partial) = across(&world);
    assert!((straight - 20.0).abs() < 0.5 && !partial, "{straight}");
    assert_eq!(frames(&mut world, 100), 0, "nothing changed");

    trench(&mut world, terrain, 10.0, 6.0);
    assert_eq!(frames(&mut world, 5), 0, "not before the digging rests");
    let baked = frames(&mut world, 30);
    assert!(baked > 0);
    let (round, partial) = across(&world);
    assert!(round > 35.0 && !partial, "{round} {partial}");
    is_a_whole_bake(&mut world, &scene);
    assert_eq!(frames(&mut world, 100), 0, "once is enough");

    trench(&mut world, terrain, 20.0, 6.0);
    frames(&mut world, 30);
    let (again, partial) = across(&world);
    assert!((again - 20.0).abs() < 0.5 && !partial, "{again}");
}

#[test]
fn a_hole_is_gone_round() {
    let (mut world, terrain, scene) = field("hole", true);
    let stream = world.get_mut::<TerrainStream>(terrain).unwrap();
    let changed = set_holes(&mut stream.0, (0.0, -10.0), 4.0, true);
    note(&mut world, terrain, &changed);
    frames(&mut world, 30);
    let (round, partial) = across(&world);
    assert!(round > 21.0 && !partial, "{round}");
    is_a_whole_bake(&mut world, &scene);
}

#[test]
fn a_scene_that_does_not_ask_bakes_changed_ground_only_when_told() {
    let (mut world, terrain, _) = field("still", false);
    trench(&mut world, terrain, 10.0, 6.0);
    assert_eq!(frames(&mut world, 100), 0);
    assert!((across(&world).0 - 20.0).abs() < 0.5);
    let nav = world.resource_mut::<NavWorld>().unwrap();
    nav.request_rebuild(Vec3::new(-5.0, 0.0, -16.0), Vec3::new(5.0, 40.0, 12.0));
    assert!(frames(&mut world, 1) > 0);
    assert!(across(&world).0 > 35.0, "the ground as it is, not its file");
}

#[test]
fn a_road_over_the_trench_is_walked_and_gone_round_once_it_is_taken_away() {
    let (mut world, terrain, _) = field("road", true);
    trench(&mut world, terrain, 10.0, 6.0);
    frames(&mut world, 30);
    assert!(across(&world).0 > 35.0);
    let road = ackee_script_host::load_road(
        &mut world,
        &RoadEditDesc {
            at: [0.0, 20.1, -10.0],
            points: vec![[-12.0, 0.0, 0.0, 0.0], [12.0, 0.0, 0.0, 0.0]],
            section: vec![(-3.0, 0.0, 0), (3.0, 0.0, 0)],
            structure: 1,
            deck: 0.5,
            bridge_above: 2.0,
            buried_below: 8.0,
            support_spacing: 0.0,
            support_width: 1.0,
            materials: Vec::new(),
            collider: true,
        },
    )
    .expect("built");
    // As a frame does, which gives the road its collider.
    update_runtime_meshes(&mut world);
    assert!(frames(&mut world, 30) > 0);
    let (over, partial) = across(&world);
    assert!((over - 20.0).abs() < 1.0 && !partial, "{over}");
    world.despawn(road);
    ackee_script_host::update_roads(&mut world);
    update_runtime_meshes(&mut world);
    frames(&mut world, 30);
    assert!(across(&world).0 > 35.0, "the bridge is gone");
}

/// A move of the world's origin is no change: nothing is baked again for it, and what was waiting
/// to be is baked where it is now.
#[test]
fn a_moved_origin_bakes_nothing_again_and_loses_nothing() {
    use ackee_engine::world_origin::{install, shift_world};
    let (mut world, terrain, _) = field("origin", true);
    install(&mut world, None, None);
    let road = RoadEditDesc {
        at: [0.0, 20.0, 10.0],
        points: vec![[-12.0, 0.0, 0.0, 0.0], [12.0, 0.0, 0.0, 0.0]],
        section: vec![(-3.0, 0.1, 0), (3.0, 0.1, 0)],
        structure: 1,
        deck: 0.5,
        bridge_above: 2.0,
        buried_below: 8.0,
        support_spacing: 0.0,
        support_width: 1.0,
        materials: Vec::new(),
        collider: true,
    };
    ackee_script_host::load_road(&mut world, &road).expect("built");
    update_runtime_meshes(&mut world);
    assert!(frames(&mut world, 30) > 0);
    shift_world(&mut world, Vec3::new(2048.0, 0.0, -1024.0));
    assert_eq!(frames(&mut world, 30), 0, "the road has not changed");

    // Noted, and the origin moves before it is baked.
    shift_world(&mut world, Vec3::new(-2048.0, 0.0, 1024.0));
    trench(&mut world, terrain, 10.0, 6.0);
    follow(&mut world);
    shift_world(&mut world, Vec3::new(1024.0, 0.0, 0.0));
    assert!(frames(&mut world, 30) > 0);
    shift_world(&mut world, Vec3::new(-1024.0, 0.0, 0.0));
    assert!(across(&world).0 > 35.0, "the trench is gone round");
}

#[test]
fn a_lake_that_rises_over_the_field_is_gone_round() {
    let (mut world, _, _) = field("lake", true);
    let mut body = ackee_water::presets::preset("calm_lake", Shape::Ocean).unwrap();
    body.shape = Shape::Lake {
        shore: vec![[-3.0, -16.0], [3.0, -16.0], [3.0, 4.0], [-3.0, 4.0]],
    };
    body.level = 15.0;
    let asset = String::new();
    let lake = world.spawn_bundle((Transform::IDENTITY, WaterBodyComponent { asset, body }));
    frames(&mut world, 30);
    assert!(
        (across(&world).0 - 20.0).abs() < 1.0,
        "it is under the ground"
    );
    let water = world.get_mut::<WaterBodyComponent>(lake).unwrap();
    water.body.level = 21.0;
    assert!(frames(&mut world, 30) > 0);
    let (round, partial) = across(&world);
    assert!(round > 30.0 && !partial, "{round}");
}

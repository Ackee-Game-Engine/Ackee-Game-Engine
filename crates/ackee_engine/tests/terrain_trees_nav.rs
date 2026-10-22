//! Trees stored in a terrain's tiles (painted or scattered, Phase 51e) are navmesh obstacles
//! when their foliage layer has a collider.

mod support;

use ackee_engine::game::{GameAssets, load_scene_file};
use ackee_engine::nav::NavWorld;
use ackee_engine::prelude::*;
use ackee_engine::terrain::{TerrainAsset, TerrainLayer, TreeInstance};

const LEVEL: &str = r#"(
    environment: (
        navigation: Some((
            agents: [(name: "human", radius: 0.4)],
            bounds: Some((min: (-30.0, -2.0, -30.0), max: (30.0, 10.0, 30.0))),
        )),
    ),
    entities: [
        (
            name: Some("Ground"),
            terrain: Some((asset: "terrain/grove.terrain.ron", world_size: 64.0, height_scale: 20.0)),
        ),
    ],
)"#;

const PINE: &str = r#"(
    version: 1,
    lods: [(mesh: "models/pine.gltf", distance: 90.0)],
    collider: Some((radius: 1.5, height: 6.0)),
)"#;

const SHRUB: &str = r#"(
    version: 1,
    lods: [(mesh: "models/shrub.gltf", distance: 90.0)],
)"#;

fn nearest_distance(with_collider: bool) -> f32 {
    let dir = support::scratch(
        "terrain_trees_nav",
        if with_collider { "pine" } else { "shrub" },
    );
    std::fs::create_dir_all(dir.join("foliage")).unwrap();
    std::fs::write(
        dir.join("foliage/tree.foliage.ron"),
        if with_collider { PINE } else { SHRUB },
    )
    .unwrap();
    let mut terrain =
        TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 0);
    terrain.manifest.trees = vec!["foliage/tree.foliage.ron".into()];
    // One tree in the middle of the tile, which is the terrain's centre.
    terrain.tile_mut(0, 0).set_trees(vec![TreeInstance {
        column: 128.0,
        row: 128.0,
        yaw: 0.0,
        scale: 1.0,
        layer: 0,
    }]);
    terrain
        .save(&dir.join("terrain/grove.terrain.ron"))
        .unwrap();
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();

    let mut world = World::new();
    world.insert_resource(GameAssets {
        root: dir.clone(),
        scene: level.clone(),
        save_dir: dir.join("saves"),
    });
    load_scene_file(&mut world, &level).unwrap();
    let nav = world
        .resource::<NavWorld>()
        .expect("the scene asked for navigation");
    let snapped = nav
        .nearest_point(0, Vec3::ZERO, Vec3::new(4.0, 4.0, 4.0))
        .expect("there is ground near the tree");
    Vec3::new(snapped.x, 0.0, snapped.z).length()
}

#[test]
fn a_tree_with_a_collider_cuts_a_hole_in_the_navmesh() {
    let blocked = nearest_distance(true);
    assert!(
        blocked >= 1.5,
        "the nearest walkable point is {blocked} m from the trunk"
    );
    let open = nearest_distance(false);
    assert!(
        open < 0.5,
        "a tree without a collider still blocked the way ({open} m)"
    );
}

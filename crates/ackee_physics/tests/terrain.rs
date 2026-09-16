//! Terrain tiles as height fields: they collide exactly where terrain queries say the ground
//! is, holes let bodies through, and tiles follow removal, despawning, snapshots and layers.

use std::time::Duration;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;
use ackee_terrain::{
    CELL_RESOLUTION, TerrainAsset, TerrainLayer, TerrainLayout, TerrainQuery, VERTEX_RESOLUTION,
};

const FRAME: Duration = Duration::from_micros(16_667);

fn hills(x: u32, z: u32) -> u16 {
    let (fx, fz) = (x as f32 * 0.037, z as f32 * 0.029);
    ((fx.sin() * fz.cos() * 0.5 + 0.5) * 50000.0 + (fx * 4.3).cos() * 3000.0 + 6000.0) as u16
}

/// Inserts every tile of `asset`, laid out by `layout` around `origin`.
fn insert_all(
    physics: &mut Physics,
    terrain: Entity,
    asset: &TerrainAsset,
    layout: &TerrainLayout,
    origin: Vec3,
    surface: &TerrainSurface,
) {
    for (x, z) in asset.manifest.tile_coords() {
        let [cx, cz] = layout.tile_center(x, z);
        let tile = asset.tile(x, z);
        physics
            .insert_terrain_tile(
                terrain,
                (x, z),
                &TerrainTileShape {
                    heights: tile.heights(),
                    resolution: VERTEX_RESOLUTION as usize,
                    holes: tile.hole_bits(),
                    size: layout.tile_size(),
                    height_scale: layout.height_scale,
                    center: origin + Vec3::new(cx, 0.0, cz),
                },
                surface,
            )
            .unwrap();
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Done-when groundwork: at 10,000 random points across tile boundaries, a ray straight down
/// hits the height field within 1 cm of the terrain query's height, with the same normal.
#[test]
fn raycasts_hit_where_terrain_queries_put_the_ground() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let mut asset = TerrainAsset::from_heights((2, 2), vec![TerrainLayer::new("ground")], hills);
    // A hole straddling nothing but its own cells.
    for row in 40..60 {
        for column in 70..90 {
            asset.tile_mut(1, 0).set_hole(column, row, true);
        }
    }
    let layout = TerrainLayout {
        tiles: (2, 2),
        world_size: 1000.0,
        height_scale: 120.0,
    };
    let origin = Vec3::new(30.0, -20.0, -15.0);
    let terrain = world.spawn_bundle((Transform::from_translation(origin),));
    insert_all(
        &mut physics,
        terrain,
        &asset,
        &layout,
        origin,
        &TerrainSurface::default(),
    );
    physics.step(&mut world, FRAME);

    let query = TerrainQuery::new(layout, &asset);
    let mut rng = Rng(7);
    let (mut worst, mut holes) = (0.0f64, 0);
    for _ in 0..10_000 {
        let x = ((rng.next() - 0.5) * 999.0) as f32;
        let z = ((rng.next() - 0.5) * 999.0) as f32;
        let expected = query.height_at(x, z);
        let from = origin + Vec3::new(x, 200.0, z);
        let hit = physics.raycast(from, Vec3::NEG_Y, 400.0, None);
        match (expected, hit) {
            (Some(height), Some(hit)) => {
                assert_eq!(hit.entity, terrain);
                let error = (f64::from(hit.point.y - origin.y) - f64::from(height)).abs();
                worst = worst.max(error);
                assert!(
                    error < 0.01,
                    "at ({x}, {z}): ray {} vs query {height}",
                    hit.point.y
                );
                let normal = query.normal_at(x, z).unwrap();
                assert!(
                    hit.normal.dot(normal) > 0.999,
                    "at ({x}, {z}): normals {} vs {normal}",
                    hit.normal
                );
            }
            (None, None) => holes += 1,
            (expected, hit) => panic!("at ({x}, {z}): query {expected:?}, ray {hit:?}"),
        }
    }
    assert!(holes > 0, "some rays go through the hole");
    eprintln!("worst height difference {worst} m; {holes} rays through the hole");
}

fn flat_tile_shape(heights: &[u16], holes: &[u8], center: Vec3) -> TerrainTileShape<'static> {
    // Leaked for the test's lifetime.
    TerrainTileShape {
        heights: Box::leak(heights.to_vec().into_boxed_slice()),
        resolution: VERTEX_RESOLUTION as usize,
        holes: Box::leak(holes.to_vec().into_boxed_slice()),
        size: 32.0,
        height_scale: 10.0,
        center,
    }
}

fn ball(world: &mut World, at: Vec3) -> Entity {
    world.spawn_bundle((
        Transform::from_translation(at),
        RigidBody(RigidBodyDesc::default()),
        Collider(ColliderDesc {
            shape: ShapeDesc::Ball { radius: 0.5 },
            ..Default::default()
        }),
    ))
}

#[test]
fn bodies_rest_on_terrain_and_fall_through_its_holes() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let terrain = world.spawn_bundle((Transform::default(),));
    let samples = (VERTEX_RESOLUTION * VERTEX_RESOLUTION) as usize;
    let cells = (CELL_RESOLUTION * CELL_RESOLUTION) as usize;
    // Flat at 5 m, with the cells around (+8, +8) m removed.
    let heights = vec![32768u16; samples];
    let mut holes = vec![0u8; cells.div_ceil(8)];
    for row in 180..210 {
        for column in 180..210 {
            let cell = (row * CELL_RESOLUTION + column) as usize;
            holes[cell / 8] |= 1 << (cell % 8);
        }
    }
    physics
        .insert_terrain_tile(
            terrain,
            (0, 0),
            &flat_tile_shape(&heights, &holes, Vec3::ZERO),
            &TerrainSurface::default(),
        )
        .unwrap();
    let resting = ball(&mut world, Vec3::new(-5.0, 8.0, -5.0));
    let falling = ball(&mut world, Vec3::new(8.0, 8.0, 8.0));
    for _ in 0..120 {
        physics.step(&mut world, FRAME);
    }
    let y = |e| world.get::<Transform>(e).unwrap().translation.y;
    let ground = 32768.0 / 65535.0 * 10.0;
    assert!(
        (y(resting) - (ground + 0.5)).abs() < 0.02,
        "rests at {}",
        y(resting)
    );
    assert!(y(falling) < 0.0, "falls through the hole to {}", y(falling));
}

#[test]
fn tiles_go_with_removal_despawning_and_clearing() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let asset = TerrainAsset::from_heights((2, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
    let layout = TerrainLayout {
        tiles: (2, 1),
        world_size: 64.0,
        height_scale: 1.0,
    };
    let terrain = world.spawn_bundle((Transform::default(),));
    insert_all(
        &mut physics,
        terrain,
        &asset,
        &layout,
        Vec3::ZERO,
        &TerrainSurface::default(),
    );
    assert_eq!(physics.terrain_tiles(terrain), [(0, 0), (1, 0)]);
    assert_eq!(physics.terrain_entities(), [terrain]);
    physics.step(&mut world, FRAME);
    let down = |physics: &Physics, x: f32| {
        physics.raycast(Vec3::new(x, 5.0, 0.0), Vec3::NEG_Y, 10.0, None)
    };
    assert!(down(&physics, -16.0).is_some() && down(&physics, 16.0).is_some());

    assert!(physics.remove_terrain_tile(terrain, (0, 0)));
    assert!(!physics.remove_terrain_tile(terrain, (0, 0)));
    physics.step(&mut world, FRAME);
    assert!(down(&physics, -16.0).is_none() && down(&physics, 16.0).is_some());

    world.despawn(terrain);
    physics.step(&mut world, FRAME);
    assert!(physics.terrain_tiles(terrain).is_empty());
    assert!(down(&physics, 16.0).is_none());

    let terrain = world.spawn_bundle((Transform::default(),));
    insert_all(
        &mut physics,
        terrain,
        &asset,
        &layout,
        Vec3::ZERO,
        &TerrainSurface::default(),
    );
    physics.clear();
    assert!(physics.terrain_entities().is_empty());

    // Bad shapes are refused.
    let error = physics
        .insert_terrain_tile(
            terrain,
            (0, 0),
            &TerrainTileShape {
                heights: &[0; 3],
                resolution: 2,
                holes: &[0],
                size: 1.0,
                height_scale: 1.0,
                center: Vec3::ZERO,
            },
            &TerrainSurface::default(),
        )
        .unwrap_err();
    assert!(error.contains("needs 4 heights, not 3"), "{error}");
}

#[test]
fn snapshots_restore_the_tiles_they_had() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let asset = TerrainAsset::from_heights((2, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
    let layout = TerrainLayout {
        tiles: (2, 1),
        world_size: 64.0,
        height_scale: 1.0,
    };
    let terrain = world.spawn_bundle((Transform::default(),));
    insert_all(
        &mut physics,
        terrain,
        &asset,
        &layout,
        Vec3::ZERO,
        &TerrainSurface::default(),
    );
    physics.remove_terrain_tile(terrain, (1, 0));
    physics.step(&mut world, FRAME);
    let snapshot = physics.snapshot(&world);
    insert_all(
        &mut physics,
        terrain,
        &asset,
        &layout,
        Vec3::ZERO,
        &TerrainSurface::default(),
    );
    physics.remove_terrain_tile(terrain, (0, 0));
    physics.restore(&mut world, &snapshot);
    assert_eq!(physics.terrain_tiles(terrain), [(0, 0)]);
    physics.step(&mut world, FRAME);
    let down = |x: f32| physics.raycast(Vec3::new(x, 5.0, 0.0), Vec3::NEG_Y, 10.0, None);
    assert_eq!(down(-16.0).map(|hit| hit.entity), Some(terrain));
    assert!(down(16.0).is_none());
}

#[test]
fn terrain_tiles_are_on_their_collision_layer() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let layers = CollisionLayers::new(&["default".into(), "ground".into()], &[]).unwrap();
    physics.set_collision_layers(&world, layers.clone());
    let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
    let layout = TerrainLayout {
        tiles: (1, 1),
        world_size: 32.0,
        height_scale: 1.0,
    };
    let terrain = world.spawn_bundle((Transform::default(),));
    let surface = TerrainSurface {
        layer: "ground".into(),
        ..Default::default()
    };
    insert_all(&mut physics, terrain, &asset, &layout, Vec3::ZERO, &surface);
    physics.step(&mut world, FRAME);
    let down = |physics: &Physics, mask| {
        physics.raycast_layers(Vec3::new(1.0, 5.0, 1.0), Vec3::NEG_Y, 10.0, None, mask)
    };
    assert!(down(&physics, layers.mask(&["ground"])).is_some());
    assert!(down(&physics, layers.mask(&["default"])).is_none());

    // Renaming the layers regroups the tiles by name.
    let swapped = CollisionLayers::new(&["ground".into(), "default".into()], &[]).unwrap();
    physics.set_collision_layers(&world, swapped.clone());
    physics.step(&mut world, FRAME);
    assert!(down(&physics, swapped.mask(&["ground"])).is_some());
    assert!(down(&physics, swapped.mask(&["default"])).is_none());
}

#[test]
fn tree_capsules_stand_on_their_tile_and_go_with_it() {
    let mut world = World::new();
    let mut physics = Physics::default();
    let asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| 0);
    let layout = TerrainLayout {
        tiles: (1, 1),
        world_size: 32.0,
        height_scale: 1.0,
    };
    let terrain = world.spawn_bundle((Transform::default(),));
    let capsule = |x: f32| TreeCapsule {
        base: Vec3::new(x, 0.0, 0.0),
        radius: 0.4,
        height: 6.0,
    };
    let error = physics
        .insert_terrain_trees(terrain, (0, 0), &[capsule(0.0)], &TerrainSurface::default())
        .unwrap_err();
    assert!(error.contains("no height field"), "{error}");
    insert_all(
        &mut physics,
        terrain,
        &asset,
        &layout,
        Vec3::ZERO,
        &TerrainSurface::default(),
    );
    physics
        .insert_terrain_trees(
            terrain,
            (0, 0),
            &[capsule(-5.0), capsule(5.0)],
            &TerrainSurface::default(),
        )
        .unwrap();
    assert!(physics.has_terrain_trees(terrain, (0, 0)));
    physics.step(&mut world, FRAME);
    let across = |physics: &Physics, y: f32| {
        physics
            .raycast(Vec3::new(-10.0, y, 0.0), Vec3::X, 20.0, None)
            .map(|hit| (hit.entity, hit.point.x))
    };
    let (entity, x) = across(&physics, 3.0).expect("the first trunk");
    assert_eq!(entity, terrain);
    assert!((x - -5.4).abs() < 1e-3, "{x}");
    assert!(across(&physics, 6.5).is_none(), "above the trees");

    // Replacing them, removing them, and removing the tile.
    physics
        .insert_terrain_trees(terrain, (0, 0), &[capsule(5.0)], &TerrainSurface::default())
        .unwrap();
    physics.step(&mut world, FRAME);
    assert!((across(&physics, 3.0).unwrap().1 - 4.6).abs() < 1e-3);
    physics.remove_terrain_tile(terrain, (0, 0));
    physics.step(&mut world, FRAME);
    assert!(across(&physics, 3.0).is_none());
    assert!(!physics.has_terrain_trees(terrain, (0, 0)));
}

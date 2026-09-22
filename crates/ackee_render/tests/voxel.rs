//! The voxel clipmap: what a frame voxelizes, where the cascades sit, that two runs agree,
//! and the Voxels debug view.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set. Everything here needs the Full tier's compute passes, so on a
//! Downlevel-only GPU the tests check that the clipmap stays away instead.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DebugView, DirectionalLight, MaterialDesc, MeshRenderer, PointLight, RenderError,
    Renderer, TerrainDesc, TerrainLayerLook, TerrainRenderer, Tier, VOXEL_RESOLUTION,
    VoxelSettings, VoxelSnapshot,
};
use ackee_scene::Transform;
use ackee_terrain::{TerrainAsset, TerrainLayer};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

/// The room below, lit from over the shoulder.
fn room(renderer: &mut Renderer) -> World {
    room_lit(renderer, Vec3::new(-0.3, -1.0, -0.5))
}

/// A red room: a 12 m floor, a green cube on it, a sun travelling `sunlight`, and a camera
/// 6 m down the room looking at the cube. The camera sits low, so the finest cascade holds
/// the floor around it.
fn room_lit(renderer: &mut Renderer, sunlight: Vec3) -> World {
    renderer.set_voxel_settings(VoxelSettings {
        enabled: true,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 6.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
        Camera {
            far: 100.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(sunlight, Vec3::Y),
        DirectionalLight::default(),
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(12.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(2.0));
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.1, 0.1, 1.0],
        ..Default::default()
    });
    let green = renderer.create_material(MaterialDesc {
        base_color: [0.1, 0.8, 0.1, 1.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: red,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        MeshRenderer {
            mesh: cube,
            material: green,
        },
    ));
    world
}

/// The finest cascade after one frame, or `None` on a GPU without the Full tier.
fn voxelize(renderer: &mut Renderer, world: &World) -> Option<VoxelSnapshot> {
    renderer.render_world(world).unwrap();
    renderer.read_voxels(0)
}

#[test]
fn the_scene_fills_the_voxels_its_surfaces_pass_through() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer);
    let Some(clipmap) = voxelize(&mut renderer, &world) else {
        assert_eq!(renderer.caps().tier, Tier::Downlevel);
        return;
    };
    // The floor is one voxel thick under the room, and the cube's faces are filled. The
    // camera is at z = 6, so the finest cascade reaches from z = -2 to z = 14.
    for (x, z) in [(0.0, 0.0), (5.0, 5.0), (-5.0, 3.0), (2.5, -1.5)] {
        let on_the_floor = Vec3::new(x, 0.0, z);
        assert!(
            clipmap.filled(on_the_floor),
            "the floor is missing at {on_the_floor}"
        );
        assert!(
            !clipmap.filled(on_the_floor + Vec3::Y * 1.0),
            "something is above the floor at {on_the_floor}"
        );
    }
    // The cube is 2 m across at (0, 1, 0), so its faces are at y = 0 and y = 2 and at
    // x = -1 and x = 1. A surface exactly on a voxel boundary lands in the voxel above it.
    assert!(clipmap.filled(Vec3::new(0.0, 2.0, 0.0)), "the cube's top");
    assert!(clipmap.filled(Vec3::new(1.0, 1.0, 0.0)), "the cube's side");
    assert!(
        !clipmap.filled(Vec3::new(0.0, 1.0, 0.0)),
        "the cube is hollow: only its faces are voxelized"
    );
    // Well past the floor there is nothing, and outside the cascade nothing at all.
    assert!(!clipmap.filled(Vec3::new(0.0, 5.0, 0.0)));
    assert_eq!(clipmap.coord_of(Vec3::new(0.0, 500.0, 0.0)), None);

    // The cascade is 16 m across and the camera 6 m down the room, so it holds 12 m of the
    // floor across and 8 m of it along the view: 48 x 32 voxels at 0.25 m. The cube's six
    // faces add 8 x 8 each at most. Every filled voxel carries its material's color.
    let filled = clipmap.filled_count();
    assert!(
        (48 * 32..48 * 32 + 8 * 8 * 6).contains(&filled),
        "{filled} voxels filled, expected about the floor's 1536"
    );
    // Away from the cube, whose underside shares the floor's voxels.
    let floor = clipmap.at(clipmap.coord_of(Vec3::new(4.0, 0.0, 0.0)).unwrap());
    assert_eq!(floor[3], 255);
    assert!(
        floor[0] > 150 && floor[1] < 60,
        "the floor is red: {floor:?}"
    );
    let cube = clipmap.at(clipmap.coord_of(Vec3::new(0.0, 2.0, 0.0)).unwrap());
    assert!(cube[1] > 150 && cube[0] < 60, "the cube is green: {cube:?}");
}

#[test]
fn the_cascades_sit_around_the_camera_and_hold_what_reaches_them() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer);
    if voxelize(&mut renderer, &world).is_none() {
        return;
    }
    let settings = renderer.voxel_settings();
    let camera = Vec3::new(0.0, 2.0, 6.0);
    for cascade in 0..3 {
        let snapshot = renderer.read_voxels(cascade).unwrap();
        assert_eq!(snapshot.cascade.voxel_size, settings.voxel_size_of(cascade));
        let middle = (snapshot.cascade.origin + snapshot.cascade.end()) * 0.5;
        assert!(
            (camera - middle).abs().max_element() <= snapshot.cascade.voxel_size,
            "cascade {cascade} is not around the camera"
        );
        // Each cascade holds the same 12 m floor, in four times fewer voxels across.
        let filled = snapshot.filled_count();
        let expected = (12.0 / snapshot.cascade.voxel_size) as usize;
        assert!(
            filled >= expected * expected / 2,
            "cascade {cascade} holds {filled} voxels, expected about {}",
            expected * expected
        );
    }
    // A coarser clipmap reaches further with the same voxels.
    renderer.set_voxel_settings(VoxelSettings {
        enabled: true,
        voxel_size: 1.0,
    });
    let coarse = voxelize(&mut renderer, &world).unwrap();
    assert_eq!(coarse.cascade.voxel_size, 1.0);
    // The 12 m floor is 12 x 12 voxels now, and the cube adds a few dozen at most.
    let filled = coarse.filled_count();
    assert!((144..144 + 36).contains(&filled), "{filled} voxels filled");
}

#[test]
fn two_runs_of_a_frame_voxelize_identically() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer);
    let Some(first) = voxelize(&mut renderer, &world) else {
        return;
    };
    // Surfaces that share a voxel are resolved with `atomicMax`, so the order the threads run
    // in can't change what a frame leaves behind.
    for _ in 0..3 {
        assert_eq!(voxelize(&mut renderer, &world).unwrap(), first);
    }
}

#[test]
fn the_voxels_debug_view_draws_the_clipmap() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = room(&mut renderer);
    renderer.render_world(&world).unwrap();
    let lit = renderer.read_pixels().unwrap();
    renderer.set_debug_view(DebugView::Voxels);
    renderer.render_world(&world).unwrap();
    let voxels = renderer.read_pixels().unwrap();
    save(&voxels, "debug_voxels.png");
    if !renderer.has_voxel_clipmap() {
        assert_eq!(
            voxels.rgba8, lit.rgba8,
            "without a clipmap the scene is lit"
        );
        return;
    }
    assert_ne!(voxels.rgba8, lit.rgba8);
    // The camera looks down the room, so the floor's voxels fill the lower half in red and
    // the cube's stand in front of them in green.
    let floor = voxels.pixel(WIDTH / 2, HEIGHT - 8);
    assert!(
        floor[0] > floor[1] + 20 && floor[0] > 30,
        "the floor's voxels are red: {floor:?}"
    );
    let filled = (0..WIDTH * HEIGHT)
        .filter(|i| {
            let pixel = voxels.pixel(i % WIDTH, i / WIDTH);
            pixel[0] > 10 || pixel[1] > 10 || pixel[2] > 10
        })
        .count();
    assert!(
        filled > (WIDTH * HEIGHT / 8) as usize,
        "only {filled} pixels hit a voxel"
    );
}

#[test]
fn voxels_are_only_read_where_the_cascades_hold_them() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // Nothing builds the clipmap until something asks for it.
    assert!(!renderer.has_voxel_clipmap());
    assert_eq!(renderer.read_voxels(0), None);
    let world = room(&mut renderer);
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.read_voxels(VOXEL_RESOLUTION as usize), None);
    assert_eq!(
        renderer.has_voxel_clipmap(),
        renderer.read_voxels(0).is_some()
    );
    assert_eq!(
        renderer.caps().tier == Tier::Full,
        renderer.has_voxel_clipmap()
    );
}

fn brightness(radiance: [f32; 3]) -> f32 {
    radiance[0] + radiance[1] + radiance[2]
}

#[test]
fn the_sun_lights_the_voxels_it_reaches_and_leaves_the_shadowed_ones_dark() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // Almost straight down, so the cube's shadow falls on the floor right under it.
    let world = room_lit(&mut renderer, Vec3::new(0.01, -1.0, 0.0));
    let Some(clipmap) = voxelize(&mut renderer, &world) else {
        return;
    };
    let open = clipmap.light_at(Vec3::new(4.0, 0.0, 0.0));
    let shadowed = clipmap.light_at(Vec3::new(0.0, 0.0, 0.0));
    assert!(brightness(open) > 0.05, "the open floor is lit: {open:?}");
    assert!(
        brightness(shadowed) < brightness(open) * 0.25,
        "the floor under the cube is in its shadow: {shadowed:?} against {open:?}"
    );
    // A Lambertian surface sends back its albedo over pi of what arrives, so the light
    // leaving the red floor is red whatever colour the sun is.
    assert!(
        open[0] > open[1] * 4.0 && open[0] > open[2] * 4.0,
        "the floor's bounce is red: {open:?}"
    );
    // The cube's top faces the sun; its sides only catch it edge on.
    let top = clipmap.light_at(Vec3::new(0.0, 2.0, 0.0));
    let side = clipmap.light_at(Vec3::new(1.0, 1.0, 0.0));
    assert!(
        brightness(top) > brightness(side) * 4.0,
        "the cube's top {top:?} against its side {side:?}"
    );
    assert!(top[1] > top[0] * 4.0, "the cube's bounce is green: {top:?}");
    // Empty voxels carry no light at all.
    assert_eq!(clipmap.light_at(Vec3::new(4.0, 3.0, 0.0)), [0.0; 3]);
}

#[test]
fn an_emissive_surface_carries_its_own_light() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The sun points away from the floor and there is nothing else, so whatever the clipmap
    // holds is the material's own light.
    let mut world = room_lit(&mut renderer, Vec3::Y);
    let glow = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        emissive: [0.0, 4.0, 0.0],
        ..Default::default()
    });
    let plate = renderer.upload_mesh(&MeshData::plane(2.0, 1.0));
    world.spawn_bundle((
        Transform::from_xyz(4.0, 1.0, 0.0),
        MeshRenderer {
            mesh: plate,
            material: glow,
        },
    ));
    let Some(clipmap) = voxelize(&mut renderer, &world) else {
        return;
    };
    let lit = clipmap.light_at(Vec3::new(4.0, 1.0, 0.0));
    // The emissive light packs as RGBE with a byte of mantissa, so 4.0 comes back within 1%.
    assert!((lit[1] - 4.0).abs() < 0.05, "{lit:?}");
    assert_eq!([lit[0], lit[2]], [0.0, 0.0], "{lit:?}");
    // The floor, facing away from the sun and emitting nothing, is black.
    assert_eq!(clipmap.light_at(Vec3::new(-4.0, 0.0, 0.0)), [0.0; 3]);
}

#[test]
fn a_point_light_reaches_the_voxels_within_its_range() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut world = room_lit(&mut renderer, Vec3::Y);
    world.spawn_bundle((
        Transform::from_xyz(-4.0, 1.0, 0.0),
        PointLight {
            color: [1.0, 1.0, 1.0],
            intensity: 2000.0,
            range: 5.0,
            shadows: false,
            ..Default::default()
        },
    ));
    let Some(clipmap) = voxelize(&mut renderer, &world) else {
        return;
    };
    let under = clipmap.light_at(Vec3::new(-4.0, 0.0, 0.0));
    let beyond = clipmap.light_at(Vec3::new(4.0, 0.0, 0.0));
    assert!(brightness(under) > 0.05, "under the lamp: {under:?}");
    assert_eq!(beyond, [0.0; 3], "past its range: {beyond:?}");
}

#[test]
fn the_debug_view_follows_the_light_and_not_just_the_albedo() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_debug_view(DebugView::Voxels);
    let lit = room(&mut renderer);
    renderer.render_world(&lit).unwrap();
    let daylight = renderer.read_pixels().unwrap();
    // The same room with the sun pointing up: the voxels are all still there, but dark.
    let dark = room_lit(&mut renderer, Vec3::Y);
    renderer.render_world(&dark).unwrap();
    let night = renderer.read_pixels().unwrap();
    save(&night, "debug_voxels_dark.png");
    if !renderer.has_voxel_clipmap() {
        return;
    }
    let total = |image: &ImageData| -> u64 {
        (0..WIDTH * HEIGHT)
            .map(|i| {
                let pixel = image.pixel(i % WIDTH, i / WIDTH);
                u64::from(pixel[0]) + u64::from(pixel[1]) + u64::from(pixel[2])
            })
            .sum()
    };
    assert!(
        total(&night) * 4 < total(&daylight),
        "the view darkens without the sun: {} against {}",
        total(&night),
        total(&daylight)
    );
}

/// A terrain of `tiles` 64 m tiles whose samples come from `heights`, placed at the origin and
/// reaching 100 m up, with a camera 1 m above the ground at `look`.
fn ground(renderer: &mut Renderer, tiles: (u32, u32), heights: impl Fn(u32, u32) -> u16) -> World {
    renderer.set_voxel_settings(VoxelSettings {
        enabled: true,
        ..Default::default()
    });
    let asset = TerrainAsset::from_heights(tiles, vec![TerrainLayer::new("ground")], heights);
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 11.0, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera {
            far: 500.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        // Straight down, so a flat terrain's voxels are lit and a slope's are shaded by angle.
        Transform::default().looking_to(Vec3::new(0.01, -1.0, 0.0), Vec3::Y),
        DirectionalLight::default(),
    ));
    let desc = TerrainDesc {
        tiles,
        world_size: 64.0 * tiles.0 as f32,
        height_scale: 100.0,
        layers: vec![TerrainLayerLook {
            albedo: [0.1, 0.2, 0.8],
            roughness: 0.9,
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
        detail: 2.0,
        slots: 16,
    };
    let terrain = renderer.create_terrain(&desc);
    for (x, z) in asset.manifest.tile_coords() {
        assert!(renderer.upload_terrain_tile(terrain, x, z, asset.tile(x, z)));
    }
    world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
    world
}

/// 10 m of a 100 m height scale.
const TEN_METERS: u16 = 6553;

#[test]
fn a_flat_terrain_fills_one_voxel_under_every_column() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let world = ground(&mut renderer, (1, 1), |_, _| TEN_METERS);
    let Some(clipmap) = voxelize(&mut renderer, &world) else {
        return;
    };
    let height = f32::from(TEN_METERS) / 65535.0 * 100.0;
    // The cascade is 16 m across around a camera 1 m up, so it holds all 64 x 64 of its
    // columns of ground and exactly one voxel in each.
    assert_eq!(clipmap.filled_count(), 64 * 64);
    for (x, z) in [(0.0, 0.0), (5.0, -5.0), (-7.0, 3.0)] {
        let on_the_ground = Vec3::new(x, height, z);
        assert!(clipmap.filled(on_the_ground), "the ground at {x}, {z}");
        assert!(!clipmap.filled(on_the_ground + Vec3::Y * 0.5));
        assert!(!clipmap.filled(on_the_ground - Vec3::Y * 0.5));
    }
    // The layer's albedo, and the sun straight overhead lighting it.
    let voxel = clipmap.at(clipmap.coord_of(Vec3::new(0.0, height, 0.0)).unwrap());
    assert!(voxel[2] > voxel[0] * 3 && voxel[3] == 255, "{voxel:?}");
    let lit = clipmap.light_at(Vec3::new(0.0, height, 0.0));
    assert!(lit[2] > lit[0] * 3.0 && lit[2] > 0.01, "{lit:?}");
}

#[test]
fn a_slope_puts_its_voxels_along_the_hill() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A ramp along X: a metre of height every 8 m, through the middle of the tile.
    let world = ground(&mut renderer, (1, 1), |column, _| {
        TEN_METERS + (column as f32 * 0.25 / 8.0 / 100.0 * 65535.0) as u16
    });
    let Some(clipmap) = voxelize(&mut renderer, &world) else {
        return;
    };
    // Still one voxel per column, and the ground rises from one side to the other.
    assert_eq!(clipmap.filled_count(), 64 * 64);
    let height_at = |x: f32| -> Option<f32> {
        // Any height inside the cascade will do; the column is what matters.
        let coord = clipmap.coord_of(Vec3::new(x, 11.0, 0.0))?;
        (0..64)
            .find(|&y| clipmap.at([coord[0], y, coord[2]])[3] > 0)
            .map(|y| clipmap.cascade.origin.y + (y as f32 + 0.5) * clipmap.cascade.voxel_size)
    };
    let west = height_at(-6.0).expect("ground to the west");
    let east = height_at(6.0).expect("ground to the east");
    assert!(
        east - west > 1.0 && east - west < 2.0,
        "12 m along a 1-in-8 ramp is about 1.5 m: {west} to {east}"
    );
}

#[test]
fn a_hole_in_the_ground_leaves_its_voxels_empty() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_voxel_settings(VoxelSettings {
        enabled: true,
        ..Default::default()
    });
    let mut asset =
        TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("ground")], |_, _| TEN_METERS);
    // The tile is 64 m of 256 cells, and the camera stands over its middle: a 40-cell hole
    // there is 10 m across, well inside the finest cascade.
    for row in 108..148 {
        for column in 108..148 {
            asset.tile_mut(0, 0).set_hole(column, row, true);
        }
    }
    let mut world = ground(&mut renderer, (1, 1), |_, _| TEN_METERS);
    let terrain = world
        .query::<&TerrainRenderer>()
        .next()
        .expect("a terrain")
        .terrain;
    assert!(renderer.upload_terrain_tile(terrain, 0, 0, asset.tile(0, 0)));
    let Some(clipmap) = voxelize(&mut renderer, &world) else {
        return;
    };
    let height = f32::from(TEN_METERS) / 65535.0 * 100.0;
    assert!(
        !clipmap.filled(Vec3::new(0.0, height, 0.0)),
        "over the hole"
    );
    assert!(clipmap.filled(Vec3::new(7.0, height, 0.0)), "beside it");
    // 40 cells of 0.25 m are 10 m, which is 40 of the cascade's columns.
    let missing = 64 * 64 - clipmap.filled_count();
    assert!((1000..1700).contains(&missing), "{missing} columns empty");
}

/// The room with more in it: a 60 m deck that crosses every cascade and a 40 m wall leaning
/// off every axis, both made of triangles far wider than a thread of their own rasterizes,
/// and a small cube to move about. Returns the world, the cube and the camera.
fn hangar(renderer: &mut Renderer) -> (World, ackee_ecs::Entity, ackee_ecs::Entity) {
    let mut world = room(renderer);
    let camera = world
        .query::<(ackee_ecs::Entity, &Camera)>()
        .next()
        .expect("the room has a camera")
        .0;
    let plane = renderer.upload_mesh(&MeshData::plane(1.0, 1.0));
    let small = renderer.upload_mesh(&MeshData::cube(0.5));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.55, 1.0],
        ..Default::default()
    });
    let lamp = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.8, 0.2, 1.0],
        emissive: [2.0, 1.5, 0.5],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::from_xyz(3.0, 4.1, 1.0).with_scale(Vec3::new(60.0, 1.0, 60.0)),
        MeshRenderer {
            mesh: plane,
            material: grey,
        },
    ));
    let mut wall = Transform::from_xyz(-4.3, 1.7, 2.2).with_scale(Vec3::new(40.0, 1.0, 9.0));
    wall.rotate_x(1.1);
    wall.rotate_y(0.37);
    wall.rotate_z(0.2);
    world.spawn_bundle((
        wall,
        MeshRenderer {
            mesh: plane,
            material: grey,
        },
    ));
    let cube = world.spawn_bundle((
        Transform::from_xyz(2.3, 0.6, 4.1),
        MeshRenderer {
            mesh: small,
            material: lamp,
        },
    ));
    (world, cube, camera)
}

/// Every cascade as the last frame left it.
fn cascades(renderer: &Renderer) -> Vec<VoxelSnapshot> {
    (0..ackee_render::VOXEL_CASCADES)
        .map(|cascade| renderer.read_voxels(cascade).expect("a clipmap"))
        .collect()
}

#[test]
fn large_triangles_fill_the_voxels_a_thread_of_their_own_would() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let (world, ..) = hangar(&mut renderer);
    if voxelize(&mut renderer, &world).is_none() {
        return;
    }
    let by_rows = cascades(&renderer);
    // The deck crosses the finest cascade, so it fills a whole layer of it.
    assert!(by_rows[0].filled_count() >= 64 * 64);
    renderer.set_voxel_row_threads(false);
    renderer.render_world(&world).unwrap();
    assert_eq!(cascades(&renderer), by_rows);
}

#[test]
fn surfaces_at_rest_are_kept_and_the_voxels_are_the_ones_a_first_frame_gives() {
    let (Some(mut kept), Some(mut fresh)) = (headless_renderer(), headless_renderer()) else {
        return;
    };
    let (mut world, cube, camera) = hangar(&mut kept);
    let (mut fresh_world, fresh_cube, fresh_camera) = hangar(&mut fresh);
    if voxelize(&mut kept, &world).is_none() {
        return;
    }
    // `fresh` never renders a surface for long enough to keep it, so every frame of it
    // voxelizes the whole scene, and is what `kept` has to go on matching.
    let settle = |renderer: &mut Renderer, world: &World| {
        for _ in 0..ackee_render::SETTLE_FRAMES + 2 {
            renderer.render_world(world).unwrap();
        }
    };
    settle(&mut kept, &world);
    fresh.render_world(&fresh_world).unwrap();
    assert_eq!(cascades(&kept), cascades(&fresh), "at rest");

    // A surface that moves leaves the voxels it was in, the frame it moves.
    let moved = Transform::from_xyz(-1.2, 1.4, 3.3);
    *world.get_mut::<Transform>(cube).unwrap() = moved;
    *fresh_world.get_mut::<Transform>(fresh_cube).unwrap() = moved;
    kept.render_world(&world).unwrap();
    fresh.render_world(&fresh_world).unwrap();
    let after_move = cascades(&fresh);
    assert_eq!(cascades(&kept), after_move, "the frame the cube moved");
    assert!(!after_move[0].filled(Vec3::new(2.3, 0.6, 4.1)));
    // And it comes to rest where it stopped, without the clipmap changing.
    settle(&mut kept, &world);
    assert_eq!(cascades(&kept), after_move, "after the cube came to rest");

    // A step takes the finest cascade to a new corner and leaves the coarsest where it was.
    for (world, camera) in [(&mut world, camera), (&mut fresh_world, fresh_camera)] {
        world.get_mut::<Transform>(camera).unwrap().translation += Vec3::new(0.3, 0.0, -0.6);
    }
    kept.render_world(&world).unwrap();
    fresh.render_world(&fresh_world).unwrap();
    let after_step = cascades(&fresh);
    assert_ne!(after_step[0].cascade, after_move[0].cascade);
    assert_eq!(after_step[2].cascade, after_move[2].cascade);
    assert_eq!(cascades(&kept), after_step, "the frame the camera stepped");
    settle(&mut kept, &world);
    assert_eq!(cascades(&kept), after_step, "after the camera stopped");

    // A surface that goes leaves too.
    assert!(world.despawn(cube) && fresh_world.despawn(fresh_cube));
    kept.render_world(&world).unwrap();
    fresh.render_world(&fresh_world).unwrap();
    assert_eq!(cascades(&kept), cascades(&fresh), "without the cube");
}

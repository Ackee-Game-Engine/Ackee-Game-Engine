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
    Camera, DebugView, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer, Tier,
    VOXEL_RESOLUTION, VoxelSettings, VoxelSnapshot,
};
use ackee_scene::Transform;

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

/// A red room: a 12 m floor, a green cube on it, and a camera above the middle looking down.
/// The camera sits at the origin's height so the finest cascade holds all of it.
fn room(renderer: &mut Renderer) -> World {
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
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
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

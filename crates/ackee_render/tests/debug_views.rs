//! Debug views: albedo, normals, light clusters, shadow cascades and overdraw.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DebugView, DirectionalLight, MaterialDesc, MeshRenderer, PointLight, RenderError,
    Renderer, Tier,
};
use ackee_scene::Transform;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

/// A camera looking down at a large floor with an orange cube on it, and a sun.
fn scene(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 6.0, 8.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            far: 300.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.5), Vec3::Y),
        DirectionalLight::default(),
    ));
    let floor = renderer.upload_mesh(&MeshData::plane(400.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(2.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        ..Default::default()
    });
    let orange = renderer.create_material(MaterialDesc {
        base_color: [1.0, 0.5, 0.0, 1.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        MeshRenderer {
            mesh: cube,
            material: orange,
        },
    ));
    world
}

fn close(pixel: [u8; 4], expected: [u8; 3], tolerance: u8) -> bool {
    pixel[..3]
        .iter()
        .zip(expected)
        .all(|(&a, b)| a.abs_diff(b) <= tolerance)
}

#[test]
fn albedo_and_normal_views_show_material_and_geometry() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let world = scene(&mut renderer);
    let lit = render(&mut renderer, &world);

    renderer.set_debug_view(DebugView::Albedo);
    let albedo = render(&mut renderer, &world);
    save(&albedo, "debug_albedo.png");
    // Linear 0.5 grey is 188 in sRGB; the cube's orange is (255, 188, 0).
    assert!(
        close(albedo.pixel(10, 110), [188, 188, 188], 2),
        "{:?}",
        albedo.pixel(10, 110)
    );
    assert!(
        close(albedo.pixel(80, 55), [255, 188, 0], 2),
        "{:?}",
        albedo.pixel(80, 55)
    );

    renderer.set_debug_view(DebugView::Normals);
    let normals = render(&mut renderer, &world);
    save(&normals, "debug_normals.png");
    // The floor faces +Y: (0.5, 1, 0.5) in linear color.
    assert!(
        close(normals.pixel(10, 110), [188, 255, 188], 2),
        "{:?}",
        normals.pixel(10, 110)
    );

    renderer.set_debug_view(DebugView::None);
    assert_eq!(
        render(&mut renderer, &world).rgba8,
        lit.rgba8,
        "back to the lit scene"
    );
}

#[test]
fn the_light_cluster_view_heats_up_where_lights_crowd() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let tiers: &[Tier] = if renderer.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        let mut world = scene(&mut renderer);
        // Twenty small lights in a tight ring on the left of the view.
        for i in 0..20 {
            let angle = i as f32 / 20.0 * std::f32::consts::TAU;
            world.spawn_bundle((
                Transform::from_xyz(-4.0 + angle.cos() * 0.5, 0.5, angle.sin() * 0.5),
                PointLight {
                    range: 2.0,
                    ..Default::default()
                },
            ));
        }
        renderer.set_debug_view(DebugView::LightClusters);
        let heat = render(&mut renderer, &world);
        save(&heat, &format!("debug_clusters_{tier:?}.png"));
        let [r, ..] = heat.pixel(32, 60);
        assert!(r > 200, "{tier:?}: crowded: {:?}", heat.pixel(32, 60));
        let far = heat.pixel(150, 110);
        assert!(
            far[2] > far[0] && far[1] < 100,
            "{tier:?}: no lights: {far:?}"
        );
    }
}

#[test]
fn the_cascade_view_colors_distance_bands_and_overdraw_counts_layers() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let world = scene(&mut renderer);
    renderer.set_debug_view(DebugView::Cascades);
    let cascades = render(&mut renderer, &world);
    save(&cascades, "debug_cascades.png");
    // Down the side of the view, from the near floor to the horizon, the floor crosses the
    // frame's cascades (four on Full, two on Downlevel), each with its own tint.
    let cascade_count = renderer.stats().shadow_cascades as usize;
    let tint = |p: [u8; 4]| {
        let [r, g, b, _] = p.map(i32::from);
        if r > 150 && g > 150 && b < 120 {
            "yellow"
        } else if r >= g && r >= b {
            "red"
        } else if g >= b {
            "green"
        } else {
            "blue"
        }
    };
    let mut tints: Vec<&str> = (0..120).map(|y| tint(cascades.pixel(20, y))).collect();
    tints.dedup();
    assert!(
        tints.len() >= cascade_count.min(3),
        "cascade bands from top to bottom: {tints:?}"
    );

    renderer.set_debug_view(DebugView::Overdraw);
    let overdraw = render(&mut renderer, &world);
    save(&overdraw, "debug_overdraw.png");
    let floor_only = overdraw.pixel(10, 110);
    let cube_over_floor = overdraw.pixel(80, 55);
    assert!(
        cube_over_floor[0] > floor_only[0] + 20,
        "the cube's pixels are drawn more often: {cube_over_floor:?} vs {floor_only:?}"
    );
}

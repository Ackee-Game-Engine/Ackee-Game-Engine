//! Phase 59c: a world canvas with `depth_test` is hidden where the scene is nearer the camera,
//! and shows where it is not; one without is drawn over the scene, as every world canvas was.
//! On both tiers.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;
use ackee_scene::ui::{UiCanvas, UiCommand, WorldCanvas};

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(320, 180)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A wall across the middle of the view at z = 0, and a magenta canvas at `z` (the camera
/// is at z = 6, looking down -z), tested against the scene's depth or not.
fn render(renderer: &mut Renderer, z: f32, depth_test: bool) -> ackee_asset::ImageData {
    let wall = renderer.upload_mesh(&ackee_asset::MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.3, 0.3, 0.3, 1.0],
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.5, -1.0), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(1.0, 6.0, 0.2)),
        MeshRenderer {
            mesh: wall,
            material: grey,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, z),
        WorldCanvas {
            size: [8.0, 4.0],
            units: [800.0, 400.0],
            billboard: false,
            depth_test,
            commands: vec![UiCommand::Rect {
                rect: [0.0, 0.0, 800.0, 400.0],
                color: [1.0, 0.0, 1.0, 1.0],
            }],
        },
    ));
    // The screen's own canvas, empty: world canvases ride on it.
    world.insert_resource(UiCanvas::default());
    renderer.render_world(&world).unwrap();
    renderer.read_pixels().unwrap()
}

fn magenta(image: &ackee_asset::ImageData, x: u32, y: u32) -> bool {
    let [r, g, b, _] = image.pixel(x, y);
    r > 200 && g < 60 && b > 200
}

#[test]
fn a_depth_tested_world_canvas_hides_behind_the_scene() {
    let Some(probe) = headless_renderer() else {
        return;
    };
    let tiers: &[Tier] = if probe.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    drop(probe);
    for &tier in tiers {
        let mut renderer = headless_renderer().expect("found once already");
        renderer.set_tier(tier).unwrap();
        // Behind the wall: tested, the wall's middle covers it and its sides show; not
        // tested, it is drawn over the wall as before.
        let behind = render(&mut renderer, -2.0, true);
        assert!(
            !magenta(&behind, 160, 90),
            "{tier:?}: a tested canvas behind the wall shows through it"
        );
        assert!(
            magenta(&behind, 120, 90) && magenta(&behind, 200, 90),
            "{tier:?}: a tested canvas is hidden where nothing is in front of it"
        );
        let on_top = render(&mut renderer, -2.0, false);
        assert!(
            magenta(&on_top, 160, 90),
            "{tier:?}: an untested canvas draws over the scene"
        );
        // In front of the wall: tested or not, it shows.
        let in_front = render(&mut renderer, 2.0, true);
        assert!(
            magenta(&in_front, 160, 90),
            "{tier:?}: a tested canvas in front of the wall is hidden"
        );
    }
}

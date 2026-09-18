//! Global material parameters: one named value many materials multiply by.
//!
//! Frames are rendered without tonemapping or bloom, so pixels are the linear light values
//! (sRGB-encoded). Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostSettings, RenderError, Renderer,
};
use ackee_scene::Transform;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(mut renderer) => {
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                ..Default::default()
            });
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// The red channel at a pixel, decoded from sRGB to linear.
fn linear(image: &ImageData, x: u32, y: u32) -> f32 {
    let c = f32::from(image.pixel(x, y)[0]) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
fn a_parameter_darkens_every_material_that_binds_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // Two quads side by side, lit flat from above. The left one binds the parameter, the
    // right one does not, so the frame says both what changed and what did not.
    let tint = renderer
        .material_parameter_slot("tint")
        .expect("the table is empty");
    let quad = renderer.upload_mesh(&MeshData::plane(8.0, 1.0));
    let bound = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        base_color_parameter: Some(tint),
        ..Default::default()
    });
    let unbound = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        ..Default::default()
    });

    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 10.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 90f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        DirectionalLight {
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(-6.0, 0.0, 0.0),
        MeshRenderer {
            mesh: quad,
            material: bound,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(6.0, 0.0, 0.0),
        MeshRenderer {
            mesh: quad,
            material: unbound,
        },
    ));

    // The camera covers world x = (px - 32) / 3.2, so x = 12 is the left quad and x = 52
    // the right one.
    let (left, right) = (12, 52);
    let materials_before = renderer.material_count();

    renderer.render_world(&world).unwrap();
    let before = renderer.read_pixels().unwrap();
    let (bound_before, unbound_before) = (linear(&before, left, 32), linear(&before, right, 32));
    assert!(
        bound_before > 0.01,
        "the quads are lit to begin with: {bound_before}"
    );
    assert!(
        (bound_before - unbound_before).abs() < 0.01,
        "an unset parameter reads one, so the two quads match: \
         {bound_before} and {unbound_before}"
    );

    // One value, one frame.
    renderer.set_material_parameter("tint", [0.25, 0.25, 0.25, 1.0]);
    renderer.render_world(&world).unwrap();
    let after = renderer.read_pixels().unwrap();
    let (bound_after, unbound_after) = (linear(&after, left, 32), linear(&after, right, 32));

    let ratio = bound_after / bound_before;
    assert!(
        (ratio - 0.25).abs() < 0.03,
        "the bound quad is a quarter as bright: {bound_before} -> {bound_after} ({ratio})"
    );
    assert!(
        (unbound_after - unbound_before).abs() < 0.01,
        "the quad that binds nothing did not move: {unbound_before} -> {unbound_after}"
    );
    assert_eq!(
        renderer.material_count(),
        materials_before,
        "no material was built again: the parameter is a write into one uniform"
    );
    assert_eq!(
        renderer.material_parameter("tint"),
        Some([0.25, 0.25, 0.25, 1.0])
    );
}

#[test]
fn slots_are_handed_out_once_and_never_move() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A material can name a parameter before anything has set it, and still read it after.
    let wetness = renderer.material_parameter_slot("wetness").unwrap();
    assert_eq!(renderer.material_parameter_slot("wetness"), Some(wetness));
    let dust = renderer.material_parameter_slot("dust").unwrap();
    assert_ne!(dust, wetness);

    renderer.set_material_parameter("dust", [0.5; 4]);
    renderer.set_material_parameter("wetness", [0.25; 4]);
    assert_eq!(renderer.material_parameter_slot("wetness"), Some(wetness));
    assert_eq!(renderer.material_parameter("wetness"), Some([0.25; 4]));

    // A name that was never mentioned has no value at all, which is how a profile tells
    // "not set" from "set to zero".
    assert_eq!(renderer.material_parameter("rust"), None);

    let named: Vec<String> = renderer
        .material_parameters()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(named, ["wetness", "dust"], "in the order slots were given");
}

#[test]
fn the_table_has_a_limit_and_says_so() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    for i in 0..ackee_render::MAX_MATERIAL_PARAMETERS {
        assert_eq!(
            renderer.material_parameter_slot(&format!("p{i}")),
            Some(i as u32)
        );
    }
    assert_eq!(
        renderer.material_parameter_slot("one too many"),
        None,
        "the table is full, and a material that named this multiplies by nothing"
    );
}

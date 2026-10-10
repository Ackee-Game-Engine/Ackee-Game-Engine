//! A game's post effects (Phase 63c): an identity effect at any stage leaves the frame byte
//! for byte as it was, a parameter set at run time reaches the shader, and an effect that does
//! not compile is refused.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshRenderer, PostEffect, PostSettings,
    PostStage, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 96;
const HEIGHT: u32 = 64;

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

fn tiers(renderer: &Renderer) -> &'static [Tier] {
    if renderer.info().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    }
}

const IDENTITY: &str = "fn effect(input: PostInput) -> vec4<f32> { return input.color; }";

const TINT: &str = "fn effect(input: PostInput) -> vec4<f32> {
    return vec4<f32>(input.color.rgb * params.values[0].rgb, input.color.a);
}";

fn scene(renderer: &mut Renderer) -> World {
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.7, 0.6, 0.5, 1.0],
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_translation(Vec3::new(1.2, 1.0, 2.5)).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.1, 0.2, 0.4, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: cube,
            material,
        },
    ));
    world
}

fn effect(stage: PostStage, source: &str, parameters: Vec<[f32; 4]>) -> PostEffect {
    PostEffect {
        stage,
        order: 0,
        source: source.into(),
        parameters,
        enabled: true,
    }
}

#[test]
fn an_identity_effect_at_any_stage_leaves_the_frame_as_it_was() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        for anti_aliasing in [AntiAliasing::None, AntiAliasing::Fxaa] {
            renderer.set_post_settings(PostSettings {
                anti_aliasing,
                ..Default::default()
            });
            let world = scene(&mut renderer);
            renderer.render_world(&world).unwrap();
            let before = renderer.read_pixels().unwrap();
            for stage in [
                PostStage::BeforeTonemap,
                PostStage::AfterTonemap,
                PostStage::BeforeUi,
            ] {
                renderer
                    .add_post_effect("identity", effect(stage, IDENTITY, Vec::new()))
                    .unwrap();
                renderer.render_world(&world).unwrap();
                let after = renderer.read_pixels().unwrap();
                assert!(
                    before.rgba8 == after.rgba8,
                    "{tier:?} {anti_aliasing:?} {stage:?}: the identity effect changed the frame"
                );
            }
            // Two at once, at every stage, still change nothing.
            renderer
                .add_post_effect(
                    "identity 2",
                    effect(PostStage::AfterTonemap, IDENTITY, Vec::new()),
                )
                .unwrap();
            renderer
                .add_post_effect(
                    "identity 3",
                    effect(PostStage::BeforeTonemap, IDENTITY, Vec::new()),
                )
                .unwrap();
            renderer.render_world(&world).unwrap();
            assert!(before.rgba8 == renderer.read_pixels().unwrap().rgba8);
            for name in ["identity", "identity 2", "identity 3"] {
                assert!(renderer.remove_post_effect(name));
            }
        }
    }
}

#[test]
fn a_parameter_set_at_run_time_reaches_the_shader() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let world = scene(&mut renderer);
        for stage in [PostStage::BeforeTonemap, PostStage::AfterTonemap] {
            renderer
                .add_post_effect("tint", effect(stage, TINT, vec![[1.0, 1.0, 1.0, 1.0]]))
                .unwrap();
            renderer.render_world(&world).unwrap();
            let white = renderer.read_pixels().unwrap();
            assert!(renderer.set_post_effect_parameter("tint", 0, [1.0, 0.0, 0.0, 1.0]));
            assert_eq!(
                renderer.post_effect_parameter("tint", 0),
                Some([1.0, 0.0, 0.0, 1.0])
            );
            renderer.render_world(&world).unwrap();
            let red = renderer.read_pixels().unwrap();
            save(&red, &format!("post_effect_red_{tier:?}_{stage:?}.png"));
            assert!(white.rgba8.chunks(4).any(|p| p[1] > 40));
            assert!(
                red.rgba8.chunks(4).all(|p| p[1] == 0 && p[2] == 0),
                "{tier:?} {stage:?}: only red is left"
            );
            assert!(red.rgba8.chunks(4).any(|p| p[0] > 40));
            // Off, the frame is the frame without it.
            assert!(renderer.set_post_effect_enabled("tint", false));
            renderer.render_world(&world).unwrap();
            assert!(
                renderer
                    .read_pixels()
                    .unwrap()
                    .rgba8
                    .chunks(4)
                    .any(|p| p[1] > 40)
            );
            assert!(renderer.remove_post_effect("tint"));
        }
        // No parameter past the ones it declares, and no effect by another name.
        renderer
            .add_post_effect("tint", effect(PostStage::BeforeUi, TINT, vec![[1.0; 4]]))
            .unwrap();
        assert!(!renderer.set_post_effect_parameter("tint", 1, [0.0; 4]));
        assert!(!renderer.set_post_effect_parameter("shade", 0, [0.0; 4]));
        assert!(renderer.remove_post_effect("tint"));
    }
}

#[test]
fn an_effect_that_does_not_compile_is_refused() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let error = renderer
        .add_post_effect(
            "broken",
            effect(
                PostStage::AfterTonemap,
                "fn effect(input: PostInput) -> vec4<f32> { return input.colour; }",
                Vec::new(),
            ),
        )
        .unwrap_err();
    assert!(error.contains("colour"), "{error}");
    assert!(renderer.post_effect("broken").is_none());
    let error = renderer
        .add_post_effect(
            "crowded",
            effect(PostStage::AfterTonemap, IDENTITY, vec![[0.0; 4]; 17]),
        )
        .unwrap_err();
    assert!(error.contains("at most 16"), "{error}");
}

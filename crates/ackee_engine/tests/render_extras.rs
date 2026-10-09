//! Phase 63: lens flares, crowds drawn from vertex animation textures, and a game's own post
//! effects, in the engine.
//!
//! The playground's crowd plays and cheers and its dusk deepens in a headless run, with no
//! renderer at all, and the run's report keeps the crowd. With a renderer, a crowd section is
//! drawn in one instanced draw, a light's flare section reaches its entity, and a scene's post
//! effects reach the renderer, their parameters set by name.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::game::{GameAssets, clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::render_extras::{
    PostEffects, VatCrowd, activate_vat_crowds, draw_vat_crowds, post_parameter,
    set_post_parameter, step_vat_crowds,
};
use ackee_engine::scene::format::SceneFile;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(96, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

const SCENE: &str = r#"(
    environment: (post_effects: ["tint.post.ron"]),
    entities: [
        (
            name: Some("Camera"),
            transform: (translation: (0.0, 2.0, 8.0), look_at: Some((0.0, 1.0, 0.0))),
            camera: Some((clear_color: (0.2, 0.3, 0.4, 1.0))),
        ),
        (
            name: Some("Sun"),
            transform: (rotation: (-50.0, 20.0, 0.0)),
            directional_light: Some((intensity: 1.0)),
            lens_flare: Some((intensity: 0.5)),
        ),
        (
            name: Some("Crowd"),
            vat_crowd: Some((vat: "robots.vat.ron", grid: Some((columns: 3, rows: 2, spacing: 1.5, clip: "Walk")))),
        ),
    ],
)"#;

const TINT: &str = r#"(
    stage: BeforeTonemap,
    shader: "tint.wgsl",
    parameters: [("tint", (1.0, 1.0, 1.0, 1.0)), ("amount", 0.5)],
)"#;

const TINT_WGSL: &str = "fn effect(input: PostInput) -> vec4<f32> {
    return vec4<f32>(mix(input.color.rgb, input.color.rgb * params.values[0].rgb, params.values[1].x), input.color.a);
}";

fn assets() -> PathBuf {
    let dir = support::scratch("render_extras", "scene");
    let models = dir.join("models");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::copy(
        support::root().join("samples/ragdoll_playground_assets/models/robot.gltf"),
        models.join("robot.gltf"),
    )
    .unwrap();
    std::fs::copy(
        support::root().join("samples/ragdoll_playground_assets/robots.vat.ron"),
        dir.join("robots.vat.ron"),
    )
    .unwrap();
    std::fs::write(dir.join("tint.post.ron"), TINT).unwrap();
    std::fs::write(dir.join("tint.wgsl"), TINT_WGSL).unwrap();
    dir
}

fn load(world: &mut World, dir: &Path) {
    clear_scene(world);
    world.insert_resource(GameAssets {
        root: dir.to_owned(),
        scene: dir.join("scene.ron"),
        save_dir: dir.join("saves"),
    });
    let file = SceneFile::parse(SCENE, &dir.join("scene.ron")).expect("the scene parses");
    spawn_scene(world, &file, dir).expect("the scene spawns");
    ackee_engine::scene::hierarchy::propagate_transforms(world);
}

/// The playground's crowd of twelve robots plays in a headless run: they cheer on cue and the
/// dusk effect's strength is set, with no renderer to draw either; the report keeps the crowd.
#[test]
fn the_playground_crowd_cheers_without_a_renderer() {
    let assets = support::root().join("samples/ragdoll_playground_assets");
    let run = || {
        support::simulate(
            &support::rust_module("ragdoll_playground_rust"),
            &assets,
            ackee_engine::platform::InputRecording::load(&assets.join("replays/play.ron")).unwrap(),
            300,
            &support::scratch("render_extras", "playground"),
        )
    };
    let report = run();
    assert_eq!(
        report.globals["crowd_members"], 12.0,
        "{:?}",
        report.globals
    );
    assert_eq!(report.globals["dusk"], 60.0, "{:?}", report.globals);
    assert!(report.crowds.contains_key("Crowd"));
    assert!(
        report.to_json().contains("\"crowds\""),
        "the crowd is in the report"
    );
    assert_eq!(run().crowds, report.crowds, "the same members every run");
}

/// A crowd section loads its asset, baked from the model as the scene arrives, and places its
/// grid; its members play on by the step, the same for the same steps.
#[test]
fn a_crowd_bakes_and_plays_on_by_the_step() {
    let dir = assets();
    let mut world = World::new();
    load(&mut world, &dir);
    activate_vat_crowds(&mut world);
    let crowd = support::named(&world, "Crowd");
    let first = world.get::<VatCrowd>(crowd).expect("a crowd").clone();
    assert_eq!(first.members.len(), 6);
    assert_eq!(first.asset.clips.len(), 3);
    let walk = first.clip_index("Walk").unwrap();
    assert!(first.members.iter().all(|m| m.clip == walk));
    for _ in 0..30 {
        step_vat_crowds(&mut world);
    }
    let after = world.get::<VatCrowd>(crowd).unwrap();
    let played = after.members[0].time - first.members[0].time;
    assert!((played - 0.5).abs() < 1e-3, "{played}");
    // And a second world does the same to the bit.
    let mut again = World::new();
    load(&mut again, &dir);
    activate_vat_crowds(&mut again);
    for _ in 0..30 {
        step_vat_crowds(&mut again);
    }
    let crowd_again = support::named(&again, "Crowd");
    assert_eq!(
        again.get::<VatCrowd>(crowd_again).unwrap().hash(),
        after.hash()
    );
    // Gameplay's names reach the members.
    assert!(ackee_engine::render_extras::play(
        &mut world, crowd, 2, "Wave", 0.25, 2.0
    ));
    assert!(!ackee_engine::render_extras::play(
        &mut world, crowd, 2, "Dance", 0.0, 1.0
    ));
    assert!(!ackee_engine::render_extras::play(
        &mut world, crowd, 9, "Wave", 0.0, 1.0
    ));
    let member = world.get::<VatCrowd>(crowd).unwrap().members[2];
    assert_eq!((member.time, member.speed), (0.25, 2.0));
}

/// With a renderer the crowd is one instanced draw, the sun carries its flare, and the scene's
/// post effect is in the renderer with its parameters, set by name.
#[test]
fn crowds_flares_and_effects_reach_the_renderer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    load(&mut world, &dir);
    activate_vat_crowds(&mut world);
    draw_vat_crowds(&mut world);
    let sun = support::named(&world, "Sun");
    let flare = world
        .get::<ackee_engine::render::LensFlare>(sun)
        .expect("a flare");
    assert_eq!(flare.intensity, 0.5);
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    let effect = renderer.post_effect("tint").expect("the scene's effect");
    assert_eq!(effect.parameters, [[1.0; 4], [0.5, 0.0, 0.0, 0.0]]);
    renderer.render_world(&world).unwrap();
    let stats = renderer.stats();
    world.insert_resource(renderer);
    assert_eq!(stats.vat_draws, 1);
    assert_eq!(stats.vat_instances, 6);
    // A parameter by name, in the game's copy and the renderer's.
    assert!(set_post_parameter(
        &mut world,
        "tint",
        "amount",
        [1.0, 0.0, 0.0, 0.0]
    ));
    assert!(!set_post_parameter(&mut world, "tint", "colour", [1.0; 4]));
    assert!(!set_post_parameter(&mut world, "shade", "amount", [1.0; 4]));
    assert_eq!(
        post_parameter(&world, "tint", "amount"),
        Some([1.0, 0.0, 0.0, 0.0])
    );
    assert_eq!(
        world
            .resource::<Renderer>()
            .unwrap()
            .post_effect_parameter("tint", 1),
        Some([1.0, 0.0, 0.0, 0.0])
    );
    // A scene without effects takes the last scene's away.
    clear_scene(&mut world);
    ackee_engine::game::apply_environment(&mut world, Default::default());
    assert!(
        world
            .resource::<Renderer>()
            .unwrap()
            .post_effect("tint")
            .is_none()
    );
    assert!(world.resource::<PostEffects>().unwrap().effects.is_empty());
}

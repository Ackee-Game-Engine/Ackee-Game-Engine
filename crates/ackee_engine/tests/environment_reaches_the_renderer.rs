//! What a scene's `environment` says, the renderer is actually told.
//!
//! This exists because it was not true. Phase 19a gave the renderer a fog and a shadow
//! settings setter and called them from the render-volume blend, which is the right place --
//! and the scene load then *pre-seeded* the resource that blend compares against, with the
//! very settings it was about to produce. A scene with no volumes blends to exactly its own
//! `environment`, so the comparison said "already applied" on the first frame and every frame
//! after, and `set_fog` and `set_shadow_settings` were never called at all.
//!
//! Nothing caught it. The renderer's own fog tests pass, because they set the fog directly.
//! The volume tests pass, because they read the resource rather than the renderer. Parity
//! passes, because C++ and Rust lose the fog identically. It took rendering the villa for
//! `docs/perf.md` and noticing there was no `volumetric fog` pass in the profile.
//!
//! So: load a scene, run a frame the way the schedule does, and ask the renderer.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::Path;

use ackee_engine::game::{clear_scene, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// Loads a scene and runs the part of the frame that pushes settings to the renderer.
fn load(world: &mut World, environment: &str) {
    clear_scene(world);
    let text = format!(
        r#"(
    environment: ({environment}),
    entities: [
        (
            transform: (translation: (0.0, 1.0, 5.0), look_at: Some((0.0, 1.0, 0.0))),
            camera: Some((clear_color: (0.0, 0.0, 0.0, 1.0))),
        ),
    ],
)"#
    );
    let file = SceneFile::parse(&text, Path::new("environment.ron")).expect("the scene parses");
    spawn_scene(world, &file, Path::new(".")).expect("the scene spawns");
    ackee_engine::scene::hierarchy::propagate_transforms(world);
    ackee_engine::render_volumes::update_render_volumes(world);
}

#[test]
fn a_scenes_fog_reaches_the_renderer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);

    load(
        &mut world,
        "fog: (density: 0.045, height: 1.2, falloff: 0.22, albedo: (1.0, 0.94, 0.86), anisotropy: 0.55)",
    );
    let fog = world.resource::<Renderer>().expect("a renderer").fog();
    assert_eq!(fog.density, 0.045, "the scene's density, on the renderer");
    assert_eq!(fog.albedo, [1.0, 0.94, 0.86]);
    assert_eq!(fog.anisotropy, 0.55);

    // And a scene that says nothing has none, so the fog passes stay out of the frame.
    load(&mut world, "exposure: 1.0");
    let none = world.resource::<Renderer>().expect("a renderer").fog();
    assert_eq!(none.density, 0.0, "no fog section, no fog");
}

#[test]
fn a_scenes_shadow_settings_reach_the_renderer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);

    load(
        &mut world,
        "shadows: (distance: 90.0, cascades: 3, soft: true, contact: true)",
    );
    let shadows = world
        .resource::<Renderer>()
        .expect("a renderer")
        .shadow_settings();
    assert_eq!(shadows.distance, 90.0);
    assert_eq!(shadows.cascades, 3);
    assert!(shadows.soft && shadows.contact, "both were asked for");

    // The defaults are what a scene that says nothing gets, which is what keeps every scene
    // written before Phase 19 rendering as it did.
    load(&mut world, "exposure: 1.0");
    let plain = world
        .resource::<Renderer>()
        .expect("a renderer")
        .shadow_settings();
    assert!(
        !plain.soft && !plain.contact,
        "soft and contact shadows ship off",
    );
}

#[test]
fn a_scenes_toon_shading_and_outlines_reach_the_renderer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);

    load(
        &mut world,
        "toon: Some((bands: 4, shadow_floor: 0.4, rim: 0.5)),          outline: Some((thickness: 2.5, color: (0.1, 0.05, 0.02), fade_end: 90.0))",
    );
    let renderer = world.resource::<Renderer>().expect("a renderer");
    let toon = renderer
        .toon()
        .expect("the scene's toon shading, on the renderer");
    assert_eq!(toon.bands, 4);
    assert_eq!(toon.shadow_floor, 0.4);
    assert_eq!(toon.rim, 0.5);
    assert_eq!(
        toon.shadow_tint,
        [0.55, 0.6, 0.8],
        "the rest are the defaults"
    );
    let outline = renderer
        .outline()
        .expect("the scene's outlines, on the renderer");
    assert_eq!(outline.thickness, 2.5);
    assert_eq!(outline.color, [0.1, 0.05, 0.02]);
    assert_eq!(outline.fade_end, 90.0);

    // The player's switch has the last word, and turning it back on gives back the scene's.
    world.insert_resource(ackee_engine::scene::GraphicsOverrides(
        [("toon".to_owned(), 0.0), ("outline".to_owned(), 0.0)].into(),
    ));
    ackee_engine::render_volumes::update_render_volumes(&mut world);
    let renderer = world.resource::<Renderer>().expect("a renderer");
    assert!(renderer.toon().is_none() && renderer.outline().is_none());
    world.insert_resource(ackee_engine::scene::GraphicsOverrides(
        [("toon".to_owned(), 1.0), ("outline".to_owned(), 1.0)].into(),
    ));
    ackee_engine::render_volumes::update_render_volumes(&mut world);
    let renderer = world.resource::<Renderer>().expect("a renderer");
    assert_eq!(
        renderer.toon().map(|t| t.bands),
        Some(4),
        "the scene's, not the defaults"
    );
    assert_eq!(renderer.outline().map(|o| o.thickness), Some(2.5));
    world.remove_resource::<ackee_engine::scene::GraphicsOverrides>();

    // And a scene that says nothing has neither: the physical shading, and no outline pass.
    load(&mut world, "exposure: 1.0");
    let plain = world.resource::<Renderer>().expect("a renderer");
    assert!(plain.toon().is_none(), "no toon section, no toon shading");
    assert!(plain.outline().is_none(), "no outline section, no outlines");
}

/// The weather's `fog_density` is added over the scene's fog on its way to the renderer, which
/// is what the weather chapter promises and what a fog wave raising it relies on. Without a
/// `fog` section the rest of the fog is the section's defaults; with one, it is the section's.
#[test]
fn the_weathers_fog_density_is_added_to_the_scenes_on_the_renderer() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);

    load(&mut world, "weather: Some((fog_density: 0.03))");
    let fog = world.resource::<Renderer>().expect("a renderer").fog();
    assert_eq!(fog.density, 0.03, "no fog section: the weather's alone");
    let defaults = ackee_engine::scene::format::FogDesc::default();
    assert_eq!(fog.height, defaults.height, "and the section's defaults");
    assert_eq!(fog.falloff, defaults.falloff);
    assert_eq!(fog.albedo, defaults.albedo);
    assert_eq!(fog.anisotropy, defaults.anisotropy);

    load(
        &mut world,
        "fog: (density: 0.045, height: 1.2, falloff: 0.22, albedo: (1.0, 0.94, 0.86), anisotropy: 0.55),          weather: Some((fog_density: 0.03))",
    );
    let fog = world.resource::<Renderer>().expect("a renderer").fog();
    assert_eq!(fog.density, 0.045 + 0.03, "the two, summed");
    assert_eq!(fog.height, 1.2, "in the scene's fog's shape");
    assert_eq!(fog.albedo, [1.0, 0.94, 0.86]);

    // And a weather with no fog of its own leaves the scene's exactly as it was.
    load(
        &mut world,
        "fog: (density: 0.045, height: 1.2, falloff: 0.22, albedo: (1.0, 0.94, 0.86), anisotropy: 0.55),          weather: Some(())",
    );
    let fog = world.resource::<Renderer>().expect("a renderer").fog();
    assert_eq!(fog.density.to_bits(), 0.045f32.to_bits());
}

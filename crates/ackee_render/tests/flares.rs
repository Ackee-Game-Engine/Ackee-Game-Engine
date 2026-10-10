//! Lens flares (Phase 63a): a sun in sight flares, a hidden one draws nothing, and a scene
//! without flares is the frame it was.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, LensFlare, MaterialDesc, MeshRenderer, PostSettings,
    RenderError, Renderer, Tier,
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

fn tiers(renderer: &Renderer) -> &'static [Tier] {
    if renderer.info().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    }
}

/// Towards the sun: up and to the right of the view's centre.
const TOWARDS_SUN: Vec3 = Vec3::new(0.25, 0.15, -1.0);

struct Setup {
    flare: bool,
    /// A wall in front of the sun.
    wall: bool,
}

fn render(renderer: &mut Renderer, setup: Setup) -> ImageData {
    let wall_mesh = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.3, 0.3, 0.3, 1.0],
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera {
            clear_color: [0.05, 0.1, 0.2, 1.0],
            ..Default::default()
        },
    ));
    let sun = world.spawn_bundle((
        Transform::default().looking_to(-TOWARDS_SUN, Vec3::Y),
        DirectionalLight::default(),
    ));
    if setup.flare {
        world.insert(sun, LensFlare::default()).unwrap();
    }
    if setup.wall {
        // Two metres square, five metres off, where the sun is.
        let at = TOWARDS_SUN.normalize() * 5.0;
        let mut transform = Transform::from_translation(at);
        transform.scale = Vec3::new(2.0, 2.0, 0.2);
        world.spawn_bundle((
            transform,
            MeshRenderer {
                mesh: wall_mesh,
                material,
            },
        ));
    }
    renderer.render_world(&world).unwrap();
    renderer.read_pixels().unwrap()
}

/// A frame from a renderer of its own, so a temporal filter's history and jitter start the
/// same way for every frame compared.
fn fresh(tier: Tier, anti_aliasing: AntiAliasing, setup: Setup) -> ImageData {
    let mut renderer = headless_renderer().expect("an adapter, as the first renderer had");
    renderer.set_tier(tier).unwrap();
    renderer.set_post_settings(PostSettings {
        anti_aliasing,
        ..Default::default()
    });
    render(&mut renderer, setup)
}

#[test]
fn an_occluded_sun_draws_no_flare_and_a_scene_without_flares_is_unchanged() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    for &tier in tiers(&renderer) {
        // Without the pre-pass the taps read the depth target; with the temporal filter on the
        // Full tier, the depth pyramid.
        let modes: &[AntiAliasing] = match tier {
            Tier::Full => &[AntiAliasing::None, AntiAliasing::Taa],
            _ => &[AntiAliasing::None],
        };
        for &anti_aliasing in modes {
            let name = format!("{tier:?}_{anti_aliasing:?}");
            let frame = |flare, wall| fresh(tier, anti_aliasing, Setup { flare, wall });
            // Hidden behind the wall: exactly the frame with no flare at all.
            let plain = frame(false, true);
            let hidden = frame(true, true);
            save(&hidden, &format!("flare_hidden_{name}.png"));
            assert!(
                plain.rgba8 == hidden.rgba8,
                "{name}: a hidden sun's flare changed the frame"
            );
            // In sight, it flares.
            let open = frame(false, false);
            let flaring = frame(true, false);
            save(&flaring, &format!("flare_{name}.png"));
            let brighter = open
                .rgba8
                .chunks(4)
                .zip(flaring.rgba8.chunks(4))
                .filter(|(a, b)| {
                    b[..3]
                        .iter()
                        .zip(&a[..3])
                        .any(|(y, x)| *y > x.saturating_add(4))
                })
                .count();
            assert!(brighter > 100, "{name}: the flare lights {brighter} pixels");
            // And its ghosts cross the centre: the lower left quarter, away from the sun,
            // has some of them.
            let lower_left = (HEIGHT / 2..HEIGHT)
                .flat_map(|y| (0..WIDTH / 2).map(move |x| ((y * WIDTH + x) * 4) as usize))
                .filter(|&i| flaring.rgba8[i..i + 3] != open.rgba8[i..i + 3])
                .count();
            assert!(
                lower_left > 10,
                "{name}: ghosts past the centre ({lower_left})"
            );
        }
    }
}

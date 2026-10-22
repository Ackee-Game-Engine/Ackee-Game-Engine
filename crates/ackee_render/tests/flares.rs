//! Lens flares (Phase 63a): a sun in sight flares, a hidden one draws nothing, a scene without
//! flares is the frame it was, the occlusion is read from the depth pyramid once a frame has
//! built one, and a sun behind the cloud deck fades with it.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::atmosphere::AtmosphereSettings;
use ackee_render::{
    AntiAliasing, Camera, CloudsFrame, DirectionalLight, LensFlare, MaterialDesc, MeshRenderer,
    PostSettings, RenderError, RenderStats, Renderer, Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
/// Frames each picture is the last of: enough for the depth pyramid to be built and read, and
/// for a temporal filter's history to settle the same way for every picture compared.
const FRAMES: u32 = 6;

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

#[derive(Clone, Copy)]
struct Setup {
    flare: bool,
    /// A wall in front of the sun.
    wall: bool,
    /// The cloud deck's coverage, or no clouds.
    clouds: Option<f32>,
}

fn world_of(renderer: &mut Renderer, setup: Setup) -> World {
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
        DirectionalLight {
            sun: setup.clouds.is_some(),
            ..Default::default()
        },
    ));
    if setup.flare {
        world.insert(sun, LensFlare::default()).unwrap();
    }
    // Ground below the sun, so the Full tier's GPU-driven path has something to draw and builds
    // its depth pyramid whether or not the wall is there.
    let ground = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    world.spawn_bundle((
        Transform::from_xyz(0.0, -1.5, -20.0),
        MeshRenderer {
            mesh: ground,
            material,
        },
    ));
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
    world
}

/// The last of [`FRAMES`] frames of `setup` from a renderer of its own, so a temporal filter's
/// history and jitter go the same way for every picture compared, and what the renderer said
/// about that frame.
fn frames(tier: Tier, anti_aliasing: AntiAliasing, setup: Setup) -> (ImageData, RenderStats) {
    let mut renderer = headless_renderer().expect("an adapter, as the first renderer had");
    renderer.set_tier(tier).unwrap();
    renderer.set_post_settings(PostSettings {
        anti_aliasing,
        ..Default::default()
    });
    // A cloud deck hangs in the procedural sky.
    if setup.clouds.is_some() {
        renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    }
    renderer.set_clouds(setup.clouds.map(|coverage| CloudsFrame {
        coverage,
        seed: 0xf1a2e,
        tick: 600,
        ..Default::default()
    }));
    let world = world_of(&mut renderer, setup);
    for _ in 0..FRAMES {
        renderer.render_world(&world).unwrap();
    }
    (renderer.read_pixels().unwrap(), renderer.stats())
}

/// The pixels a flare brightens over the same frame without it, and by how much in all.
fn brightened(open: &ImageData, flaring: &ImageData) -> (usize, u64) {
    let mut pixels = 0;
    let mut total = 0u64;
    for (a, b) in open.rgba8.chunks(4).zip(flaring.rgba8.chunks(4)) {
        let gain: u64 = b[..3]
            .iter()
            .zip(&a[..3])
            .map(|(y, x)| u64::from(y.saturating_sub(*x)))
            .sum();
        if b[..3]
            .iter()
            .zip(&a[..3])
            .any(|(y, x)| *y > x.saturating_add(4))
        {
            pixels += 1;
        }
        total += gain;
    }
    (pixels, total)
}

#[test]
fn an_occluded_sun_draws_no_flare_and_a_scene_without_flares_is_unchanged() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    for &tier in tiers(&renderer) {
        // Without the pre-pass the taps read the depth target; with the temporal filter on the
        // Full tier, the depth pyramid, from the second frame on.
        let modes: &[AntiAliasing] = match tier {
            Tier::Full => &[AntiAliasing::None, AntiAliasing::Taa],
            _ => &[AntiAliasing::None],
        };
        for &anti_aliasing in modes {
            let name = format!("{tier:?}_{anti_aliasing:?}");
            let frame = |flare, wall| {
                frames(
                    tier,
                    anti_aliasing,
                    Setup {
                        flare,
                        wall,
                        clouds: None,
                    },
                )
            };
            // Hidden behind the wall: exactly the frame with no flare at all.
            let (plain, _) = frame(false, true);
            let (hidden, stats) = frame(true, true);
            save(&hidden, &format!("flare_hidden_{name}.png"));
            assert!(
                plain.rgba8 == hidden.rgba8,
                "{name}: a hidden sun's flare changed the frame"
            );
            // The pyramid is read where the Full tier builds one: with the pre-pass the
            // temporal filter turns on, from the second frame.
            let pyramid = tier == Tier::Full && anti_aliasing == AntiAliasing::Taa;
            assert_eq!(stats.flares_from_pyramid, pyramid, "{name}: {stats:?}");
            // In sight, it flares.
            let (open, _) = frame(false, false);
            let (flaring, stats) = frame(true, false);
            assert_eq!(stats.flares_from_pyramid, pyramid, "{name}");
            save(&flaring, &format!("flare_{name}.png"));
            let (brighter, _) = brightened(&open, &flaring);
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

/// A sun's flare fades as the cloud deck thickens in front of it, from the same clouds the
/// shading reads: a thin deck leaves more of it than an overcast sky, which leaves little. On
/// both tiers, which both draw the deck in the procedural sky.
#[test]
fn a_sun_flare_fades_through_the_clouds() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    for &tier in tiers(&renderer) {
        let flare_through = |clouds: f32| {
            let setup = |flare| Setup {
                flare,
                wall: false,
                clouds: Some(clouds),
            };
            let (open, _) = frames(tier, AntiAliasing::None, setup(false));
            let (flaring, _) = frames(tier, AntiAliasing::None, setup(true));
            save(&flaring, &format!("flare_clouds_{tier:?}_{clouds}.png"));
            brightened(&open, &flaring).1
        };
        let clear = flare_through(0.0);
        let thin = flare_through(0.3);
        let overcast = flare_through(1.0);
        assert!(clear > 1000, "{tier:?}: a clear sky's sun flares: {clear}");
        assert!(
            overcast * 4 < clear,
            "{tier:?}: an overcast sky dims the flare: {overcast} against {clear}"
        );
        assert!(
            thin >= overcast && thin <= clear,
            "{tier:?}: a thin deck dims it less: {thin} between {overcast} and {clear}"
        );
    }
}

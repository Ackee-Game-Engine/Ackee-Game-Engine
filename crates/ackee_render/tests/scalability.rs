//! The scalability settings (ADR 0071): what a graphics preset turns down, each one checked
//! for doing what it says and the defaults for doing nothing at all.
//!
//! On both tiers where the setting means something on both. Skips (passes with a message) when
//! no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set; `WGPU_BACKEND=dx12` runs it
//! on Direct3D 12.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::fog::FogSettings;
use ackee_render::foliage::{FoliageDesc, FoliageInstanceDesc, FoliageLayerDesc, FoliageLodDesc};
use ackee_render::{
    Camera, ColorSpace, DirectionalLight, Exposure, FoliageRenderer, LodLevel, MaterialDesc,
    MaterialTemplate, MeshLods, MeshRenderer, PointLight, PostSettings, RenderError, Renderer,
    Scalability, SpotLight, TextureOptions, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 96;
const TIERS: [Tier; 2] = [Tier::Full, Tier::Downlevel];

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier
                && let Err(message) = renderer.set_tier(tier)
            {
                eprintln!("skipping {tier:?}: {message}");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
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

fn camera(world: &mut World, at: Vec3, target: Vec3) {
    world.spawn_bundle((
        Transform::from_translation(at).looking_at(target, Vec3::Y),
        Camera {
            near: 0.05,
            far: 500.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
}

fn light(world: &mut World) {
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.8, -0.5), Vec3::Y),
        DirectionalLight {
            intensity: 1.0,
            shadows: true,
            ..Default::default()
        },
    ));
}

fn flat(renderer: &mut Renderer, colour: [f32; 3]) -> ackee_core::Handle<ackee_render::Material> {
    renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [colour[0], colour[1], colour[2], 1.0],
        ..Default::default()
    })
}

fn count(image: &ImageData, test: impl Fn([u8; 4]) -> bool) -> usize {
    image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| test(**p))
        .count()
}

/// A scene with something of everything the settings touch: a model with two levels, a
/// foliage layer, a few lamps, a sun with shadows.
fn everything(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    camera(&mut world, Vec3::new(0.0, 4.0, 12.0), Vec3::ZERO);
    light(&mut world);
    let fine = renderer.upload_mesh(&MeshData::sphere(1.0, 32, 16));
    let coarse = renderer.upload_mesh(&MeshData::sphere(1.0, 6, 4));
    // Pure colours: 0.1 is 89 once it is sRGB.
    let red = flat(renderer, [1.0, 0.0, 0.0]);
    let blue = flat(renderer, [0.0, 0.0, 1.0]);
    let floor = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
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
            mesh: fine,
            material: red,
        },
        MeshLods {
            levels: vec![
                LodLevel {
                    mesh: fine,
                    material: None,
                    screen_size: 0.3,
                },
                LodLevel {
                    mesh: coarse,
                    material: Some(blue),
                    screen_size: 0.0,
                },
            ],
            fade_band: 0.0,
            level_parts: Vec::new(),
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(0.4));
    let green = flat(renderer, [0.0, 1.0, 0.0]);
    let foliage = renderer.create_foliage(&FoliageDesc {
        layers: vec![FoliageLayerDesc {
            lods: vec![FoliageLodDesc {
                mesh: cube,
                material: green,
                distance: 40.0,
            }],
            cull_distance: 40.0,
            shadows: true,
            wind_strength: 0.0,
            wind_frequency: 1.0,
            impostor: None,
            virtual_geometry: None,
        }],
    });
    let tufts: Vec<FoliageInstanceDesc> = (0..400)
        .map(|i| FoliageInstanceDesc {
            position: Vec3::new((i % 20) as f32 * 1.5 - 15.0, 0.0, -((i / 20) as f32) * 2.0),
            rotation: Quat::IDENTITY,
            scale: 1.0,
        })
        .collect();
    assert!(renderer.set_foliage_patch(foliage, 1, 0, &tufts));
    world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
    for i in 0..6 {
        world.spawn_bundle((
            Transform::from_xyz(-5.0 + 2.0 * i as f32, 1.5, 2.0),
            PointLight {
                color: [1.0, 0.8, 0.5],
                intensity: 20_000.0,
                range: 6.0,
                ..Default::default()
            },
        ));
    }
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The defaults are what the renderer did before it had the settings: a frame drawn at Low
/// and then back at the defaults is the first frame again, byte for byte.
#[test]
fn the_defaults_change_nothing_and_coming_back_to_them_is_exact() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        assert_eq!(renderer.scalability(), Scalability::default());
        let world = everything(&mut renderer);
        let before = render(&mut renderer, &world);
        renderer.set_scalability(Scalability {
            lod_bias: 0.5,
            foliage_density: 0.4,
            foliage_distance: 0.55,
            shadow_resolution: 1024,
            shadow_distance: 30.0,
            shadow_cascades: 2,
            light_budget: 2,
            fog_beams: 1,
            ..Default::default()
        });
        let low = render(&mut renderer, &world);
        assert!(low.rgba8 != before.rgba8, "{tier:?}: Low draws less");
        renderer.set_scalability(Scalability::default());
        let after = render(&mut renderer, &world);
        assert!(
            after.rgba8 == before.rgba8,
            "{tier:?}: back at the defaults, the frame is the first one again"
        );
    }
}

/// `lod_bias` multiplies the switch distances: above 1 the fine level holds further out.
#[test]
fn the_lod_bias_moves_the_switch() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let world = everything(&mut renderer);
        let reds = |image: &ImageData| count(image, |p| p[0] > 150 && p[1] < 60 && p[2] < 60);
        let blues = |image: &ImageData| count(image, |p| p[2] > 150 && p[0] < 60 && p[1] < 60);
        // Twelve metres off, the ball is under the 0.3 threshold: the coarse, blue level.
        let plain = render(&mut renderer, &world);
        assert!(
            blues(&plain) > 0 && reds(&plain) == 0,
            "{tier:?}: coarse by default"
        );
        renderer.set_scalability(Scalability {
            lod_bias: 3.0,
            ..Default::default()
        });
        let biased = render(&mut renderer, &world);
        assert!(
            reds(&biased) > 0 && blues(&biased) == 0,
            "{tier:?}: three times the switch distance keeps the fine level"
        );
    }
}

/// `foliage_density` keeps its share of a layer's instances, and `foliage_distance` pulls the
/// layer's reach in.
#[test]
fn foliage_density_and_distance_thin_the_layer() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let world = everything(&mut renderer);
        render(&mut renderer, &world);
        let all = renderer.stats().foliage_candidates;
        assert!(all > 100, "{tier:?}: the meadow is in view ({all})");
        renderer.set_scalability(Scalability {
            foliage_density: 0.4,
            ..Default::default()
        });
        render(&mut renderer, &world);
        let thinned = renderer.stats().foliage_candidates;
        let share = f64::from(thinned) / f64::from(all);
        assert!(
            (0.3..0.5).contains(&share),
            "{tier:?}: 0.4 of the meadow: {thinned} of {all}"
        );
        // The reach is tested instance by instance (on the GPU on the Full tier), so it is
        // counted in the frame: the meadow's green.
        let green = |image: &ImageData| count(image, |p| p[1] > 150 && p[0] < 60 && p[2] < 60);
        renderer.set_scalability(Scalability::default());
        let whole = green(&render(&mut renderer, &world));
        // Half the 40 m reach: the camera is 12 m from the meadow's near edge.
        renderer.set_scalability(Scalability {
            foliage_distance: 0.5,
            ..Default::default()
        });
        let near = green(&render(&mut renderer, &world));
        assert!(
            near * 10 < whole * 9 && near > 0,
            "{tier:?}: a shorter reach draws less of the meadow: {near} of {whole} pixels"
        );
    }
}

/// `light_budget` lists the nearest lights a view has, and never more than the tier's.
#[test]
fn the_light_budget_lists_the_nearest() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let world = everything(&mut renderer);
        render(&mut renderer, &world);
        assert_eq!(renderer.stats().local_lights, 6, "{tier:?}: every lamp");
        renderer.set_scalability(Scalability {
            light_budget: 2,
            ..Default::default()
        });
        render(&mut renderer, &world);
        assert_eq!(renderer.stats().local_lights, 2, "{tier:?}: two lamps");
        assert_eq!(renderer.light_budget(), 2);
    }
}

/// `light_fade` leaves out the lamps that are small on the screen, fading them on the way, and
/// leaves the near ones and the default picture alone.
#[test]
fn the_light_fade_leaves_out_the_small_ones() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = World::new();
        camera(
            &mut world,
            Vec3::new(0.0, 3.0, 0.0),
            Vec3::new(0.0, 0.0, -20.0),
        );
        // Reaches of 4 m at 10, 100 and 400 m: some 0.7, 0.07 and 0.017 of half the view.
        for z in [-10.0, -100.0, -400.0] {
            world.spawn_bundle((
                Transform::from_xyz(0.0, 2.0, z),
                PointLight {
                    intensity: 1000.0,
                    range: 4.0,
                    ..Default::default()
                },
            ));
        }
        let mut lights = |light_fade| {
            renderer.set_scalability(Scalability {
                light_fade,
                ..Default::default()
            });
            render(&mut renderer, &world);
            renderer.stats().local_lights
        };
        let whole = lights(0.0);
        assert_eq!(
            lights(0.03),
            whole.min(2),
            "{tier:?}: the farthest is left out"
        );
        assert_eq!(lights(0.3), 1, "{tier:?}: only the near one is left");
        assert_eq!(lights(0.0), whole, "{tier:?}: and they come back");
    }
    let setting = Scalability {
        light_fade: 0.1,
        ..Default::default()
    };
    assert_eq!(setting.light_share(0.1), 0.0);
    assert!((setting.light_share(0.125) - 0.5).abs() < 1e-5);
    assert_eq!(setting.light_share(0.2), 1.0);
}

/// `fog_beams` gives the most spot lights a shaft (the Full tier's fog draws shafts).
#[test]
fn fog_beams_caps_the_shafts() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = World::new();
    camera(
        &mut world,
        Vec3::new(0.0, 2.0, 15.0),
        Vec3::new(0.0, 2.0, 0.0),
    );
    for i in 0..3 {
        world.spawn_bundle((
            Transform::from_xyz(-6.0 + 6.0 * i as f32, 6.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
            SpotLight {
                intensity: 50_000.0,
                range: 12.0,
                ..Default::default()
            },
        ));
    }
    renderer.set_fog(FogSettings {
        density: 0.05,
        falloff: 0.0,
        ..Default::default()
    });
    render(&mut renderer, &world);
    assert_eq!(renderer.fog_beams(), 3, "every lamp in fog has its shaft");
    renderer.set_scalability(Scalability {
        fog_beams: 1,
        ..Default::default()
    });
    render(&mut renderer, &world);
    assert_eq!(renderer.fog_beams(), 1, "one shaft");
}

/// `texture_quality` caps the size a material texture is uploaded at; a sprite's is left.
#[test]
fn texture_quality_caps_material_textures() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let image = ImageData {
        width: 2048,
        height: 1024,
        rgba8: vec![128; 2048 * 1024 * 4],
    };
    let material = TextureOptions {
        color_space: ColorSpace::Srgb,
        mipmaps: true,
    };
    let full = renderer.upload_texture_with(&image, material);
    assert_eq!(renderer.texture_size(full), Some((2048, 1024)));
    for (quality, expected) in [(1, (2048, 1024)), (2, (1024, 512)), (3, (512, 256))] {
        renderer.set_scalability(Scalability {
            texture_quality: quality,
            ..Default::default()
        });
        let capped = renderer.upload_texture_with(&image, material);
        assert_eq!(
            renderer.texture_size(capped),
            Some(expected),
            "texture_quality {quality}"
        );
    }
    // A cooked texture drops its top levels to fit.
    let cooked = ackee_asset::CookedTexture {
        width: 1024,
        height: 1024,
        encoding: ackee_asset::TextureEncoding::Rgba8,
        levels: (0..11)
            .map(|level| vec![200; ((1024 >> level) * (1024 >> level) * 4) as usize])
            .collect(),
    };
    let handle = renderer.upload_cooked_texture(&cooked, ColorSpace::Srgb);
    assert_eq!(renderer.texture_size(handle), Some((512, 512)));
    // A sprite is not a material texture.
    let sprite = renderer.upload_texture(&image);
    assert_eq!(renderer.texture_size(sprite), Some((2048, 1024)));
}

//! The wind field: one wind for the frame, which grass leans into, banners wave in and
//! particles drift downwind on.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, FoliageDesc, FoliageInstanceDesc, FoliageLayerDesc, FoliageLodDesc,
    FoliageRenderer, GpuFoliage, MaterialDesc, MeshRenderer, ParticleEmitter, PostSettings,
    RenderError, Renderer, Tier, WindFrame,
};
use ackee_scene::Transform;
use ackee_scene::format::ParticlesDesc;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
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

/// Where the bright pixels are across the image, in columns, and how many there were.
///
/// The camera looks down -Z with +Y up in every scene here, so a column is world X: something
/// that leans downwind along +X leans toward a larger mean.
fn centroid_x(image: &ImageData, lit: impl Fn([u8; 4]) -> bool) -> (f32, usize) {
    let mut sum = 0.0;
    let mut count = 0usize;
    for (i, pixel) in image.rgba8.as_chunks::<4>().0.iter().enumerate() {
        if lit(*pixel) {
            sum += (i as u32 % image.width) as f32;
            count += 1;
        }
    }
    (sum / count.max(1) as f32, count)
}

fn green(pixel: [u8; 4]) -> bool {
    pixel[1] > 60 && pixel[1] > pixel[0] + 15
}

fn bright(pixel: [u8; 4]) -> bool {
    pixel[0] > 40
}

/// A wind of the default strength blowing along `direction`, sampled a quarter of a sway in
/// (so the sine is at its peak rather than crossing zero).
fn wind_along(direction: Vec3, seconds: f32) -> WindFrame {
    WindFrame {
        direction,
        seconds,
        ..Default::default()
    }
}

/// A camera looking along -Z at `target`, a dim sun, and nothing else.
fn scene(target: Vec3, distance: f32) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(target.x, target.y, target.z + distance).looking_at(target, Vec3::Y),
        Camera {
            far: 500.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.0, -0.3, -1.0), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    world
}

/// One grass post, 4 m tall, on a layer that sways half a meter per meter of height.
fn grass(renderer: &mut Renderer) -> Handle<GpuFoliage> {
    let mut data = MeshData::cube(1.0);
    for position in &mut data.positions {
        *position = [
            position[0] * 0.3,
            (position[1] + 0.5) * 4.0,
            position[2] * 0.3,
        ];
    }
    let post = renderer.upload_mesh(&data);
    let leaf = renderer.create_material(MaterialDesc {
        base_color: [0.2, 0.8, 0.2, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    renderer.create_foliage(&FoliageDesc {
        ground: None,
        layers: vec![FoliageLayerDesc {
            lods: vec![FoliageLodDesc {
                mesh: post,
                material: leaf,
                distance: 100.0,
            }],
            cull_distance: 100.0,
            shadows: false,
            wind_strength: 0.5,
            wind_frequency: 1.0,
            impostor: None,
            virtual_geometry: None,
            leaf: Default::default(),
        }],
    })
}

/// Grass leans the way the wind blows: the same blade at the same moment stands to one side of
/// where it stands in the opposite wind, and halfway between the two when the air is still.
///
/// Both tiers, because the sway is in the shared foliage vertex path and the tiers differ in
/// how the instances get there, not in how they bend.
#[test]
fn grass_sways_along_the_wind() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let foliage = grass(&mut renderer);
    // One blade at the origin, whose sway phase is therefore zero: a quarter of a period in,
    // the sine is at one and the lean is the whole amplitude.
    renderer.set_foliage_patch(
        foliage,
        0,
        0,
        &[FoliageInstanceDesc {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
    );
    let mut world = scene(Vec3::new(0.0, 2.0, 0.0), 9.0);
    world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));

    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut lean = |wind: WindFrame, name: &str| {
            renderer.set_wind(wind);
            renderer.set_foliage_wind(foliage, wind.seconds);
            renderer.render_world(&world).unwrap();
            let image = renderer.read_pixels().unwrap();
            save(&image, &format!("wind_grass_{name}_{tier:?}.png"));
            let (x, count) = centroid_x(&image, green);
            assert!(count > 200, "{count} blade pixels ({name}, {tier:?})");
            x
        };
        let downwind = lean(wind_along(Vec3::X, 0.25), "east");
        let upwind = lean(wind_along(Vec3::NEG_X, 0.25), "west");
        let still = lean(
            WindFrame {
                speed: 0.0,
                ..wind_along(Vec3::X, 0.25)
            },
            "still",
        );
        assert!(
            downwind > still + 2.0 && still > upwind + 2.0,
            "the blade should lean east of upright and west of it in the opposite wind, \
             but the columns are {downwind:.1} / {still:.1} / {upwind:.1} on {tier:?}"
        );
        // Symmetric about the upright blade: the same lean, the other way.
        let offset = (downwind - still) - (still - upwind);
        assert!(
            offset.abs() < 2.0,
            "the two leans differ by {offset:.2} columns on {tier:?}"
        );
    }
}

/// A `wind: 1.0` emitter drifts downwind by the wind's speed times each particle's age, to the
/// last decimal the closed form has: the wind is a constant velocity term and nothing about
/// gravity or drag bends it.
#[test]
fn a_wind_emitter_drifts_downwind_by_speed_times_age() {
    let desc = ParticlesDesc {
        rate: 0.0,
        burst: 8,
        max_particles: 8,
        lifetime: [4.0, 4.0],
        // Born still, so every meter a particle has moved is a meter the wind moved it.
        speed: [0.0, 0.0],
        spread_degrees: 0.0,
        area: [0.0; 3],
        gravity: [0.0, -2.0, 0.0],
        drag: 0.7,
        wind: 1.0,
        ..Default::default()
    };
    let at = Transform::from_xyz(1.0, 2.0, -3.0);
    let speed = 5.0;

    let mut still = ParticleEmitter::new(desc.clone(), None, 7);
    still.update(0.0, &at);
    let mut blown = ParticleEmitter::new(desc.clone(), None, 7);
    blown.set_wind(Vec3::new(speed, 0.0, 0.0));
    blown.update(0.0, &at);
    // Half the wind, and so half the drift: `wind` is how much of it a particle follows.
    let mut half = ParticleEmitter::new(
        ParticlesDesc {
            wind: 0.5,
            ..desc.clone()
        },
        None,
        7,
    );
    half.set_wind(Vec3::new(speed, 0.0, 0.0));
    half.update(0.0, &at);

    for age in [0.0f32, 0.5, 1.0, 2.5] {
        for ((calm, windy), partly) in still
            .particles
            .iter()
            .zip(&blown.particles)
            .zip(&half.particles)
        {
            let aged = |emitter: &ParticleEmitter, p: &ackee_render::Particle| {
                emitter.position_of(&ackee_render::Particle { age, ..*p })
            };
            let drift = aged(&blown, windy) - aged(&still, calm);
            let expected = Vec3::new(speed * age, 0.0, 0.0);
            assert!(
                (drift - expected).length() < 1e-3,
                "{age} s downwind is {drift:?}, not {expected:?}"
            );
            let gentle = aged(&half, partly) - aged(&still, calm);
            assert!(
                (gentle - expected * 0.5).length() < 1e-3,
                "half the wind moved it {gentle:?}, not half of {expected:?}"
            );
        }
    }

    // A particle already in the air keeps the wind it was born in: the gust that arrives after
    // it left does not overtake it.
    let before = blown.position_of(&blown.particles[0]);
    blown.set_wind(Vec3::new(-100.0, 0.0, 0.0));
    assert_eq!(before, blown.position_of(&blown.particles[0]));

    // And the same on the GPU, which computes the drift in the compute pass rather than here:
    // the smoke is downwind of where the still air left it, on every tier.
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let smoke = |emitter_wind: Vec3| {
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                // Born still at one point, so the whole burst is one bright blob and where it
                // sits is where the wind has carried it.
                size: [2.0, 2.0],
                color_start: [1.0, 1.0, 1.0, 1.0],
                color_end: [1.0, 1.0, 1.0, 1.0],
                ..desc.clone()
            },
            None,
            7,
        );
        emitter.set_wind(emitter_wind);
        emitter.update(0.0, &Transform::default());
        // Aged after the burst, so every particle is the same half second old and none was
        // emitted into a different wind.
        for _ in 0..30 {
            emitter.update(1.0 / 60.0, &Transform::default());
        }
        let mut world = scene(Vec3::new(0.0, 0.0, 0.0), 10.0);
        world.spawn_bundle((Transform::default(), emitter));
        world
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut column = |wind: Vec3, name: &str| {
            let world = smoke(wind);
            renderer.render_world(&world).unwrap();
            let image = renderer.read_pixels().unwrap();
            save(&image, &format!("wind_particles_{name}_{tier:?}.png"));
            let (x, count) = centroid_x(&image, bright);
            assert!(count > 50, "{count} smoke pixels ({name}, {tier:?})");
            x
        };
        let calm = column(Vec3::ZERO, "calm");
        let east = column(Vec3::new(speed, 0.0, 0.0), "east");
        let west = column(Vec3::new(-speed, 0.0, 0.0), "west");
        assert!(
            east > calm + 5.0 && calm > west + 5.0,
            "the smoke should have blown downwind, but the columns are \
             {east:.1} / {calm:.1} / {west:.1} on {tier:?}"
        );
    }
}

/// A `sway` material's vertices move with the wind, above the object's origin and further the
/// higher they are; a material without the flag beside it does not move at all.
#[test]
fn a_swaying_quad_moves_with_the_wind_and_a_plain_one_does_not() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A banner standing on its own origin: 2 m wide, 4 m tall, a hand's breadth thick.
    let mut data = MeshData::cube(1.0);
    for position in &mut data.positions {
        *position = [
            position[0] * 2.0,
            (position[1] + 0.5) * 4.0,
            position[2] * 0.05,
        ];
    }
    let banner = renderer.upload_mesh(&data);
    let cloth = |renderer: &mut Renderer, sway: bool| {
        renderer.create_material(MaterialDesc {
            // Emissive, so the reading is the silhouette and not the shading.
            base_color: [0.0, 0.0, 0.0, 1.0],
            emissive: [1.0, 0.2, 0.2],
            roughness: 1.0,
            sway,
            ..Default::default()
        })
    };
    let swaying = cloth(&mut renderer, true);
    let plain = cloth(&mut renderer, false);

    // A strong wind, so the lean is unmistakable: twice the reference speed is the most the
    // sway scales by, and a full gust doubles it again.
    let hard = |direction: Vec3| WindFrame {
        direction,
        speed: 2.0 * ackee_render::WIND_REFERENCE_SPEED,
        gust: 1.0,
        // A quarter of a period in, where the sine is at one.
        seconds: 0.25 / 0.6,
    };

    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut column = |material, wind: WindFrame, name: &str| {
            let mut world = scene(Vec3::new(0.0, 2.0, 0.0), 11.0);
            world.spawn_bundle((
                Transform::default(),
                MeshRenderer {
                    mesh: banner,
                    material,
                },
            ));
            renderer.set_wind(wind);
            renderer.render_world(&world).unwrap();
            let image = renderer.read_pixels().unwrap();
            save(&image, &format!("wind_banner_{name}_{tier:?}.png"));
            let (x, count) = centroid_x(&image, bright);
            assert!(count > 500, "{count} banner pixels ({name}, {tier:?})");
            x
        };
        let east = column(swaying, hard(Vec3::X), "east");
        let west = column(swaying, hard(Vec3::NEG_X), "west");
        assert!(
            east > west + 6.0,
            "the banner should stream east in an easterly wind and west in a westerly one, \
             but the columns are {east:.1} and {west:.1} on {tier:?}"
        );
        let still_east = column(plain, hard(Vec3::X), "plain_east");
        let still_west = column(plain, hard(Vec3::NEG_X), "plain_west");
        assert!(
            (still_east - still_west).abs() < 0.5,
            "a material without `sway` moved {:.2} columns on {tier:?}",
            still_east - still_west
        );
    }
}

/// A wind volume that blows everywhere at `wind`, for the tests below.
fn volume_blowing(wind: Vec3, version: u64) -> (Vec3, Vec<[f32; 4]>, u64) {
    let [nx, ny, nz] = ackee_render::WIND_VOLUME_CELLS;
    let spacing = ackee_render::WIND_VOLUME_SPACING;
    let origin = Vec3::new(
        -spacing * (nx / 2) as f32,
        -spacing * 2.0,
        -spacing * (nz / 2) as f32,
    );
    let texels = vec![[wind.x, wind.y, wind.z, 0.0]; (nx * ny * nz) as usize];
    (origin, texels, version)
}

/// Phase 53d: on the Full tier, grass reads the wind volume where it stands, so a volume
/// blowing west leans a blade west under a frame wind that blows east; taking the volume away
/// gives the frame back exactly; and the Downlevel tier keeps the frame's one wind whatever
/// the volume says.
#[test]
fn grass_leans_in_the_wind_volume_where_it_stands() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let foliage = grass(&mut renderer);
    renderer.set_foliage_patch(
        foliage,
        0,
        0,
        &[FoliageInstanceDesc {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
        }],
    );
    let mut world = scene(Vec3::new(0.0, 2.0, 0.0), 9.0);
    world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
    let east = wind_along(Vec3::X, 0.25);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let draw = |renderer: &mut Renderer, name: &str| {
            renderer.set_wind(east);
            renderer.set_foliage_wind(foliage, east.seconds);
            renderer.render_world(&world).unwrap();
            let image = renderer.read_pixels().unwrap();
            save(&image, &format!("wind_volume_{name}_{tier:?}.png"));
            image
        };
        renderer.set_wind_volume(None);
        let plain = draw(&mut renderer, "none");
        let (origin, texels, version) = volume_blowing(Vec3::new(-east.speed, 0.0, 0.0), 1);
        renderer.set_wind_volume(Some(ackee_render::WindVolumeFrame {
            origin,
            texels: &texels,
            version,
        }));
        let blown = draw(&mut renderer, "west");
        let (plain_x, _) = centroid_x(&plain, green);
        let (blown_x, count) = centroid_x(&blown, green);
        assert!(count > 200, "{count} blade pixels on {tier:?}");
        if tier == Tier::Full {
            assert!(
                blown_x < plain_x - 2.0,
                "the volume's west wind leans the blade west of the frame's east lean: \
                 {blown_x:.1} against {plain_x:.1}"
            );
        } else {
            assert_eq!(
                plain.rgba8, blown.rgba8,
                "the Downlevel tier keeps the frame's one wind"
            );
        }
        renderer.set_wind_volume(None);
        assert_eq!(
            draw(&mut renderer, "after").rgba8,
            plain.rgba8,
            "no volume is the frame there was before, on {tier:?}"
        );
    }
}

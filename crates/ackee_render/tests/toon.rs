//! Toon shading and ink outlines: what they do to a frame, and that they do nothing to one
//! that did not ask for them.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::shadows::ShadowSettings;
use ackee_render::{
    Camera, DirectionalLight, Exposure, MaterialDesc, MaterialTemplate, MeshPart, MeshParts,
    MeshRenderer, OutlineSettings, ParticleEmitter, PostSettings, RenderError, Renderer,
    SkinnedMeshRenderer, Tier, ToonSettings,
};
use ackee_scene::Transform;
use ackee_scene::format::ParticlesDesc;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 128;

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping: {message}");
                return None;
            }
            // No curve and no bloom, so a pixel is the light that reached it.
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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// A grey sphere in front of the camera on a black sky, lit from the upper right with no
/// ambient light at all, over a floor seen at a grazing angle.
fn sphere_world(renderer: &mut Renderer, sphere_toon: bool) -> World {
    let sphere = renderer.upload_mesh(&MeshData::sphere(1.0, 48, 32));
    let floor = renderer.upload_mesh(&MeshData::plane(400.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 0.9,
        toon: sphere_toon,
        ..Default::default()
    });
    let ground = renderer.create_material(MaterialDesc {
        base_color: [0.4, 0.5, 0.3, 1.0],
        roughness: 0.9,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.3, 4.0).looking_to(Vec3::new(0.0, -0.05, -1.0), Vec3::Y),
        Camera {
            near: 0.1,
            far: 500.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-1.0, -1.0, -0.6), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.3, 0.0),
        MeshRenderer {
            mesh: sphere,
            material: grey,
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, -0.8, 0.0),
        MeshRenderer {
            mesh: floor,
            material: ground,
        },
    ));
    world
}

fn luma(pixel: [u8; 4]) -> u32 {
    u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
}

/// The row through the sphere's middle, left to right, where it is on the sphere.
fn sphere_row(image: &ImageData) -> Vec<u32> {
    let y = SIZE / 2 - 8;
    (0..SIZE)
        .map(|x| image.pixel(x, y))
        .filter(|p| luma(*p) > 0)
        .map(luma)
        .collect()
}

/// How many distinct brightnesses a run of pixels has, counting two within `tolerance` as one.
fn levels(values: &[u32], tolerance: u32) -> usize {
    let mut seen: Vec<u32> = Vec::new();
    for &value in values {
        if !seen.iter().any(|s| s.abs_diff(value) <= tolerance) {
            seen.push(value);
        }
    }
    seen.len()
}

fn two_bands() -> ToonSettings {
    ToonSettings {
        bands: 2,
        softness: 0.0,
        rim: 0.0,
        specular: 0.0,
        ..Default::default()
    }
}

#[test]
fn toon_shading_cuts_the_light_into_bands() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let world = sphere_world(&mut renderer, true);
        let physical = sphere_row(&render(&mut renderer, &world));
        renderer.set_toon(Some(two_bands()));
        let toon = sphere_row(&render(&mut renderer, &world));
        assert!(
            levels(&physical, 3) > 8,
            "{tier:?}: the physical shading is a gradient ({} levels)",
            levels(&physical, 3)
        );
        // Two bands: lit, and the tinted floor of the side the sun misses. The edge between
        // them is a pixel or two of blend, so a couple of in-between values are allowed.
        let bands = levels(&toon, 3);
        assert!(
            bands <= 4,
            "{tier:?}: two bands and their edge, not {bands} levels: {toon:?}"
        );
        // The floor keeps a cool fraction of the light rather than going black, with no
        // ambient light in the scene at all.
        let darkest = *toon.iter().min().expect("a row on the sphere");
        assert!(
            darkest > 20,
            "{tier:?}: the shadow floor is lit, not black ({darkest})"
        );
        renderer.set_toon(None);
        let again = sphere_row(&render(&mut renderer, &world));
        assert_eq!(
            again, physical,
            "{tier:?}: off is the physical frame again, exactly"
        );
    }
}

#[test]
fn a_material_can_keep_its_physical_shading() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let world = sphere_world(&mut renderer, false);
    let physical = sphere_row(&render(&mut renderer, &world));
    renderer.set_toon(Some(two_bands()));
    let opted_out = sphere_row(&render(&mut renderer, &world));
    assert_eq!(
        opted_out, physical,
        "a material with toon off is not banded"
    );
}

/// A floor under a sun nine degrees up -- golden hour, n.l about 0.16 -- seen from straight
/// above, and a box two metres tall off the left of the frame whose shadow runs twelve metres
/// across it. No ambient light, so a toon floor is one flat colour wherever the sun reaches it.
fn low_sun_world(renderer: &mut Renderer, with_box: bool) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(400.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 0.9,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(6.0, 5.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
        Camera {
            near: 0.1,
            far: 100.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    let elevation = 9.0f32.to_radians();
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(elevation.cos(), -elevation.sin(), 0.0), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: true,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    if with_box {
        world.spawn_bundle((
            Transform::from_xyz(0.0, 1.0, 0.0).with_scale(Vec3::new(1.0, 2.0, 1.0)),
            MeshRenderer {
                mesh: cube,
                material: grey,
            },
        ));
    }
    world
}

#[test]
fn a_low_sun_casts_shadows_on_a_toon_floor() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        renderer.set_toon(Some(two_bands()));
        // The plain cascades on both tiers, and on Full the soft filter and the contact march
        // too: each of them has to leave the floor alone where the sun reaches it.
        let mut settings = vec![ShadowSettings::default()];
        if tier == Tier::Full {
            settings.push(ShadowSettings {
                soft: true,
                contact: true,
                ..Default::default()
            });
        }
        for shadows in settings {
            renderer.set_shadow_settings(shadows);
            let world = low_sun_world(&mut renderer, false);
            let open = render(&mut renderer, &world);
            let lit = luma(open.pixel(SIZE / 2, SIZE / 2));
            // Nothing stands between the floor and the sun, and a flat floor under a grazing
            // sun must not shadow itself: one colour, edge to edge.
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let value = luma(open.pixel(x, y));
                    assert!(
                        value.abs_diff(lit) <= 6,
                        "{tier:?} {shadows:?}: the open floor is not flat at ({x}, {y}): \
                         {value} against {lit}"
                    );
                }
            }
            // The box's shadow is a band a metre wide across the middle of the frame, on
            // the tinted floor of the side the sun misses.
            let world = low_sun_world(&mut renderer, true);
            let shaded = render(&mut renderer, &world);
            let dark = (0..SIZE)
                .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
                .filter(|&(x, y)| luma(shaded.pixel(x, y)) * 10 < lit * 6)
                .count();
            let share = dark as f32 / (SIZE * SIZE) as f32;
            assert!(
                share > 0.08,
                "{tier:?} {shadows:?}: the box casts its shadow on the floor ({:.1} % dark)",
                share * 100.0
            );
            let middle = luma(shaded.pixel(SIZE / 2, SIZE / 2));
            assert!(
                middle * 10 < lit * 6 && middle > 0,
                "{tier:?} {shadows:?}: the shadow is the tinted floor, neither lit nor black: \
                 {middle} against {lit}"
            );
        }
    }
}

/// Whether a pixel is the red test ink.
fn inked(pixel: [u8; 4]) -> bool {
    pixel[0] > 120 && pixel[1] < 60 && pixel[2] < 60
}

#[test]
fn outlines_ink_a_silhouette_and_leave_a_grazing_floor_alone() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let world = sphere_world(&mut renderer, true);
        let plain = render(&mut renderer, &world);
        renderer.set_outline(Some(OutlineSettings {
            thickness: 12.0,
            // Red, so that the ink cannot be mistaken for a shadow.
            color: [1.0, 0.0, 0.0],
            fade_start: 100.0,
            fade_end: 200.0,
            ..Default::default()
        }));
        // The temporal history and the fog have nothing to settle here, but the pre-pass the
        // outlines read is made on the first frame that asks for it.
        render(&mut renderer, &world);
        let outlined = render(&mut renderer, &world);
        // The sphere's top, against the black sky, is on a silhouette.
        let top = (0..SIZE / 2)
            .find(|&y| luma(plain.pixel(SIZE / 2, y)) > 0)
            .expect("the sphere is in the frame");
        assert!(
            (top.saturating_sub(2)..top + 3).any(|y| inked(outlined.pixel(SIZE / 2, y))),
            "{tier:?}: the top of the sphere is inked"
        );
        // The floor below it runs away at a grazing angle and is a plane all the same: no ink
        // anywhere along the bottom rows, which are floor and nothing else.
        for y in SIZE - 20..SIZE {
            for x in 0..SIZE {
                assert!(
                    !inked(outlined.pixel(x, y)),
                    "{tier:?}: the floor is inked at ({x}, {y})"
                );
            }
        }
        // And without outlines the frame is what it was.
        renderer.set_outline(None);
        let again = render(&mut renderer, &world);
        assert!(
            again.rgba8 == plain.rgba8,
            "{tier:?}: no outlines, no change"
        );
    }
}

/// What stands between the camera and the inked box in [`covered_box_world`].
#[derive(Debug, Clone, Copy)]
enum Cover {
    Nothing,
    /// A transparent surface of this alpha.
    Glass(f32),
    /// One particle as wide as the frame, white and fully opaque, blended or added.
    Particle {
        additive: bool,
    },
}

/// A box seen from straight above against the black sky, and, three metres above it, what
/// `cover` says: something that blends over the whole frame.
fn covered_box_world(renderer: &mut Renderer, cover: Cover) -> World {
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 0.9,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 6.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::NEG_Z),
        Camera {
            near: 0.1,
            far: 100.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.2, -1.0, 0.1), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().with_scale(Vec3::splat(1.5)),
        MeshRenderer {
            mesh: cube,
            material: grey,
        },
    ));
    let above = Transform::from_xyz(0.0, 3.0, 0.0);
    match cover {
        Cover::Nothing => {}
        Cover::Glass(alpha) => {
            let plane = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
            let glass = renderer.create_material(MaterialDesc {
                template: MaterialTemplate::Transparent,
                base_color: [0.2, 0.4, 0.9, alpha],
                roughness: 0.9,
                ..Default::default()
            });
            world.spawn_bundle((
                above,
                MeshRenderer {
                    mesh: plane,
                    material: glass,
                },
            ));
        }
        Cover::Particle { additive } => {
            let white = renderer.upload_texture(&ImageData {
                width: 1,
                height: 1,
                rgba8: vec![255; 4],
            });
            let mut emitter = ParticleEmitter::new(
                ParticlesDesc {
                    rate: 0.0,
                    burst: 1,
                    max_particles: 1,
                    lifetime: [100.0, 100.0],
                    speed: [0.0, 0.0],
                    gravity: [0.0; 3],
                    size: [40.0, 40.0],
                    color_start: [1.0; 4],
                    color_end: [1.0; 4],
                    additive,
                    ..Default::default()
                },
                Some(white),
                7,
            );
            emitter.update(1.0 / 60.0, &above);
            assert_eq!(emitter.particles.len(), 1, "the burst is in the air");
            world.spawn_bundle((above, emitter));
        }
    }
    world
}

/// An sRGB-encoded pixel, back to linear.
fn linear(pixel: [u8; 4]) -> [f32; 3] {
    std::array::from_fn(|i| {
        let c = f32::from(pixel[i]) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// How much the ink changed the pixels at `where_inked`, summed in linear light.
fn ink_amount(outlined: &ImageData, plain: &ImageData, where_inked: &[(u32, u32)]) -> f32 {
    where_inked
        .iter()
        .map(|&(x, y)| {
            let (a, b) = (linear(outlined.pixel(x, y)), linear(plain.pixel(x, y)));
            (0..3).map(|i| (a[i] - b[i]).abs()).sum::<f32>()
        })
        .sum()
}

/// The ink is drawn over the opaque scene and under everything that blends: a box's outline
/// behind a sheet of glass shows through it by as much as the box itself does, and behind a
/// particle that hides the box it is hidden too.
#[test]
fn what_blends_in_front_of_the_ink_covers_it() {
    let _guard = gpu_lock();
    let outline = OutlineSettings {
        thickness: 12.0,
        color: [1.0, 0.0, 0.0],
        fade_start: 100.0,
        fade_end: 200.0,
        ..Default::default()
    };
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        // A frame with the cover and without the ink, and one with both: the difference
        // between them is what the ink did to the frame.
        let frames = |renderer: &mut Renderer, cover: Cover| {
            let world = covered_box_world(renderer, cover);
            renderer.set_outline(None);
            let plain = render(renderer, &world);
            renderer.set_outline(Some(outline));
            render(renderer, &world);
            let outlined = render(renderer, &world);
            (plain, outlined)
        };
        let (plain, outlined) = frames(&mut renderer, Cover::Nothing);
        // Without a cover the box is outlined: a ring of red around the top face.
        let where_inked: Vec<(u32, u32)> = (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .filter(|&(x, y)| inked(outlined.pixel(x, y)))
            .collect();
        assert!(
            where_inked.len() > 200,
            "{tier:?}: the box is outlined ({} inked pixels)",
            where_inked.len()
        );
        let bare = ink_amount(&outlined, &plain, &where_inked);
        for alpha in [0.25, 0.5, 0.75] {
            let (plain, outlined) = frames(&mut renderer, Cover::Glass(alpha));
            let seen = ink_amount(&outlined, &plain, &where_inked) / bare;
            // The glass lets 1 - alpha of what is behind it through, the ink included. Drawn
            // over the glass, the ink would change these pixels by nearly all of `bare`.
            assert!(
                (seen - (1.0 - alpha)).abs() < 0.06,
                "{tier:?}: behind glass of alpha {alpha}, {seen:.3} of the ink shows, not \
                 {:.3}",
                1.0 - alpha
            );
        }
        for additive in [false, true] {
            let (plain, outlined) = frames(&mut renderer, Cover::Particle { additive });
            let seen = ink_amount(&outlined, &plain, &where_inked) / bare;
            assert!(
                seen < 0.02,
                "{tier:?}: behind an opaque-looking particle (additive: {additive}), {seen:.3} \
                 of the ink shows"
            );
        }
    }
}

/// A transparent skinned model takes the toon bands (the ghosts' fallback, before the
/// appearance override): the transparent pass shades through the same `shade_lit` the opaque
/// one does, so a see-through figure is banded like a solid one.
///
/// It takes no ink of its own, and this says so rather than leaving it to be found: the
/// outline is found on the depth pre-pass, which draws opaque surfaces only, and is drawn
/// before anything that blends. A transparent ghost is ringed only where something opaque
/// behind it has an edge. A dithered `Appearance` is what gets a see-through creature its line.
#[test]
fn a_transparent_skinned_model_is_banded_and_takes_no_ink_of_its_own() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let model =
            ackee_asset::test_human::test_human(ackee_asset::test_human::TestHumanOptions {
                segments: 24,
                ..Default::default()
            });
        let material = renderer.create_material(MaterialDesc {
            template: MaterialTemplate::Transparent,
            base_color: [0.7, 0.75, 0.8, 0.6],
            roughness: 0.9,
            toon: true,
            ..Default::default()
        });
        let mut meshes = model
            .primitives
            .iter()
            .map(|primitive| renderer.upload_mesh(&primitive.mesh));
        let mesh = meshes.next().expect("the figure has primitives");
        let parts = MeshParts {
            parts: meshes.map(|mesh| MeshPart { mesh, material }).collect(),
        };
        let skeleton = model.skeleton.as_ref().expect("the figure is rigged");
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 1.2, 2.2).looking_at(Vec3::new(0.0, 1.2, 0.0), Vec3::Y),
            Camera {
                fov_y_radians: 40f32.to_radians(),
                near: 0.05,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(-1.0, -0.4, -0.6), Vec3::Y),
            DirectionalLight {
                color: [1.0; 3],
                intensity: 1.5,
                ambient: [0.0; 3],
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default(),
            SkinnedMeshRenderer {
                mesh,
                material,
                joints: skeleton.palette(&skeleton.rest_pose()),
            },
            parts,
        ));
        // The figure's pixels, brightest channel, row by row through the chest.
        let figure = |image: &ImageData| -> Vec<u32> {
            (SIZE / 2 - 6..SIZE / 2 + 6)
                .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
                .map(|(x, y)| image.pixel(x, y))
                .filter(|p| luma(*p) > 0)
                .map(luma)
                .collect()
        };
        let physical = figure(&render(&mut renderer, &world));
        assert!(physical.len() > 50, "{tier:?}: the figure is in the frame");
        renderer.set_toon(Some(two_bands()));
        let toon_frame = render(&mut renderer, &world);
        let toon = figure(&toon_frame);
        assert!(
            levels(&physical, 3) > levels(&toon, 3) + 3,
            "{tier:?}: the see-through figure is banded: {} levels physical, {} toon",
            levels(&physical, 3),
            levels(&toon, 3)
        );
        // No ink of its own: against the black clear colour there is nothing opaque behind it.
        renderer.set_outline(Some(OutlineSettings {
            thickness: 12.0,
            color: [1.0, 0.0, 0.0],
            fade_start: 100.0,
            fade_end: 200.0,
            ..Default::default()
        }));
        render(&mut renderer, &world);
        let outlined = render(&mut renderer, &world);
        let inked = outlined
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 120 && p[1] < 40 && p[2] < 40)
            .count();
        assert_eq!(
            inked, 0,
            "{tier:?}: a transparent figure has no outline of its own"
        );
    }
}

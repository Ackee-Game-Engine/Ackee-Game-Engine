//! The forward pass over the pre-pass's depth (`Renderer::set_depth_reuse`): a frame drawn
//! that way is the frame drawn the old way -- the same surfaces win the same pixels, masked
//! texels are cut out where the pre-pass cut them, a model crossing between two levels of
//! detail keeps its silhouette -- and a renderer that is not asked draws as it always did.
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::foliage::{FoliageDesc, FoliageInstanceDesc, FoliageLayerDesc, FoliageLodDesc};
use ackee_render::{
    AmbientOcclusion, Camera, DirectionalLight, Exposure, FoliageRenderer, LodLevel, MaterialDesc,
    MaterialTemplate, MeshLods, MeshRenderer, PointLight, PostSettings, RenderError, Renderer,
    Tier,
};
use ackee_scene::Transform;

const SIZE: u32 = 128;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A renderer with a pre-pass (ambient occlusion asks for one; temporal anti-aliasing would
/// too, but would blend the frames), or none without an adapter.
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
                ambient_occlusion: Some(AmbientOcclusion {
                    radius: 0.6,
                    intensity: 1.0,
                }),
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

/// A 16 x 16 texture of opaque white with every other 4 x 4 cell cut out (alpha 0).
fn checker() -> ImageData {
    let mut rgba8 = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16 {
        for x in 0..16 {
            let cut = (x / 4 + y / 4) % 2 == 1;
            rgba8.extend_from_slice(&[255, 255, 255, if cut { 0 } else { 255 }]);
        }
    }
    ImageData {
        width: 16,
        height: 16,
        rgba8,
    }
}

/// A floor, cubes in front of one another, a masked checker card in front of them, a foliage
/// layer of small cubes, lamps and a sun; and a sphere with two levels of detail, within the
/// crossfade's band of its switch when `crossfade`.
fn stage(renderer: &mut Renderer, crossfade: bool) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 10.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
        Camera {
            near: 0.05,
            far: 200.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.8, -0.5), Vec3::Y),
        DirectionalLight {
            intensity: 1.0,
            shadows: true,
            ..Default::default()
        },
    ));
    let lit = |renderer: &mut Renderer, colour: [f32; 3]| {
        renderer.create_material(MaterialDesc {
            base_color: [colour[0], colour[1], colour[2], 1.0],
            roughness: 0.8,
            ..Default::default()
        })
    };
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let grey = lit(renderer, [0.5, 0.5, 0.5]);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    for (i, colour) in [[0.8, 0.2, 0.2], [0.2, 0.8, 0.2], [0.2, 0.2, 0.8]]
        .into_iter()
        .enumerate()
    {
        let material = lit(renderer, colour);
        world.spawn_bundle((
            Transform::from_xyz(-1.5 + i as f32 * 0.9, 0.5, -(i as f32)),
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    let texture = renderer.upload_texture(&checker());
    let masked = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Masked,
        base_color: [0.9, 0.8, 0.3, 1.0],
        base_color_texture: Some(texture.into()),
        alpha_cutoff: 0.5,
        double_sided: true,
        ..Default::default()
    });
    let card = renderer.upload_mesh(&MeshData::plane(3.0, 1.0));
    world.spawn_bundle((
        Transform {
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..Transform::from_xyz(-0.5, 1.2, 2.0)
        },
        MeshRenderer {
            mesh: card,
            material: masked,
        },
    ));
    let fine = renderer.upload_mesh(&MeshData::sphere(1.0, 32, 16));
    let coarse = renderer.upload_mesh(&MeshData::sphere(1.0, 8, 6));
    let sphere = lit(renderer, [0.9, 0.9, 0.9]);
    // A switch at 1 with a band of nearly all of it keeps both levels drawn, each dithered,
    // from anywhere in the frame; at 0.001 the fine level stands alone.
    let switch = if crossfade { 1.0 } else { 0.001 };
    world.spawn_bundle((
        Transform::from_xyz(2.5, 1.0, -0.5),
        MeshRenderer {
            mesh: fine,
            material: sphere,
        },
        MeshLods {
            levels: vec![
                LodLevel {
                    mesh: fine,
                    material: None,
                    screen_size: switch,
                },
                LodLevel {
                    mesh: coarse,
                    material: None,
                    screen_size: 0.0,
                },
            ],
            fade_band: 0.99,
            level_parts: Vec::new(),
        },
    ));
    let tuft = renderer.upload_mesh(&MeshData::cube(0.2));
    let green = lit(renderer, [0.1, 0.6, 0.1]);
    let foliage = renderer.create_foliage(&FoliageDesc {
        ground: None,
        layers: vec![FoliageLayerDesc {
            lods: vec![FoliageLodDesc {
                mesh: tuft,
                material: green,
                distance: 40.0,
            }],
            cull_distance: 40.0,
            shadows: true,
            wind_strength: 0.0,
            wind_frequency: 1.0,
            impostor: None,
            virtual_geometry: None,
            leaf: Default::default(),
        }],
    });
    let tufts: Vec<FoliageInstanceDesc> = (0..200)
        .map(|i| FoliageInstanceDesc {
            position: Vec3::new(
                (i % 20) as f32 * 0.6 - 6.0,
                0.0,
                3.0 - (i / 20) as f32 * 0.8,
            ),
            rotation: Quat::IDENTITY,
            scale: 1.0,
        })
        .collect();
    assert!(renderer.set_foliage_patch(foliage, 1, 0, &tufts));
    world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
    world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 1.0),
        PointLight {
            color: [1.0, 0.6, 0.3],
            intensity: 30_000.0,
            range: 8.0,
            ..Default::default()
        },
    ));
    world
}

/// One frame of the stage on a renderer of its own, with or without the reuse.
fn frame(tier: Tier, reuse: bool, crossfade: bool) -> Option<ImageData> {
    let mut renderer = headless_renderer(tier)?;
    renderer.set_depth_reuse(reuse);
    assert_eq!(renderer.depth_reuse(), reuse);
    let world = stage(&mut renderer, crossfade);
    // The pre-pass's targets are made by the first frame that has one; the second reuses them.
    renderer.render_world(&world).unwrap();
    renderer.render_world(&world).unwrap();
    assert_eq!(
        renderer.stats().depth_reused,
        reuse && tier == Tier::Full,
        "{tier:?}, asked {reuse}"
    );
    Some(renderer.read_pixels().unwrap())
}

/// Pixels that differ between the two frames by more than `tolerance` in any channel.
fn differing(a: &ImageData, b: &ImageData, tolerance: u8) -> usize {
    a.rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba8.as_chunks::<4>().0)
        .filter(|(x, y)| {
            x.iter()
                .zip(y.iter())
                .any(|(p, q)| p.abs_diff(*q) > tolerance)
        })
        .count()
}

/// Pixels left at the clear colour: where nothing was drawn.
fn cleared(image: &ImageData) -> usize {
    image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] == 0 && p[1] == 0 && p[2] == 0)
        .count()
}

/// The same surfaces win the same pixels and are shaded the same: masked texels, foliage, the
/// floor seen through the card's holes and the cubes behind one another.
#[test]
fn the_forward_pass_over_the_pre_pass_depth_draws_the_same_frame() {
    let _guard = gpu_lock();
    let Some(before) = frame(Tier::Full, false, false) else {
        return;
    };
    let after = frame(Tier::Full, true, false).unwrap();
    assert!(
        cleared(&before) < before.rgba8.len() / 4 / 2,
        "the stage fills the frame"
    );
    let changed = differing(&before, &after, 2);
    assert!(
        changed * 1000 <= (SIZE * SIZE) as usize,
        "{changed} pixels changed (at most 0.1 % may, where two surfaces meet at one depth)"
    );
}

/// A model crossing between two levels keeps its whole silhouette: each level's pixels are the
/// ones the pre-pass kept of it, so no pixel inside it is left to the clear colour.
#[test]
fn a_crossfading_model_keeps_its_silhouette_over_the_pre_pass_depth() {
    let _guard = gpu_lock();
    let Some(before) = frame(Tier::Full, false, true) else {
        return;
    };
    let after = frame(Tier::Full, true, true).unwrap();
    assert_eq!(
        cleared(&after),
        cleared(&before),
        "no holes where the levels interleave"
    );
    let changed = differing(&before, &after, 24);
    assert!(
        changed * 100 <= (SIZE * SIZE) as usize,
        "{changed} pixels changed by more than 24"
    );
}

/// The Downlevel tier, which takes no reuse, draws as it did whatever the setting says.
#[test]
fn the_downlevel_tier_draws_its_own_depth_whatever_is_asked() {
    let _guard = gpu_lock();
    let Some(before) = frame(Tier::Downlevel, false, false) else {
        return;
    };
    let after = frame(Tier::Downlevel, true, false).unwrap();
    assert_eq!(before.rgba8, after.rgba8);
}

/// A leaf card as foliage has them: two triangles each way round over the same square, with the
/// one normal between them, facing +Z.
fn card(normal: Vec3) -> MeshData {
    let corners = [[-1.0f32, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    MeshData {
        positions: corners.iter().map(|c| [c[0], c[1], 0.0]).collect(),
        normals: vec![normal.to_array(); 4],
        uvs: corners
            .iter()
            .map(|c| [c[0] * 0.5 + 0.5, 0.5 - c[1] * 0.5])
            .collect(),
        indices: vec![0, 1, 2, 0, 2, 3, 2, 1, 0, 3, 2, 0],
        ..Default::default()
    }
}

/// A card that holds a triangle each way round is lit from the side it is seen from, over the
/// pre-pass's depth as without it: drawn without culling, the triangle facing away lies at the
/// same depth, comes second and is shaded with its normal turned away from the sun.
#[test]
fn a_two_way_leaf_card_is_lit_the_same_over_the_pre_pass_depth() {
    let _guard = gpu_lock();
    let shot = |reuse: bool| {
        let mut renderer = headless_renderer(Tier::Full)?;
        renderer.set_depth_reuse(reuse);
        let mesh = renderer.upload_mesh(&card(Vec3::Z));
        let material = renderer.create_material(MaterialDesc {
            base_color: [0.6, 0.6, 0.6, 1.0],
            roughness: 1.0,
            ..Default::default()
        });
        let foliage = renderer.create_foliage(&FoliageDesc {
            ground: None,
            layers: vec![FoliageLayerDesc {
                lods: vec![FoliageLodDesc {
                    mesh,
                    material,
                    distance: 40.0,
                }],
                cull_distance: 40.0,
                shadows: false,
                wind_strength: 0.0,
                wind_frequency: 1.0,
                impostor: None,
                virtual_geometry: None,
                leaf: Default::default(),
            }],
        });
        assert!(renderer.set_foliage_patch(
            foliage,
            1,
            0,
            &[FoliageInstanceDesc {
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: 1.0,
            }]
        ));
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 3.0),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
            DirectionalLight {
                shadows: false,
                ambient: [0.0; 3],
                ..Default::default()
            },
        ));
        world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
        renderer.render_world(&world).unwrap();
        renderer.render_world(&world).unwrap();
        Some(renderer.read_pixels().unwrap().pixel(SIZE / 2, SIZE / 2))
    };
    let Some(before) = shot(false) else {
        return;
    };
    let after = shot(true).unwrap();
    assert!(before[0] > 80, "lit without the reuse: {before:?}");
    for channel in 0..3 {
        assert!(
            after[channel].abs_diff(before[channel]) <= 2,
            "{before:?} without the reuse and {after:?} with it"
        );
    }
}

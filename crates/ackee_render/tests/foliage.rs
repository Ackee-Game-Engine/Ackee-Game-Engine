//! Foliage: instanced meshes culled per instance (a compute pass on Full, the CPU on
//! Downlevel) into levels of detail, with cull distances, shadows, wind and patches.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, FoliageDesc, FoliageInstanceDesc,
    FoliageLayerDesc, FoliageLeaf, FoliageLodDesc, FoliageRenderer, GpuFoliage, Material,
    MaterialDesc, MeshRenderer, RenderError, Renderer, SURFACE_RESOLUTION, SurfaceStateFrame, Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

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

fn colored(renderer: &mut Renderer, rgb: [f32; 3]) -> Handle<Material> {
    renderer.create_material(MaterialDesc {
        base_color: [rgb[0], rgb[1], rgb[2], 1.0],
        roughness: 1.0,
        ..Default::default()
    })
}

fn instance(x: f32, z: f32, scale: f32) -> FoliageInstanceDesc {
    FoliageInstanceDesc {
        position: Vec3::new(x, 0.0, z),
        rotation: Quat::from_rotation_y(x * 0.3 + z),
        scale,
    }
}

fn world_with(camera: Transform, foliage: Handle<GpuFoliage>, shadows: bool) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        camera,
        Camera {
            far: 500.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.2), Vec3::Y),
        DirectionalLight {
            shadows,
            ..Default::default()
        },
    ));
    world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
    world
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

/// Near instances draw their first level of detail (red), farther ones the second (blue), none
/// past the cull distance, and both tiers draw the same image: the compute pass culls like the
/// CPU does.
#[test]
fn levels_of_detail_and_cull_distance_match_on_both_tiers() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let red = colored(&mut renderer, [0.9, 0.05, 0.05]);
    let blue = colored(&mut renderer, [0.05, 0.05, 0.9]);
    let foliage = renderer.create_foliage(&FoliageDesc {
        ground: None,
        layers: vec![FoliageLayerDesc {
            lods: vec![
                FoliageLodDesc {
                    mesh: cube,
                    material: red,
                    distance: 25.0,
                },
                FoliageLodDesc {
                    mesh: cube,
                    material: blue,
                    distance: 60.0,
                },
            ],
            cull_distance: 60.0,
            shadows: false,
            wind_strength: 0.0,
            wind_frequency: 1.0,
            impostor: None,
            virtual_geometry: None,
            leaf: Default::default(),
        }],
    });
    // Rows of cubes stretching away, split into two patches, and a huge cube 120 m out.
    let rows: Vec<FoliageInstanceDesc> = (0..16)
        .flat_map(|row| {
            (0..11).map(move |column| instance(-10.0 + column as f32 * 2.0, -5.0 * row as f32, 1.5))
        })
        .collect();
    let (near, far) = rows.split_at(55);
    assert!(renderer.set_foliage_patch(foliage, 1, 0, near));
    assert!(renderer.set_foliage_patch(foliage, 2, 0, far));
    assert!(renderer.set_foliage_patch(foliage, 3, 0, &[instance(0.0, -120.0, 40.0)]));
    assert!(
        !renderer.set_foliage_patch(foliage, 4, 1, near),
        "no layer 1"
    );
    assert_eq!(renderer.foliage(foliage).unwrap().instance_count(), 177);

    let camera =
        Transform::from_xyz(0.0, 6.0, 10.0).looking_at(Vec3::new(0.0, 0.0, -40.0), Vec3::Y);
    let world = world_with(camera, foliage, false);
    let mut images = Vec::new();
    let mut candidates = Vec::new();
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        save(&image, &format!("foliage_lods_{tier:?}.png"));
        let stats = renderer.stats();
        candidates.push(stats.foliage_candidates);
        assert!(stats.foliage_instances > 0, "{stats:?}");
        let reds = count(&image, |p| p[0] > 60 && p[2] < 30);
        let blues = count(&image, |p| p[2] > 60 && p[0] < 30);
        assert!(
            reds > 200 && blues > 50,
            "red {reds}, blue {blues} on {tier:?}"
        );
        // The huge cube's base is past the cull distance: the sky above the rows stays black.
        assert_eq!(image.pixel(WIDTH / 2, 8), [0, 0, 0, 255], "{tier:?}");
        if tier == Tier::Downlevel {
            assert!(
                stats.foliage_instances < stats.foliage_candidates,
                "some candidates are culled: {stats:?}"
            );
        }
        images.push(image);
    }
    if let [full, downlevel] = &images[..] {
        let difference: u64 = full
            .rgba8
            .iter()
            .zip(&downlevel.rgba8)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        let mean = difference as f64 / full.rgba8.len() as f64;
        assert!(mean < 1.0, "the tiers differ by {mean} on average");
        assert_eq!(candidates[0], candidates[1]);
    }

    // Removing the patches removes the foliage.
    for key in [1, 2, 3] {
        assert!(renderer.remove_foliage_patch(foliage, key));
    }
    renderer.render_world(&world).unwrap();
    assert_eq!(renderer.stats().foliage_candidates, 0);
    let image = renderer.read_pixels().unwrap();
    assert_eq!(count(&image, |p| p[0] > 60 || p[2] > 60), 0);
}

fn tall_layer(renderer: &mut Renderer, shadows: bool, wind: f32) -> Handle<GpuFoliage> {
    let mut data = MeshData::cube(1.0);
    // A post standing on its base: 0.4 m wide, 4 m tall.
    for position in &mut data.positions {
        *position = [
            position[0] * 0.4,
            (position[1] + 0.5) * 4.0,
            position[2] * 0.4,
        ];
    }
    let post = renderer.upload_mesh(&data);
    let green = colored(renderer, [0.2, 0.7, 0.2]);
    renderer.create_foliage(&FoliageDesc {
        ground: None,
        layers: vec![FoliageLayerDesc {
            lods: vec![FoliageLodDesc {
                mesh: post,
                material: green,
                distance: 100.0,
            }],
            cull_distance: 100.0,
            shadows,
            wind_strength: wind,
            wind_frequency: 1.0,
            impostor: None,
            virtual_geometry: None,
            leaf: Default::default(),
        }],
    })
}

/// A layer with shadows darkens the ground behind its instances; wind moves them over time.
#[test]
fn foliage_casts_shadows_and_sways_in_the_wind() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = renderer.upload_mesh(&MeshData::plane(80.0, 1.0));
    let grey = colored(&mut renderer, [0.6, 0.6, 0.6]);
    let camera = Transform::from_xyz(0.0, 25.0, 0.01).looking_at(Vec3::ZERO, Vec3::NEG_Z);
    let posts: Vec<FoliageInstanceDesc> = (0..5)
        .flat_map(|i| {
            (0..3).map(move |j| instance(-8.0 + 4.0 * i as f32, -4.0 + 4.0 * j as f32, 1.0))
        })
        .collect();
    let render = |renderer: &mut Renderer, shadows: bool, wind: f32, seconds: f32| {
        let foliage = tall_layer(renderer, shadows, wind);
        renderer.set_foliage_patch(foliage, 0, 0, &posts);
        renderer.set_wind(ackee_render::WindFrame {
            direction: Vec3::X,
            ..Default::default()
        });
        renderer.set_foliage_wind(foliage, seconds);
        let mut world = world_with(camera, foliage, true);
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: floor,
                material: grey,
            },
        ));
        renderer.render_world(&world).unwrap();
        let stats = renderer.stats();
        let image = renderer.read_pixels().unwrap();
        renderer.destroy_foliage(foliage);
        (image, stats)
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let (lit, _) = render(&mut renderer, false, 0.0, 0.0);
        let (shadowed, stats) = render(&mut renderer, true, 0.0, 0.0);
        assert!(stats.foliage_shadow_instances > 0, "{stats:?}");
        save(&shadowed, &format!("foliage_shadows_{tier:?}.png"));
        let darker = lit
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .zip(shadowed.rgba8.as_chunks::<4>().0)
            .filter(|(l, s)| {
                let sum = |p: &[u8; 4]| p[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
                sum(s) + 60 <= sum(l)
            })
            .count();
        assert!(darker > 100, "{darker} pixels in shadow on {tier:?}");

        let (still_a, _) = render(&mut renderer, false, 0.0, 0.0);
        let (still_b, _) = render(&mut renderer, false, 0.0, 0.3);
        assert_eq!(still_a.rgba8, still_b.rgba8, "no wind, no motion");
        let (windy_a, _) = render(&mut renderer, false, 0.3, 0.0);
        let (windy_b, _) = render(&mut renderer, false, 0.3, 0.3);
        assert_ne!(
            windy_a.rgba8, windy_b.rgba8,
            "the wind moves the posts on {tier:?}"
        );
    }
}

/// Foliage goes through the depth and motion pre-pass with AO and TAA, and keeps drawing after
/// switching tiers back and forth.
#[test]
fn foliage_draws_with_the_pre_pass_and_across_tier_switches() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let foliage = tall_layer(&mut renderer, true, 0.2);
    let posts: Vec<FoliageInstanceDesc> = (0..20)
        .map(|i| instance(-9.5 + i as f32, -10.0, 1.0))
        .collect();
    renderer.set_foliage_patch(foliage, 7, 0, &posts);
    let camera = Transform::from_xyz(0.0, 3.0, 8.0).looking_at(Vec3::new(0.0, 2.0, -10.0), Vec3::Y);
    let world = world_with(camera, foliage, true);
    let mut settings = renderer.post_settings();
    settings.ambient_occlusion = Some(AmbientOcclusion::default());
    settings.anti_aliasing = AntiAliasing::Taa;
    renderer.set_post_settings(settings);
    let switches: Vec<Tier> = tiers(&renderer)
        .iter()
        .chain(tiers(&renderer).iter().rev())
        .copied()
        .collect();
    for (frame, tier) in switches.into_iter().enumerate() {
        renderer.set_tier(tier).unwrap();
        renderer.set_wind(ackee_render::WindFrame {
            direction: Vec3::Z,
            ..Default::default()
        });
        renderer.set_foliage_wind(foliage, frame as f32 * 0.1);
        for _ in 0..3 {
            renderer.render_world(&world).unwrap();
        }
        let image = renderer.read_pixels().unwrap();
        save(&image, &format!("foliage_prepass_{frame}_{tier:?}.png"));
        let greens = count(&image, |p| p[1] > 60 && p[1] > p[0] + 20);
        assert!(
            greens > 300,
            "{greens} post pixels on {tier:?} (frame {frame})"
        );
    }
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

/// With `leaf.translucency` the sun behind a leaf comes through it, yellower than it went in, and
/// `leaf.occlusion` darkens the parts whose second UV set says they see little of the sky; with
/// neither the far side of a leaf is the plain surface it always was.
#[test]
fn the_sun_comes_through_a_leaf_that_lets_it() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let mut shot = |leaf: FoliageLeaf, open: f32| {
            let mut data = card(Vec3::Z);
            data.uvs1 = vec![[open, 0.0]; 4];
            let mesh = renderer.upload_mesh(&data);
            let material = colored(&mut renderer, [0.5, 0.5, 0.5]);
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
                    leaf,
                }],
            });
            assert!(renderer.set_foliage_patch(foliage, 1, 0, &[instance(0.0, 0.0, 1.0)]));
            let mut world = World::new();
            world.spawn_bundle((Transform::from_xyz(0.0, 0.0, 3.0), Camera::default()));
            // The sun shines towards the camera, onto the leaf's far side.
            world.spawn_bundle((
                Transform::default().looking_to(Vec3::new(0.0, -0.3, 1.0), Vec3::Y),
                DirectionalLight {
                    shadows: false,
                    ..Default::default()
                },
            ));
            world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
            renderer.render_world(&world).unwrap();
            let image = renderer.read_pixels().unwrap();
            image.pixel(WIDTH / 2, HEIGHT / 2)
        };
        let plain = shot(FoliageLeaf::default(), 0.2);
        let through = shot(
            FoliageLeaf {
                translucency: 0.8,
                ..Default::default()
            },
            0.2,
        );
        let deep = shot(
            FoliageLeaf {
                translucency: 0.8,
                occlusion: 1.0,
                ..Default::default()
            },
            0.2,
        );
        assert!(
            through[1] > plain[1] + 30 && through[1] > through[2] + 10,
            "{tier:?}: {plain:?} plain and {through:?} with the sun through it"
        );
        assert!(
            deep[1] + 15 < through[1],
            "{tier:?}: {through:?} in the open and {deep:?} deep in the crown"
        );
    }
}

/// The wet ground of a shore does not wet the leaves over it: the surface state has no height in
/// it, and a crown that read it stood there as a mirror of the sky. A plain mesh there still does.
#[test]
fn the_wet_ground_below_does_not_wet_a_leaf() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let cells = SURFACE_RESOLUTION * SURFACE_RESOLUTION;
    let ground = |wet: u8| vec![[wet, 0, 0, 0]; cells as usize].concat();
    let (dry, wet) = (ground(0), ground(255));
    let corner = -(SURFACE_RESOLUTION as f32) * 0.5;
    let mut version = 900;
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        // A card held up to the sun that bounces it at the camera, as a wet one would.
        let mesh = renderer.upload_mesh(&card(Vec3::Y));
        let material = colored(&mut renderer, [0.2, 0.4, 0.1]);
        let mut shot = |leaf: bool, rgba: &[u8]| {
            version += 1;
            renderer.set_surface_state(Some(SurfaceStateFrame {
                origin: [corner, corner],
                cell_size: 1.0,
                resolution: SURFACE_RESOLUTION,
                rgba,
                exposure: &[],
                detail: &[],
                deep: &[],
                version,
            }));
            let mut world = World::new();
            world.spawn_bundle((Transform::from_xyz(0.0, 0.0, 3.0), Camera::default()));
            world.spawn_bundle((
                Transform::default().looking_to(Vec3::new(0.0, -0.2, -1.0), Vec3::Y),
                DirectionalLight {
                    shadows: false,
                    ..Default::default()
                },
            ));
            if leaf {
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
                assert!(renderer.set_foliage_patch(foliage, 1, 0, &[instance(0.0, 0.0, 1.0)]));
                world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
            } else {
                world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
            }
            renderer.render_world(&world).unwrap();
            renderer.read_pixels().unwrap()
        };
        let differ = |a: &ImageData, b: &ImageData| {
            a.rgba8
                .iter()
                .zip(&b.rgba8)
                .filter(|(a, b)| a.abs_diff(**b) > 2)
                .count()
        };
        let mesh = differ(&shot(false, &dry), &shot(false, &wet));
        assert!(
            mesh > 500,
            "{tier:?}: wet ground wets what lies on it ({mesh})"
        );
        let leaf = differ(&shot(true, &dry), &shot(true, &wet));
        assert_eq!(leaf, 0, "{tier:?}: and not the leaf over it");
    }
    renderer.set_surface_state(None);
}

/// Leaves cast one side of each card, and their shadow is the one both sides cast.
#[test]
fn a_leaf_casts_the_same_shadow_from_one_side() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = renderer.upload_mesh(&MeshData::plane(80.0, 1.0));
    let grey = colored(&mut renderer, [0.6, 0.6, 0.6]);
    let green = colored(&mut renderer, [0.2, 0.7, 0.2]);
    // Upright cards with a triangle each way round, turned every way to the light.
    let mut card = MeshData::plane(2.0, 1.0);
    for position in &mut card.positions {
        *position = [position[0], position[2] + 1.0, 0.0];
    }
    let back: Vec<u32> = card
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|t| [t[0], t[2], t[1]])
        .collect();
    card.indices.extend(back);
    let card = renderer.upload_mesh(&card);
    let cards: Vec<FoliageInstanceDesc> = (0..8)
        .map(|i| FoliageInstanceDesc {
            rotation: Quat::from_rotation_y(i as f32 * 0.8),
            ..instance(-14.0 + 4.0 * i as f32, 0.0, 1.0)
        })
        .collect();
    let camera = Transform::from_xyz(0.0, 25.0, 0.01).looking_at(Vec3::ZERO, Vec3::NEG_Z);
    let mut shadow = |translucency: f32| {
        let foliage = renderer.create_foliage(&FoliageDesc {
            ground: None,
            layers: vec![FoliageLayerDesc {
                lods: vec![FoliageLodDesc {
                    mesh: card,
                    material: green,
                    distance: 100.0,
                }],
                cull_distance: 100.0,
                shadows: true,
                wind_strength: 0.0,
                wind_frequency: 1.0,
                impostor: None,
                virtual_geometry: None,
                leaf: FoliageLeaf {
                    translucency,
                    ..Default::default()
                },
            }],
        });
        renderer.set_foliage_patch(foliage, 0, 0, &cards);
        let mut world = world_with(camera, foliage, true);
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: floor,
                material: grey,
            },
        ));
        renderer.render_world(&world).unwrap();
        let image = renderer.read_pixels().unwrap();
        renderer.destroy_foliage(foliage);
        // The floor in shadow: as grey as the lit floor in the corner, and darker.
        let lit = image.pixel(2, 2)[0];
        count(&image, |p| {
            p[0].abs_diff(p[1]) < 16 && p[1].abs_diff(p[2]) < 16 && p[0].saturating_add(20) < lit
        })
    };
    let (both, one) = (shadow(0.0), shadow(0.4));
    assert!(both > 100, "the cards cast a shadow: {both}");
    assert!(
        both.abs_diff(one) <= both / 50,
        "{both} pixels in shadow from both sides, {one} from one"
    );
}

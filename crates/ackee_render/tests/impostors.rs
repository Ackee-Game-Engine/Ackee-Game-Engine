//! Octahedral impostors (Phase 51g): baked by rendering any mesh, drawn as one quad an
//! instance on both tiers, cross-faded with a foliage layer's last level of detail or with any
//! model's mesh, and casting the shadow past the fade.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, FoliageDesc, FoliageImpostor, FoliageInstanceDesc,
    FoliageLayerDesc, FoliageLodDesc, FoliageRenderer, GpuFoliage, GpuImpostor, GpuMesh,
    ImpostorSettings, Material, MaterialDesc, MeshImpostor, MeshRenderer, RenderError, Renderer,
    Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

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
        roughness: 0.85,
        ..Default::default()
    })
}

/// A little tree: a trunk and an off-centre crown, so the impostor's views differ.
fn tree(renderer: &mut Renderer) -> (Handle<GpuMesh>, Handle<Material>) {
    let mut trunk = MeshData::cube(1.0);
    for p in &mut trunk.positions {
        *p = [p[0] * 0.5, (p[1] + 0.5) * 3.0, p[2] * 0.5];
    }
    let mut crown = MeshData::sphere(1.6, 16, 10);
    for p in &mut crown.positions {
        *p = [p[0] + 0.4, p[1] + 4.0, p[2]];
    }
    // One mesh, one material: the crown's triangles after the trunk's.
    let base = trunk.positions.len() as u32;
    trunk.positions.extend(crown.positions);
    trunk.normals.extend(crown.normals);
    trunk.uvs.extend(crown.uvs);
    trunk.indices.extend(crown.indices.iter().map(|i| i + base));
    trunk.tangents.clear();
    let mesh = renderer.upload_mesh(&trunk);
    (mesh, colored(renderer, [0.15, 0.55, 0.12]))
}

fn instance(x: f32, z: f32) -> FoliageInstanceDesc {
    FoliageInstanceDesc {
        position: Vec3::new(x, 0.0, z),
        rotation: Quat::from_rotation_y(x * 0.7 + z * 0.3),
        scale: 1.0,
    }
}

fn layer(
    renderer: &mut Renderer,
    (mesh, material): (Handle<GpuMesh>, Handle<Material>),
    impostor: Option<FoliageImpostor>,
) -> Handle<GpuFoliage> {
    renderer.create_foliage(&FoliageDesc {
        ground: None,
        layers: vec![FoliageLayerDesc {
            lods: vec![FoliageLodDesc {
                mesh,
                material,
                distance: 500.0,
            }],
            cull_distance: 500.0,
            shadows: false,
            wind_strength: 0.0,
            wind_frequency: 1.0,
            impostor,
            virtual_geometry: None,
            leaf: Default::default(),
        }],
    })
}

fn world_with(camera: Transform, foliage: Handle<GpuFoliage>) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        camera,
        Camera {
            far: 800.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
    world
}

fn covered(p: &[u8; 4]) -> bool {
    p[0] as u32 + p[1] as u32 + p[2] as u32 > 12
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    // Two frames: the first bakes what was asked for.
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The atlas holds every view of the tree, its colour premultiplied by its coverage, and the
/// view from straight above sees the crown's normals pointing up.
#[test]
fn an_atlas_holds_every_view_of_its_mesh() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let settings = ImpostorSettings {
            frames: 8,
            resolution: 64,
            ..Default::default()
        };
        let impostor = renderer.bake_impostor(&[tree], settings);
        let (center, radius) = renderer.impostor(impostor).unwrap().bounds();
        assert!(radius > 2.0 && center.y > 1.5, "{center:?} {radius}");
        // Nothing draws it yet; a frame bakes it.
        let foliage = layer(&mut renderer, tree, None);
        let world = world_with(Transform::from_xyz(0.0, 3.0, 10.0), foliage);
        renderer.render_world(&world).unwrap();
        let [albedo, normal_depth] = renderer.read_impostor_atlas(impostor).unwrap();
        save(&albedo, &format!("impostor_atlas_{tier:?}.png"));
        assert_eq!((albedo.width, albedo.height), (512, 512));
        for j in 0..8 {
            for i in 0..8 {
                let mut cover = 0;
                for y in 0..64 {
                    for x in 0..64 {
                        let p = albedo.pixel(i * 64 + x, j * 64 + y);
                        if p[3] > 128 {
                            cover += 1;
                            // Premultiplied: covered texels carry the crown's green or the
                            // trunk's colour, never the cleared black.
                            assert!(p[1] > 20, "frame ({i}, {j}) texel ({x}, {y}): {p:?}");
                        } else if p[3] == 0 {
                            assert_eq!(&p[..3], &[0, 0, 0], "the background is empty");
                        }
                    }
                }
                assert!(cover > 300, "frame ({i}, {j}) has {cover} texels of tree");
            }
        }
        // Frame (3, 3) or (4, 4) is nearly straight down: the crown's top faces up.
        let mut up = 0;
        let mut total = 0;
        for y in 16..48 {
            for x in 16..48 {
                let (a, n) = (
                    albedo.pixel(4 * 64 + x, 4 * 64 + y),
                    normal_depth.pixel(4 * 64 + x, 4 * 64 + y),
                );
                if a[3] == 255 {
                    total += 1;
                    if n[1] > 160 {
                        up += 1;
                    }
                }
            }
        }
        assert!(up * 2 > total, "{up} of {total} texels face up");
        renderer.destroy_foliage(foliage);
        renderer.destroy_impostor(impostor);
    }
}

/// Drawn at a distance, the impostor covers what its mesh covers and in about its colour.
#[test]
fn an_impostor_looks_like_its_mesh() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    let camera =
        Transform::from_xyz(0.0, 6.0, 14.0).looking_at(Vec3::new(0.0, 3.0, -30.0), Vec3::Y);
    let trees: Vec<FoliageInstanceDesc> = (0..5)
        .map(|i| instance(-12.0 + 6.0 * i as f32, -30.0 - (i % 2) as f32 * 4.0))
        .collect();
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let meshes = layer(&mut renderer, tree, None);
        let far = layer(
            &mut renderer,
            tree,
            Some(FoliageImpostor {
                impostor,
                distance: 1.0,
                fade: 0.0,
            }),
        );
        renderer.set_foliage_patch(meshes, 1, 0, &trees);
        renderer.set_foliage_patch(far, 1, 0, &trees);
        let reference = render(&mut renderer, &world_with(camera, meshes));
        let drawn = render(&mut renderer, &world_with(camera, far));
        save(&reference, &format!("impostor_reference_{tier:?}.png"));
        save(&drawn, &format!("impostor_drawn_{tier:?}.png"));
        let stats = renderer.stats();
        assert_eq!(stats.foliage_impostors, 5, "{stats:?}");
        let pixels = |image: &ImageData| image.rgba8.as_chunks::<4>().0.to_vec();
        let (a, b) = (pixels(&reference), pixels(&drawn));
        let both = a
            .iter()
            .zip(&b)
            .filter(|(a, b)| covered(a) && covered(b))
            .count();
        let either = a
            .iter()
            .zip(&b)
            .filter(|(a, b)| covered(a) || covered(b))
            .count();
        let overlap = both as f64 / either.max(1) as f64;
        assert!(
            overlap > 0.8,
            "the silhouettes overlap {overlap:.3} on {tier:?}"
        );
        let difference: f64 = a
            .iter()
            .zip(&b)
            .filter(|(a, b)| covered(a) && covered(b))
            .map(|(a, b)| (0..3).map(|c| f64::from(a[c].abs_diff(b[c]))).sum::<f64>() / 3.0)
            .sum::<f64>()
            / both.max(1) as f64;
        assert!(
            difference < 30.0,
            "they differ by {difference:.1} on {tier:?}"
        );
        renderer.destroy_foliage(meshes);
        renderer.destroy_foliage(far);
        renderer.destroy_impostor(impostor);
    }
}

/// Where the meshes fade out and the impostors in, every pixel the meshes alone would cover is
/// still covered: the two dithers are each other's complement, so there is no gap.
#[test]
fn the_cross_fade_has_no_gap_against_a_reference() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    // A row of trees going away from the camera through the fade, 24 to 62 m.
    let trees: Vec<FoliageInstanceDesc> = (0..20)
        .map(|i| instance(if i % 2 == 0 { -3.0 } else { 3.0 }, -24.0 - 2.0 * i as f32))
        .collect();
    let camera = Transform::from_xyz(0.0, 3.0, 0.0).looking_at(Vec3::new(0.0, 3.0, -40.0), Vec3::Y);
    let mut settings = renderer.post_settings();
    settings.anti_aliasing = AntiAliasing::None;
    renderer.set_post_settings(settings);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let meshes = layer(&mut renderer, tree, None);
        let faded = layer(
            &mut renderer,
            tree,
            Some(FoliageImpostor {
                impostor,
                distance: 30.0,
                fade: 20.0,
            }),
        );
        renderer.set_foliage_patch(meshes, 1, 0, &trees);
        renderer.set_foliage_patch(faded, 1, 0, &trees);
        let reference = render(&mut renderer, &world_with(camera, meshes));
        let drawn = render(&mut renderer, &world_with(camera, faded));
        save(&reference, &format!("impostor_fade_reference_{tier:?}.png"));
        save(&drawn, &format!("impostor_fade_{tier:?}.png"));
        let stats = renderer.stats();
        // The trees from 30 m out are impostors, fading in until 50 m.
        let far = trees
            .iter()
            .filter(|t| t.position.distance(Vec3::new(0.0, 3.0, 0.0)) > 30.0)
            .count() as u32;
        assert_eq!(stats.foliage_impostors, far, "{stats:?}");
        let pixels = |image: &ImageData| image.rgba8.as_chunks::<4>().0.to_vec();
        let (a, b) = (pixels(&reference), pixels(&drawn));
        let reference_cover = a.iter().filter(|p| covered(p)).count();
        let gaps = a
            .iter()
            .zip(&b)
            .filter(|(a, b)| covered(a) && !covered(b))
            .count();
        assert!(reference_cover > 2000, "{reference_cover}");
        assert!(
            (gaps as f64) < reference_cover as f64 * 0.04,
            "{gaps} of {reference_cover} pixels open up in the cross-fade on {tier:?}"
        );
        renderer.destroy_foliage(meshes);
        renderer.destroy_foliage(faded);
        renderer.destroy_impostor(impostor);
    }
}

/// A layer without an impostor, and one whose impostor starts past its cull distance, draw
/// the same pixels: nothing changes for foliage that does not use one.
#[test]
fn a_layer_without_impostors_renders_unchanged() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    let trees: Vec<FoliageInstanceDesc> = (0..30)
        .map(|i| instance(-15.0 + (i % 6) as f32 * 6.0, -10.0 - (i / 6) as f32 * 9.0))
        .collect();
    let camera =
        Transform::from_xyz(0.0, 8.0, 10.0).looking_at(Vec3::new(0.0, 2.0, -30.0), Vec3::Y);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let plain = layer(&mut renderer, tree, None);
        let unused = layer(
            &mut renderer,
            tree,
            Some(FoliageImpostor {
                impostor,
                distance: 600.0,
                fade: 10.0,
            }),
        );
        renderer.set_foliage_patch(plain, 1, 0, &trees);
        renderer.set_foliage_patch(unused, 1, 0, &trees);
        let a = render(&mut renderer, &world_with(camera, plain));
        let b = render(&mut renderer, &world_with(camera, unused));
        assert_eq!(renderer.stats().foliage_impostors, 0);
        assert_eq!(a.rgba8, b.rgba8, "on {tier:?}");
        renderer.destroy_foliage(plain);
        renderer.destroy_foliage(unused);
        renderer.destroy_impostor(impostor);
    }
}

/// A wood many trees deep is the same picture over the pre-pass's depth as without it: an
/// impostor hidden behind another is dropped before it is lit, and nothing else is.
#[test]
fn a_deep_wood_is_the_same_over_the_pre_pass_depth() {
    let wood: Vec<FoliageInstanceDesc> = (0..1_600)
        .map(|i| {
            let (x, z) = ((i % 40) as f32 * 5.0 - 100.0, (i / 40) as f32 * -5.0 - 30.0);
            instance(
                x + ((i * 7) % 5) as f32 * 0.6,
                z - ((i * 3) % 5) as f32 * 0.6,
            )
        })
        .collect();
    let camera =
        Transform::from_xyz(0.0, 25.0, 0.0).looking_at(Vec3::new(0.0, 0.0, -70.0), Vec3::Y);
    let shot = |reuse: bool| {
        let mut renderer = headless_renderer()?;
        if renderer.info().tier != Tier::Full {
            eprintln!("skipping: only the Full tier draws over the pre-pass's depth");
            return None;
        }
        // Temporal anti-aliasing has a pre-pass to draw over.
        let mut settings = renderer.post_settings();
        settings.anti_aliasing = AntiAliasing::Taa;
        renderer.set_post_settings(settings);
        renderer.set_depth_reuse(reuse);
        let tree = tree(&mut renderer);
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let foliage = layer(
            &mut renderer,
            tree,
            Some(FoliageImpostor {
                impostor,
                distance: 40.0,
                fade: 10.0,
            }),
        );
        // The farthest rows first, so what is drawn first is what is hidden last.
        for (k, patch) in wood.chunks(200).enumerate() {
            renderer.set_foliage_patch(foliage, 7 - k as u64, 0, patch);
        }
        let image = render(&mut renderer, &world_with(camera, foliage));
        let stats = renderer.stats();
        assert_eq!(stats.depth_reused, reuse, "{stats:?}");
        assert!(stats.foliage_impostors > 500, "{stats:?}");
        save(&image, &format!("impostor_deep_wood_{reuse}.png"));
        Some(image)
    };
    let Some(before) = shot(false) else {
        return;
    };
    let after = shot(true).unwrap();
    let pixels = |image: &ImageData| image.rgba8.as_chunks::<4>().0.to_vec();
    let (before, after) = (pixels(&before), pixels(&after));
    assert!(before.iter().filter(|p| covered(p)).count() > 20_000);
    let changed = before
        .iter()
        .zip(&after)
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
        .count();
    assert!(
        changed * 1000 <= before.len(),
        "{changed} of {} pixels changed",
        before.len()
    );
}

/// Ten thousand trees over a square kilometre: the far ones are one quad each, drawn in one
/// instanced draw, and only the near ones are meshes.
#[test]
fn thousands_of_trees_stay_inside_the_draw_budget() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    let forest: Vec<FoliageInstanceDesc> = (0..10_000)
        .map(|i| {
            let (x, z) = ((i % 100) as f32 * 10.0 - 500.0, (i / 100) as f32 * -10.0);
            instance(x + ((i * 7) % 5) as f32, z - ((i * 3) % 5) as f32)
        })
        .collect();
    let camera =
        Transform::from_xyz(0.0, 30.0, 20.0).looking_at(Vec3::new(0.0, 0.0, -300.0), Vec3::Y);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let foliage = layer(
            &mut renderer,
            tree,
            Some(FoliageImpostor {
                impostor,
                distance: 80.0,
                fade: 20.0,
            }),
        );
        for (k, patch) in forest.chunks(500).enumerate() {
            renderer.set_foliage_patch(foliage, k as u64, 0, patch);
        }
        let image = render(&mut renderer, &world_with(camera, foliage));
        save(&image, &format!("impostor_forest_{tier:?}.png"));
        let stats = renderer.stats();
        assert!(stats.foliage_impostors > 1000, "{stats:?}");
        if tier == Tier::Downlevel {
            // The meshes drawn are those within 100 m in view.
            assert!(stats.foliage_instances < 600, "{stats:?}");
        }
        assert!(
            image
                .rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| covered(p))
                .count()
                > 10_000
        );
        renderer.destroy_foliage(foliage);
        renderer.destroy_impostor(impostor);
    }
}

/// An impostor of a mesh is reusable for any mesh, not foliage only: a cube's atlas is a
/// square from every side view.
#[test]
fn any_mesh_bakes_an_impostor() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let cube = renderer.upload_mesh(&MeshData::cube(2.0));
    let red = colored(&mut renderer, [0.8, 0.1, 0.1]);
    let impostor = renderer.bake_impostor(
        &[(cube, red)],
        ImpostorSettings {
            frames: 4,
            resolution: 32,
            hemisphere: false,
            roughness: 0.5,
            occlusion: 0.0,
        },
    );
    let _: &GpuImpostor = renderer.impostor(impostor).unwrap();
    let foliage = layer(&mut renderer, (cube, red), None);
    renderer
        .render_world(&world_with(Transform::from_xyz(0.0, 0.0, 5.0), foliage))
        .unwrap();
    let [albedo, _] = renderer.read_impostor_atlas(impostor).unwrap();
    assert_eq!(albedo.width, 128);
    // The whole octahedron: the bottom corner frame looks up from below and still sees it.
    let p = albedo.pixel(16, 16);
    assert!(p[3] == 255 && p[0] > 100, "{p:?}");
}

/// A row of trees as models (Phase 51g's `MeshImpostor`), each the tree's mesh with `impostor`
/// beside it or none, over `ground` where there is one.
fn model_world(
    camera: Transform,
    tree: (Handle<GpuMesh>, Handle<Material>),
    trees: &[FoliageInstanceDesc],
    impostor: Option<MeshImpostor>,
    ground: Option<(Handle<GpuMesh>, Handle<Material>)>,
    shadows: bool,
) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        camera,
        Camera {
            far: 800.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight {
            shadows,
            ..Default::default()
        },
    ));
    for t in trees {
        let entity = world.spawn_bundle((
            Transform {
                translation: t.position,
                rotation: t.rotation,
                scale: Vec3::splat(t.scale),
            },
            MeshRenderer {
                mesh: tree.0,
                material: tree.1,
            },
        ));
        if let Some(impostor) = impostor {
            world.insert(entity, impostor).unwrap();
        }
    }
    if let Some((mesh, material)) = ground {
        world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    }
    world
}

/// Phase 51g for any model: a row of trees drawn as models goes over to the tree's impostor
/// between 30 and 50 m without opening a gap against the meshes alone, every one past 30 m is
/// drawn in one instanced draw, and on both tiers.
#[test]
fn a_model_crosses_to_its_impostor_without_a_gap() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    let trees: Vec<FoliageInstanceDesc> = (0..20)
        .map(|i| instance(if i % 2 == 0 { -3.0 } else { 3.0 }, -24.0 - 2.0 * i as f32))
        .collect();
    let camera = Transform::from_xyz(0.0, 3.0, 0.0).looking_at(Vec3::new(0.0, 3.0, -40.0), Vec3::Y);
    let mut settings = renderer.post_settings();
    settings.anti_aliasing = AntiAliasing::None;
    renderer.set_post_settings(settings);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let faded = MeshImpostor {
            impostor,
            distance: 30.0,
            fade: 20.0,
            shadows: false,
        };
        let reference = render(
            &mut renderer,
            &model_world(camera, tree, &trees, None, None, false),
        );
        let drawn = render(
            &mut renderer,
            &model_world(camera, tree, &trees, Some(faded), None, false),
        );
        save(
            &reference,
            &format!("model_impostor_reference_{tier:?}.png"),
        );
        save(&drawn, &format!("model_impostor_{tier:?}.png"));
        let stats = renderer.stats();
        let far = trees
            .iter()
            .filter(|t| t.position.distance(Vec3::new(0.0, 3.0, 0.0)) > 30.0)
            .count() as u32;
        assert_eq!(stats.impostor_instances, far, "{stats:?}");
        let pixels = |image: &ImageData| image.rgba8.as_chunks::<4>().0.to_vec();
        let (a, b) = (pixels(&reference), pixels(&drawn));
        let reference_cover = a.iter().filter(|p| covered(p)).count();
        let gaps = a
            .iter()
            .zip(&b)
            .filter(|(a, b)| covered(a) && !covered(b))
            .count();
        assert!(reference_cover > 2000, "{reference_cover}");
        assert!(
            (gaps as f64) < reference_cover as f64 * 0.04,
            "{gaps} of {reference_cover} pixels open up in the cross-fade on {tier:?}"
        );
        renderer.destroy_impostor(impostor);
    }
}

/// A model whose impostor starts farther than anything in the scene draws exactly the pixels it
/// drew without one.
#[test]
fn a_model_without_an_impostor_in_reach_renders_unchanged() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    let trees: Vec<FoliageInstanceDesc> = (0..30)
        .map(|i| instance(-15.0 + (i % 6) as f32 * 6.0, -10.0 - (i / 6) as f32 * 9.0))
        .collect();
    let camera =
        Transform::from_xyz(0.0, 8.0, 10.0).looking_at(Vec3::new(0.0, 2.0, -30.0), Vec3::Y);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let unused = MeshImpostor {
            impostor,
            distance: 600.0,
            fade: 10.0,
            shadows: true,
        };
        let a = render(
            &mut renderer,
            &model_world(camera, tree, &trees, None, None, true),
        );
        let b = render(
            &mut renderer,
            &model_world(camera, tree, &trees, Some(unused), None, true),
        );
        assert_eq!(renderer.stats().impostor_instances, 0);
        assert_eq!(a.rgba8, b.rgba8, "on {tier:?}");
        renderer.destroy_impostor(impostor);
    }
}

/// Past its fade a model is its impostor alone, and the impostor casts the shadow: on the
/// ground by a far tree there is a shadow where it casts and none where it does not, about as
/// large as the mesh's own.
#[test]
fn an_impostor_casts_the_shadow_its_mesh_would() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let tree = tree(&mut renderer);
    let ground = (
        renderer.upload_mesh(&MeshData::plane(80.0, 1.0)),
        colored(&mut renderer, [0.7, 0.7, 0.7]),
    );
    let trees = [instance(0.0, -16.0)];
    let camera = Transform::from_xyz(0.0, 9.0, 0.0).looking_at(Vec3::new(0.0, 0.0, -18.0), Vec3::Y);
    for &tier in tiers(&renderer) {
        renderer.set_tier(tier).unwrap();
        let impostor = renderer.bake_impostor(&[tree], ImpostorSettings::default());
        let far = |shadows| MeshImpostor {
            impostor,
            distance: 4.0,
            fade: 2.0,
            shadows,
        };
        let world = |impostor: Option<MeshImpostor>| {
            model_world(camera, tree, &trees, impostor, Some(ground), true)
        };
        let mesh = render(&mut renderer, &world(None));
        let casting = render(&mut renderer, &world(Some(far(true))));
        let stats = renderer.stats();
        assert_eq!(stats.impostor_instances, 1, "{stats:?}");
        assert!(stats.impostor_shadow_instances >= 1, "{stats:?}");
        let silent = render(&mut renderer, &world(Some(far(false))));
        save(&mesh, &format!("impostor_shadow_mesh_{tier:?}.png"));
        save(&casting, &format!("impostor_shadow_{tier:?}.png"));
        save(&silent, &format!("impostor_shadow_none_{tier:?}.png"));
        // The ground pixels a shadow darkens: darker than with no caster at all by a margin.
        let shadowed = |image: &ImageData| {
            image
                .rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .zip(silent.rgba8.as_chunks::<4>().0)
                .filter(|(p, q)| u32::from(q[1]) > u32::from(p[1]) + 20)
                .count()
        };
        let (by_mesh, by_impostor) = (shadowed(&mesh), shadowed(&casting));
        assert!(
            by_mesh > 300,
            "the mesh casts a shadow on {tier:?}: {by_mesh}"
        );
        assert!(
            (by_impostor as f64) > by_mesh as f64 * 0.6
                && (by_impostor as f64) < by_mesh as f64 * 1.4,
            "the impostor's shadow ({by_impostor} pixels) is about the mesh's ({by_mesh}) on {tier:?}"
        );
        renderer.destroy_impostor(impostor);
    }
}

/// Phase 57f: the tool job's impostor bake (`ackee_bake::impostor`) lays its atlas out as the
/// renderer does -- the same direction for every frame and the same axes -- and an atlas it
/// bakes of the tree is the one the renderer draws: the same silhouette in every frame to
/// within a texel along its edge, and the same colour, normals and depth where both cover.
/// Given to the renderer, it draws, and its top level reads back as it was written.
#[test]
fn a_job_baked_atlas_is_the_drawn_one() {
    use ackee_bake::impostor::{ImpostorLayout, ImpostorMaterial, ImpostorMesh, ImpostorSource};
    for hemisphere in [true, false] {
        let job = ImpostorLayout {
            frames: 5,
            resolution: 16,
            hemisphere,
        };
        let drawn = ImpostorSettings {
            frames: 5,
            resolution: 16,
            hemisphere,
            ..Default::default()
        };
        for j in 0..5 {
            for i in 0..5 {
                let (a, b) = (job.frame_direction(i, j), drawn.frame_direction(i, j));
                assert_eq!(a, b, "frame ({i}, {j})");
                assert_eq!(
                    ackee_bake::impostor::view_axes(a),
                    ackee_render::view_axes(b)
                );
            }
        }
    }
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The test tree, as a mesh the renderer draws and as the job's source.
    let mut mesh = MeshData::cube(1.0);
    for p in &mut mesh.positions {
        *p = [p[0] * 0.5, (p[1] + 0.5) * 3.0, p[2] * 0.5];
    }
    let mut crown = MeshData::sphere(1.6, 16, 10);
    for p in &mut crown.positions {
        *p = [p[0] + 0.4, p[1] + 4.0, p[2]];
    }
    let base = mesh.positions.len() as u32;
    mesh.positions.extend(crown.positions);
    mesh.normals.extend(crown.normals);
    mesh.uvs.extend(crown.uvs);
    mesh.indices.extend(crown.indices.iter().map(|i| i + base));
    mesh.tangents.clear();
    let colour = [0.15, 0.55, 0.12];
    let tree = (renderer.upload_mesh(&mesh), colored(&mut renderer, colour));
    let source = ImpostorSource {
        meshes: vec![ImpostorMesh {
            positions: mesh.positions.iter().map(|&p| p.into()).collect(),
            normals: mesh.normals.iter().map(|&n| n.into()).collect(),
            uvs: mesh.uvs.iter().map(|&uv| uv.into()).collect(),
            indices: mesh.indices.clone(),
            material: 0,
        }],
        materials: vec![ImpostorMaterial {
            base_color: [colour[0], colour[1], colour[2], 1.0],
            ..Default::default()
        }],
    };
    let settings = ImpostorSettings {
        frames: 8,
        resolution: 64,
        ..Default::default()
    };
    let layout = ImpostorLayout {
        frames: 8,
        resolution: 64,
        hemisphere: true,
    };
    let baked = ackee_bake::impostor::bake_impostor(&source, layout);
    let drawn_handle = renderer.bake_impostor(&[tree], settings);
    let (center, radius) = renderer.impostor(drawn_handle).unwrap().bounds();
    assert!((center - baked.center).length() < 1e-5 && (radius - baked.radius).abs() < 1e-5);
    let uploaded = renderer
        .impostor_from_atlas(
            settings,
            (baked.center, baked.radius),
            &baked.albedo,
            &baked.normal_depth,
        )
        .unwrap();
    assert!(
        renderer
            .impostor_from_atlas(settings, (center, radius), &[0; 16], &[0; 16])
            .is_err(),
        "an atlas of the wrong size is refused"
    );
    let foliage = layer(&mut renderer, tree, None);
    let world = world_with(Transform::from_xyz(0.0, 3.0, 10.0), foliage);
    renderer.render_world(&world).unwrap();
    let [albedo, normal_depth] = renderer.read_impostor_atlas(drawn_handle).unwrap();
    let (mut either, mut differ, mut both, mut far) = (0, 0, 0, 0);
    for t in 0..albedo.rgba8.len() / 4 {
        let (a, b) = (
            &albedo.rgba8[4 * t..4 * t + 4],
            &baked.albedo[4 * t..4 * t + 4],
        );
        let (n, m) = (
            &normal_depth.rgba8[4 * t..4 * t + 4],
            &baked.normal_depth[4 * t..4 * t + 4],
        );
        match (a[3] != 0, b[3] != 0) {
            (false, false) => continue,
            (true, true) => {}
            _ => {
                either += 1;
                differ += 1;
                continue;
            }
        }
        either += 1;
        both += 1;
        let worst = (0..3)
            .map(|k| a[k].abs_diff(b[k]))
            .chain((0..4).map(|k| n[k].abs_diff(m[k])))
            .max()
            .unwrap();
        if worst > 3 {
            far += 1;
        }
    }
    eprintln!(
        "job-baked against drawn: {either} texels covered by either, {differ} by one only, \
         {far} of {both} more than 3 steps apart"
    );
    assert!(
        differ * 100 < either * 2,
        "the silhouettes differ by {differ} of {either}"
    );
    assert!(far * 100 < both, "{far} of {both} texels are far apart");
    // The uploaded atlas reads back as written, and draws.
    let [up_albedo, up_normal] = renderer.read_impostor_atlas(uploaded).unwrap();
    assert!(up_albedo.rgba8 == baked.albedo && up_normal.rgba8 == baked.normal_depth);
    renderer.destroy_foliage(foliage);
    renderer.destroy_impostor(drawn_handle);
    renderer.destroy_impostor(uploaded);
}

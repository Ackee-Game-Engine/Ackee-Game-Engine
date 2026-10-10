//! Octahedral impostors (Phase 51g): baked by rendering any mesh, drawn as one quad an
//! instance on both tiers, cross-faded with a foliage layer's last level of detail.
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
    ImpostorSettings, Material, MaterialDesc, RenderError, Renderer, Tier,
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

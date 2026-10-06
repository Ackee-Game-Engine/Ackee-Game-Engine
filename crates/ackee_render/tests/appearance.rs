//! The appearance override (ADR 0070): an entity and its subtree drawn with their own
//! materials under a tint, at an opacity kept by an ordered dither in the opaque passes.
//!
//! What is checked: a plain override is no override, byte for byte; the tint is the colour a
//! material of that colour would have drawn; the nearest override wins down a hierarchy; the
//! opacity keeps its share of the pixels, its shadow thins with it and none is nothing at all;
//! a skinned model takes it; the ink rings a dithered surface rather than each of its gaps; a
//! temporal filter resolves the dither into a see-through surface. On both tiers. Skips
//! (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is
//! set; `WGPU_BACKEND=dx12` runs it on Direct3D 12.

use ackee_asset::test_human::{TestHumanOptions, test_human};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Appearance, Camera, DirectionalLight, Exposure, MaterialDesc, MaterialTemplate,
    MeshPart, MeshParts, MeshRenderer, OutlineSettings, PostSettings, RenderError, Renderer,
    SkinnedMeshRenderer, Tier, ToonSettings,
};
use ackee_scene::Transform;
use ackee_scene::hierarchy::{propagate_transforms, set_parent};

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
            // Linear light in the pixels: no curve, no bloom, a fixed exposure.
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

fn luma(pixel: [u8; 4]) -> u32 {
    u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2])
}

/// The camera straight down from 12 m with a 90-degree lens: 12 m either side of the middle.
fn top_camera(world: &mut World) {
    world.spawn_bundle((
        Transform::from_xyz(0.0, 12.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 90f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
}

/// The pixel a point of the floor (y = 0) lands on under `top_camera`.
fn floor_pixel(x: f32, z: f32) -> (u32, u32) {
    let per_metre = (SIZE / 2) as f32 / 12.0;
    let half = (SIZE / 2) as f32;
    ((half + x * per_metre) as u32, (half + z * per_metre) as u32)
}

/// Pixels of two frames that differ at all, and the largest difference in any channel.
fn compare(a: &ImageData, b: &ImageData) -> (usize, u8) {
    let (a, b) = (a.rgba8.as_chunks::<4>().0, b.rgba8.as_chunks::<4>().0);
    let mut differing = 0;
    let mut worst = 0;
    for (p, q) in a.iter().zip(b) {
        let delta = (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap_or(0);
        if delta > 0 {
            differing += 1;
        }
        worst = worst.max(delta);
    }
    (differing, worst)
}

/// A lit grey floor under a low sun with shadows, and a 2 m block on it whose shadow falls to
/// the -X, -Z side. Returns the block.
fn lit_stage(renderer: &mut Renderer, world: &mut World) -> Entity {
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    top_camera(world);
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.6, -0.5, -0.3), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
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
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0).with_scale(Vec3::splat(2.0)),
        MeshRenderer {
            mesh: cube,
            material: grey,
        },
    ))
}

/// An unlit block of `colour` 4 m across over the black clear colour, seen from above.
fn unlit_block(renderer: &mut Renderer, world: &mut World, colour: [f32; 3]) -> Entity {
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [colour[0], colour[1], colour[2], 1.0],
        ..Default::default()
    });
    top_camera(world);
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(4.0, 0.2, 4.0)),
        MeshRenderer {
            mesh: cube,
            material,
        },
    ))
}

/// The pixels well inside the 4 m block of `unlit_block`.
fn block_interior() -> impl Iterator<Item = (u32, u32)> {
    let (x0, y0) = floor_pixel(-1.6, -1.6);
    let (x1, y1) = floor_pixel(1.6, 1.6);
    (y0..y1).flat_map(move |y| (x0..x1).map(move |x| (x, y)))
}

#[test]
fn a_plain_override_draws_the_frame_without_one() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = World::new();
        let block = lit_stage(&mut renderer, &mut world);
        let without = render(&mut renderer, &world);
        let _ = world.insert(block, Appearance::PLAIN);
        let with = render(&mut renderer, &world);
        assert!(
            with.rgba8 == without.rgba8,
            "{tier:?}: a plain override is no override, byte for byte"
        );
    }
}

#[test]
fn the_tint_is_the_colour_a_material_of_that_colour_draws() {
    let _guard = gpu_lock();
    let base = [0.8, 0.4, 0.2];
    // (tint, the base colour it should come out as)
    let cases = [
        // A plain multiply.
        ([0.5, 1.0, 0.5, 0.0], [0.4, 0.4, 0.1]),
        // Replaced entirely by the tint's colour.
        ([0.0, 1.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        // Half and half: mix(base * tint, tint, 0.5).
        ([0.5, 0.5, 1.0, 0.5], [0.45, 0.35, 0.6]),
    ];
    for tier in TIERS {
        for (tint, expected) in cases {
            let Some(mut renderer) = headless_renderer(tier) else {
                continue;
            };
            let mut world = World::new();
            let block = unlit_block(&mut renderer, &mut world, base);
            let _ = world.insert(
                block,
                Appearance {
                    tint,
                    ..Appearance::PLAIN
                },
            );
            let tinted = render(&mut renderer, &world);
            let mut reference = World::new();
            unlit_block(&mut renderer, &mut reference, expected);
            let painted = render(&mut renderer, &reference);
            let (differing, worst) = compare(&tinted, &painted);
            let (cx, cy) = floor_pixel(0.0, 0.0);
            assert!(
                worst <= 1,
                "{tier:?} {tint:?}: the tinted block is the block painted {expected:?} \
                 ({differing} pixels differ, by up to {worst}; the middle {:?} against {:?})",
                tinted.pixel(cx, cy),
                painted.pixel(cx, cy),
            );
        }
    }
}

#[test]
fn the_nearest_override_down_the_hierarchy_wins() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = World::new();
        let block = unlit_block(&mut renderer, &mut world, [1.0, 1.0, 1.0]);
        let group = world.spawn_bundle((
            Transform::default(),
            Appearance {
                tint: [1.0, 0.0, 0.0, 0.0],
                ..Appearance::PLAIN
            },
        ));
        set_parent(&mut world, block, Some(group), false).unwrap();
        propagate_transforms(&mut world);
        let (cx, cy) = floor_pixel(0.0, 0.0);
        let red = render(&mut renderer, &world).pixel(cx, cy);
        assert!(
            red[0] > 200 && red[1] < 10 && red[2] < 10,
            "{tier:?}: the group's tint reaches the block under it: {red:?}"
        );
        // The block's own plain override is nearer than the group's.
        let _ = world.insert(block, Appearance::PLAIN);
        let white = render(&mut renderer, &world).pixel(cx, cy);
        assert!(
            white[0] > 200 && white[1] > 200 && white[2] > 200,
            "{tier:?}: a plain override under a tinted group draws plain: {white:?}"
        );
    }
}

#[test]
fn the_opacity_keeps_its_share_of_the_pixels() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = World::new();
        let block = unlit_block(&mut renderer, &mut world, [1.0, 1.0, 1.0]);
        let kept = |image: &ImageData| {
            let total = block_interior().count();
            let lit = block_interior()
                .filter(|&(x, y)| luma(image.pixel(x, y)) > 300)
                .count();
            lit as f64 / total as f64
        };
        let whole = render(&mut renderer, &world);
        assert!(kept(&whole) > 0.99, "{tier:?}: the block is whole");
        let mut frames = Vec::new();
        for (opacity, dither) in [(0.5, 0), (0.25, 0), (0.75, 0), (0.5, 1)] {
            let _ = world.insert(
                block,
                Appearance {
                    opacity,
                    dither,
                    ..Appearance::PLAIN
                },
            );
            let image = render(&mut renderer, &world);
            let share = kept(&image);
            assert!(
                (share - f64::from(opacity)).abs() < 0.05,
                "{tier:?}: opacity {opacity} keeps {share} of the block's pixels"
            );
            frames.push(image);
        }
        // Another dither offset keeps another half of the cells.
        assert!(
            frames[0].rgba8 != frames[3].rgba8,
            "{tier:?}: a different dither offset keeps different cells"
        );
    }
}

#[test]
fn nothing_is_drawn_or_cast_at_no_opacity() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut without = World::new();
        let block = lit_stage(&mut renderer, &mut without);
        let _ = without.despawn(block);
        let empty = render(&mut renderer, &without);
        let mut world = World::new();
        let block = lit_stage(&mut renderer, &mut world);
        let _ = world.insert(
            block,
            Appearance {
                opacity: 0.0,
                ..Appearance::PLAIN
            },
        );
        let gone = render(&mut renderer, &world);
        assert!(
            gone.rgba8 == empty.rgba8,
            "{tier:?}: at no opacity the block and its shadow are not there"
        );
    }
}

#[test]
fn the_shadow_thins_with_the_opacity() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = World::new();
        let block = lit_stage(&mut renderer, &mut world);
        // A patch of floor in the block's shadow, averaged over whole dither cells.
        let (x0, y0) = floor_pixel(-3.0, -1.2);
        let patch = |image: &ImageData| {
            let mut sum = 0u32;
            for y in y0..y0 + 4 {
                for x in x0..x0 + 4 {
                    sum += luma(image.pixel(x, y));
                }
            }
            f64::from(sum) / 16.0
        };
        let mut shade = Vec::new();
        for opacity in [1.0, 0.5, 0.0] {
            let _ = world.insert(
                block,
                Appearance {
                    opacity,
                    ..Appearance::PLAIN
                },
            );
            shade.push(patch(&render(&mut renderer, &world)));
        }
        let (full, half, none) = (shade[0], shade[1], shade[2]);
        assert!(
            full + 20.0 < half && half + 20.0 < none,
            "{tier:?}: the shadow is lighter as the block fades: whole {full}, half {half}, \
             none {none}"
        );
    }
}

#[test]
fn a_skinned_model_takes_the_override() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let model = test_human(TestHumanOptions::default());
        let flat = |colour: [f32; 4]| MaterialDesc {
            template: MaterialTemplate::Unlit,
            base_color: colour,
            ..Default::default()
        };
        let material = renderer.create_material(flat([0.9, 0.3, 0.3, 1.0]));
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
            Transform::from_xyz(0.0, 1.0, 3.5).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
            Camera {
                fov_y_radians: 45f32.to_radians(),
                near: 0.05,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        let figure = world.spawn_bundle((
            Transform::default(),
            SkinnedMeshRenderer {
                mesh,
                material,
                joints: skeleton.palette(&skeleton.rest_pose()),
            },
            parts,
        ));
        let drawn = |image: &ImageData| {
            image
                .rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| luma(**p) > 0)
                .count()
        };
        let plain = render(&mut renderer, &world);
        let body = drawn(&plain);
        assert!(
            body > 200,
            "{tier:?}: the figure is in the frame ({body} pixels)"
        );
        // Washed entirely green: every pixel of it is the tint.
        let _ = world.insert(
            figure,
            Appearance {
                tint: [0.0, 1.0, 0.0, 1.0],
                ..Appearance::PLAIN
            },
        );
        let green = render(&mut renderer, &world);
        let off = green
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| luma(**p) > 0 && !(p[0] < 3 && p[1] > 250 && p[2] < 3))
            .count();
        assert_eq!(
            off, 0,
            "{tier:?}: every pixel of the tinted figure is green"
        );
        // And half of it at half opacity.
        let _ = world.insert(
            figure,
            Appearance {
                opacity: 0.5,
                ..Appearance::PLAIN
            },
        );
        let half = drawn(&render(&mut renderer, &world)) as f64 / body as f64;
        assert!(
            (half - 0.5).abs() < 0.08,
            "{tier:?}: half opacity keeps half of the figure: {half}"
        );
    }
}

/// Whether a pixel is the red test ink.
fn inked(pixel: [u8; 4]) -> bool {
    pixel[0] > 120 && pixel[1] < 60 && pixel[2] < 60
}

#[test]
fn the_ink_rings_a_dithered_surface_and_not_its_gaps() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = World::new();
        // A green block on a lit grey floor, both lit, the block 2 m up so its gaps show floor
        // a long way behind it.
        let block = unlit_block(&mut renderer, &mut world, [0.1, 0.8, 0.1]);
        let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
        let grey = renderer.create_material(MaterialDesc {
            template: MaterialTemplate::Unlit,
            base_color: [0.4, 0.4, 0.4, 1.0],
            ..Default::default()
        });
        world.spawn_bundle((
            Transform::from_xyz(0.0, -3.0, 0.0),
            MeshRenderer {
                mesh: floor,
                material: grey,
            },
        ));
        renderer.set_outline(Some(OutlineSettings {
            thickness: 20.0,
            color: [1.0, 0.0, 0.0],
            fade_start: 100.0,
            fade_end: 200.0,
            ..Default::default()
        }));
        render(&mut renderer, &world);
        let whole = render(&mut renderer, &world);
        let ink_inside = |image: &ImageData| {
            block_interior()
                .filter(|&(x, y)| inked(image.pixel(x, y)))
                .count() as f64
                / block_interior().count() as f64
        };
        let ink_on_edge = |image: &ImageData| {
            // The block's -Z edge, along its middle half: inked on one of the rows around it.
            let (x0, y) = floor_pixel(-1.0, -2.0);
            let (x1, _) = floor_pixel(1.0, -2.0);
            (x0..x1)
                .filter(|&x| (y.saturating_sub(2)..y + 3).any(|y| inked(image.pixel(x, y))))
                .count() as f64
                / (x1 - x0) as f64
        };
        assert!(
            ink_inside(&whole) < 0.01,
            "{tier:?}: a whole block's face has no ink"
        );
        assert!(
            ink_on_edge(&whole) > 0.9,
            "{tier:?}: a whole block is ringed"
        );
        let _ = world.insert(
            block,
            Appearance {
                opacity: 0.65,
                ..Appearance::PLAIN
            },
        );
        render(&mut renderer, &world);
        let dithered = render(&mut renderer, &world);
        let inside = ink_inside(&dithered);
        assert!(
            inside < 0.03,
            "{tier:?}: the dithered block's gaps are not each inked: {inside} of its face is ink"
        );
        let edge = ink_on_edge(&dithered);
        assert!(
            edge > 0.8,
            "{tier:?}: the dithered block is still ringed: {edge}"
        );
    }
}

#[test]
fn toon_shading_shades_the_tinted_colour() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        renderer.set_toon(Some(ToonSettings {
            bands: 2,
            softness: 0.0,
            rim: 0.0,
            specular: 0.0,
            ..Default::default()
        }));
        let scene = |renderer: &mut Renderer, colour: [f32; 4], tint: Option<[f32; 4]>| {
            let sphere = renderer.upload_mesh(&MeshData::sphere(3.0, 48, 32));
            let material = renderer.create_material(MaterialDesc {
                base_color: colour,
                roughness: 0.9,
                toon: true,
                ..Default::default()
            });
            let mut world = World::new();
            top_camera(&mut world);
            world.spawn_bundle((
                Transform::default().looking_to(Vec3::new(-0.6, -0.5, -0.3), Vec3::Y),
                DirectionalLight {
                    intensity: 3.0,
                    shadows: false,
                    ..Default::default()
                },
            ));
            let ball = world.spawn_bundle((
                Transform::default(),
                MeshRenderer {
                    mesh: sphere,
                    material,
                },
            ));
            if let Some(tint) = tint {
                let _ = world.insert(
                    ball,
                    Appearance {
                        tint,
                        ..Appearance::PLAIN
                    },
                );
            }
            render(renderer, &world)
        };
        let tinted = scene(
            &mut renderer,
            [0.8, 0.8, 0.8, 1.0],
            Some([0.5, 0.75, 1.0, 0.0]),
        );
        let painted = scene(&mut renderer, [0.4, 0.6, 0.8, 1.0], None);
        let (differing, worst) = compare(&tinted, &painted);
        assert!(
            worst <= 1,
            "{tier:?}: the tinted toon ball is the toon ball painted the tinted colour \
             ({differing} pixels differ, by up to {worst})"
        );
    }
}

#[test]
fn a_temporal_filter_resolves_the_dither_into_a_see_through_surface() {
    let _guard = gpu_lock();
    for tier in TIERS {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            tonemapping: false,
            exposure: Exposure::Manual(1.0),
            anti_aliasing: AntiAliasing::Taa,
            ..Default::default()
        });
        let mut world = World::new();
        let block = unlit_block(&mut renderer, &mut world, [1.0, 1.0, 1.0]);
        let _ = world.insert(
            block,
            Appearance {
                opacity: 0.5,
                ..Appearance::PLAIN
            },
        );
        let mut image = render(&mut renderer, &world);
        for _ in 0..47 {
            image = render(&mut renderer, &world);
        }
        // Without a filter each pixel is white or black; resolved, the face is a grey between.
        let values: Vec<u32> = block_interior()
            .map(|(x, y)| luma(image.pixel(x, y)))
            .collect();
        let between = values.iter().filter(|&&v| (120..640).contains(&v)).count();
        let share = between as f64 / values.len() as f64;
        assert!(
            share > 0.9,
            "{tier:?}: the filter resolves the dithered face into grey: {share} of it is \
             between black and white"
        );
    }
}

/// A sphere of enough triangles for a cluster DAG, as `virtual_geometry.rs` builds one.
fn virtual_sphere() -> ackee_geometry::Mesh {
    let (rings, segments) = (48usize, 64usize);
    let mut mesh = ackee_geometry::Mesh::default();
    for ring in 0..=rings {
        let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
        for segment in 0..segments {
            let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
            let normal = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
            mesh.vertices.push(ackee_geometry::Vertex {
                position: (normal * 3.0).to_array(),
                normal: normal.to_array(),
                uv: [segment as f32 / segments as f32, ring as f32 / rings as f32],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [0.0, 0.0],
            });
        }
    }
    let row = segments as u32;
    for ring in 0..rings as u32 {
        for segment in 0..row {
            let next = (segment + 1) % row;
            let (a, b) = (ring * row + segment, ring * row + next);
            let (c, d) = ((ring + 1) * row + segment, (ring + 1) * row + next);
            mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
        }
    }
    mesh
}

/// A virtual model (Full tier only: Downlevel draws a virtual model's proxy, an ordinary mesh)
/// takes the tint and the dither, and at no opacity is not there.
#[test]
fn a_virtual_model_takes_the_override() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    renderer.set_deterministic_streaming(true);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/appearance_virtual");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dag = ackee_geometry::build(&[ackee_geometry::Part {
        mesh: virtual_sphere(),
        material: 0,
    }])
    .expect("a DAG");
    let asset = dir.join("ball.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    let Some(ball) = renderer.upload_virtual_mesh(&asset, &header, Vec::new(), None) else {
        eprintln!("skipping: this renderer takes no virtual geometry");
        return;
    };
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    top_camera(&mut world);
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
        DirectionalLight {
            intensity: 3.0,
            shadows: false,
            ..Default::default()
        },
    ));
    let entity = world.spawn_bundle((
        Transform::default(),
        ackee_render::VirtualMeshRenderer {
            asset: ball,
            material,
        },
    ));
    let settle = |renderer: &mut Renderer, world: &World| {
        for _ in 0..12 {
            renderer.render_world(world).unwrap();
            renderer.finish_virtual_streaming();
        }
        render(renderer, world)
    };
    let middle: Vec<(u32, u32)> = {
        let (x0, y0) = floor_pixel(-1.5, -1.5);
        let (x1, y1) = floor_pixel(1.5, 1.5);
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .collect()
    };
    let plain = settle(&mut renderer, &world);
    let lit = middle
        .iter()
        .filter(|&&(x, y)| luma(plain.pixel(x, y)) > 30)
        .count();
    assert!(
        lit == middle.len(),
        "the ball covers the middle of the frame"
    );
    // Washed green.
    let _ = world.insert(
        entity,
        Appearance {
            tint: [0.0, 1.0, 0.0, 1.0],
            ..Appearance::PLAIN
        },
    );
    let green = settle(&mut renderer, &world);
    // Green where it was grey: the light's highlight is the only colour left in the others.
    let sample = green.pixel(middle[middle.len() / 2].0, middle[middle.len() / 2].1);
    assert!(
        middle.iter().all(|&(x, y)| {
            let p = green.pixel(x, y);
            p[1] > 20 && u32::from(p[1]) >= 3 * u32::from(p[0].max(p[2]))
        }),
        "the virtual ball is washed green: {sample:?} in the middle"
    );
    // Half of it at half opacity.
    let _ = world.insert(
        entity,
        Appearance {
            opacity: 0.5,
            ..Appearance::PLAIN
        },
    );
    let half = settle(&mut renderer, &world);
    let kept = middle
        .iter()
        .filter(|&&(x, y)| luma(half.pixel(x, y)) > 30)
        .count() as f64
        / middle.len() as f64;
    assert!(
        (kept - 0.5).abs() < 0.06,
        "half opacity keeps half of the virtual ball: {kept}"
    );
    // None at no opacity.
    let _ = world.insert(
        entity,
        Appearance {
            opacity: 0.0,
            ..Appearance::PLAIN
        },
    );
    let gone = settle(&mut renderer, &world);
    assert!(
        middle.iter().all(|&(x, y)| luma(gone.pixel(x, y)) == 0),
        "at no opacity the virtual ball is not drawn"
    );
}

//! Mirrored instances (ADR 0153): an entity whose transform has a negative determinant, such as
//! a scale of `(-1, 1, 1)`, draws as the mirror image of its mesh, not inside out.
//!
//! The comparison is the whole test, as it is for the meshlet path: the same lopsided,
//! normal-mapped mesh is drawn once mirrored by its transform and once as a mesh mirrored by
//! hand (positions, normals and tangents reflected, the bitangent's sign turned, every
//! triangle's winding reversed) under a plain transform, and the two frames are compared. A
//! mirrored instance drawn inside out shows its far side where its near side should be, lit
//! from within; one with the bitangent left as it was shades every bump the wrong way up.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::deferred::RenderPipeline;
use ackee_render::{
    AmbientOcclusion, AntiAliasing, Camera, DirectionalLight, MaterialDesc, MeshRenderer,
    PostSettings, RenderError, Renderer, TextureOptions, Tier,
};
use ackee_scene::Transform;

const WIDTH: u32 = 200;
const HEIGHT: u32 = 150;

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

/// The mean absolute difference between two frames, in 8-bit levels per colour channel.
fn mean_error(a: &ImageData, b: &ImageData) -> f32 {
    assert_eq!(a.rgba8.len(), b.rgba8.len(), "the frames are the same size");
    let total: u64 = a
        .rgba8
        .chunks(4)
        .zip(b.rgba8.chunks(4))
        .map(|(x, y)| {
            x[..3]
                .iter()
                .zip(&y[..3])
                .map(|(p, q)| u64::from(p.abs_diff(*q)))
                .sum::<u64>()
        })
        .sum();
    total as f32 / (a.rgba8.len() / 4 * 3) as f32
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    // Twice, so a pre-pass's history and the depth pyramid have what they need.
    for _ in 0..2 {
        renderer.render_world(world).expect("the frame renders");
    }
    renderer.read_pixels().expect("the frame reads back")
}

fn post(pre_pass: bool) -> PostSettings {
    PostSettings {
        ambient_occlusion: pre_pass.then(AmbientOcclusion::default),
        anti_aliasing: AntiAliasing::None,
        ..Default::default()
    }
}

/// A ball stretched on one side only, so that its mirror image is another shape: the half
/// with positive X is drawn out to 1.7 and flattened to 0.6 in Y.
fn lopsided() -> MeshData {
    let mut mesh = MeshData::sphere(1.0, 40, 28);
    for position in &mut mesh.positions {
        if position[0] > 0.0 {
            position[0] *= 1.7;
            position[1] *= 0.6;
        }
    }
    mesh.generate_tangents();
    mesh
}

/// The mesh reflected in the plane X = 0, as a tool mirrors one: every position, normal and
/// tangent reflected, the bitangent's sign turned with the handedness, and every triangle's
/// winding reversed so its front stays its front.
fn mirrored_by_hand(mesh: &MeshData) -> MeshData {
    let mut mirror = mesh.clone();
    for position in &mut mirror.positions {
        position[0] = -position[0];
    }
    for normal in &mut mirror.normals {
        normal[0] = -normal[0];
    }
    for tangent in &mut mirror.tangents {
        tangent[0] = -tangent[0];
        tangent[3] = -tangent[3];
    }
    for triangle in mirror.indices.as_chunks_mut::<3>().0 {
        triangle.swap(1, 2);
    }
    mirror
}

/// A normal map of bumps that lean two ways at once, so a bitangent pointing the wrong way
/// changes what is lit: red leans along the tangent in stripes, green along the bitangent.
fn bumps() -> ImageData {
    let size = 64u32;
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let along = if (x / 8) % 2 == 0 { 70 } else { 185 };
            let across = if (y / 8) % 2 == 0 { 205 } else { 128 };
            rgba8.extend_from_slice(&[along, across, 225, 255]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

fn bumpy(renderer: &mut Renderer, double_sided: bool) -> MaterialDesc {
    let texture = renderer.upload_texture_with(&bumps(), TextureOptions::DATA);
    MaterialDesc {
        base_color: [0.75, 0.55, 0.3, 1.0],
        roughness: 0.6,
        normal_texture: Some(texture.into()),
        normal_scale: 1.0,
        double_sided,
        ..Default::default()
    }
}

/// One mesh under a sun, seen from `eye`.
fn scene(eye: Vec3, renderer: MeshRenderer, at: Transform) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_translation(eye).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -0.8, -0.35), Vec3::Y),
        DirectionalLight {
            ambient: [0.02; 3],
            ..Default::default()
        },
    ));
    world.spawn_bundle((at, renderer));
    world
}

/// How the renderer is set for one comparison, and what to call it.
struct Path {
    name: &'static str,
    tier: Tier,
    gpu_driven: bool,
    pre_pass: bool,
    depth_reuse: bool,
    deferred: bool,
}

const PATHS: [Path; 6] = [
    Path {
        name: "Full, GPU-driven",
        tier: Tier::Full,
        gpu_driven: true,
        pre_pass: false,
        depth_reuse: false,
        deferred: false,
    },
    Path {
        name: "Full, the vertex path",
        tier: Tier::Full,
        gpu_driven: false,
        pre_pass: false,
        depth_reuse: false,
        deferred: false,
    },
    Path {
        name: "Full, over a pre-pass",
        tier: Tier::Full,
        gpu_driven: true,
        pre_pass: true,
        depth_reuse: false,
        deferred: false,
    },
    Path {
        name: "Full, reusing the pre-pass's depth",
        tier: Tier::Full,
        gpu_driven: true,
        pre_pass: true,
        depth_reuse: true,
        deferred: false,
    },
    Path {
        name: "Full, deferred",
        tier: Tier::Full,
        gpu_driven: true,
        pre_pass: true,
        depth_reuse: false,
        deferred: true,
    },
    Path {
        name: "Downlevel",
        tier: Tier::Downlevel,
        gpu_driven: false,
        pre_pass: false,
        depth_reuse: false,
        deferred: false,
    },
];

/// Sets the renderer for `path`; false where this machine cannot (no Full tier).
fn take(renderer: &mut Renderer, path: &Path) -> bool {
    if renderer.caps().tier != path.tier && renderer.set_tier(path.tier).is_err() {
        eprintln!("skipping {}: the tier is not available", path.name);
        return false;
    }
    if path.tier == Tier::Full && renderer.set_gpu_driven(path.gpu_driven).is_err() {
        eprintln!("skipping {}: the path cannot be switched", path.name);
        return false;
    }
    renderer.set_post_settings(post(path.pre_pass));
    renderer.set_depth_reuse(path.depth_reuse);
    renderer.set_render_pipeline(Some(match path.deferred {
        true => RenderPipeline::Deferred,
        false => RenderPipeline::Forward,
    }));
    true
}

/// A mirrored instance draws what its mirror-image mesh draws, on every path a mesh can take:
/// the same faces, lit the same, with the normal map's bumps leaning the same ways.
#[test]
fn a_mirrored_instance_draws_its_mirror_image() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mesh = lopsided();
    let original = renderer.upload_mesh(&mesh);
    let reflected = renderer.upload_mesh(&mirrored_by_hand(&mesh));
    for double_sided in [false, true] {
        let material = bumpy(&mut renderer, double_sided);
        let material = renderer.create_material(material);
        let by_transform = MeshRenderer {
            mesh: original,
            material,
        };
        let by_hand = MeshRenderer {
            mesh: reflected,
            material,
        };
        // Mirrored in X alone, in X and turned, and in all three axes at once (an odd number
        // of them, so still a mirror), each with the same turn given to the hand-made mesh.
        let turn = ackee_core::math::Quat::from_rotation_y(0.7);
        let placements = [
            (
                Transform::default().with_scale(Vec3::new(-1.0, 1.0, 1.0)),
                Transform::default(),
            ),
            (
                Transform {
                    rotation: turn,
                    scale: Vec3::new(-1.3, 0.8, 1.1),
                    ..Default::default()
                },
                Transform {
                    rotation: turn,
                    scale: Vec3::new(1.3, 0.8, 1.1),
                    ..Default::default()
                },
            ),
        ];
        for path in &PATHS {
            if !take(&mut renderer, path) {
                continue;
            }
            for (i, (mirror, plain)) in placements.iter().enumerate() {
                for eye in [
                    Vec3::new(2.5, 2.0, 5.0),
                    Vec3::new(-4.0, 1.0, -3.5),
                    Vec3::new(0.5, 4.5, -3.0),
                ] {
                    let wanted = render(&mut renderer, &scene(eye, by_hand, *plain));
                    let drawn = render(&mut renderer, &scene(eye, by_transform, *mirror));
                    let error = mean_error(&wanted, &drawn);
                    if error >= 0.6 {
                        save(&wanted, "mirrored_wanted.png");
                        save(&drawn, "mirrored_drawn.png");
                    }
                    assert!(
                        error < 0.6,
                        "{}, {} sided, placement {i}, from {eye:?}: the mirrored instance \
                         is {error:.2} levels a channel from its mirror image",
                        path.name,
                        if double_sided { "two" } else { "one" },
                    );
                }
            }
        }
        // And the frames being compared are not empty ones, nor ones a mirror leaves alone:
        // unmirrored, the lopsided ball is a different picture.
        if take(&mut renderer, &PATHS[1]) || take(&mut renderer, &PATHS[5]) {
            let eye = Vec3::new(2.5, 2.0, 5.0);
            let plain = render(
                &mut renderer,
                &scene(eye, by_transform, Transform::default()),
            );
            let mirror = render(&mut renderer, &scene(eye, by_transform, placements[0].0));
            assert!(
                mean_error(&plain, &mirror) > 3.0,
                "the ball and its mirror image are different pictures"
            );
        }
    }
}

/// A one-sided wall mirrored across itself still faces the way it faced: seen from its front
/// it is drawn, seen from behind it is not. Inside out, it was the other way round.
///
/// Where the forward pass shades over the pre-pass's depth (depth reuse, and the deferred
/// pipeline), a one-sided surface seen from behind is drawn rather than seen through, mirrored
/// or not (`Renderer::set_depth_reuse`), so only the front is asked about there.
#[test]
fn a_mirrored_one_sided_wall_keeps_its_front() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A plane faces +Y; mirrored in X it still does.
    let wall = renderer.upload_mesh(&MeshData::plane(3.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.45, 0.1, 1.0],
        emissive: [0.6, 0.3, 0.07],
        ..Default::default()
    });
    let wall = MeshRenderer {
        mesh: wall,
        material,
    };
    let covered = |image: &ImageData| {
        image
            .rgba8
            .chunks(4)
            .filter(|p| p[0] > 90 || p[1] > 90)
            .count()
    };
    let above = Vec3::new(0.3, 5.0, 0.4);
    let below = Vec3::new(0.3, -5.0, 0.4);
    for path in &PATHS {
        if !take(&mut renderer, path) {
            continue;
        }
        for scale in [
            Vec3::ONE,
            Vec3::new(-1.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, -1.0),
        ] {
            let at = Transform::default().with_scale(scale);
            let front = covered(&render(&mut renderer, &scene(above, wall, at)));
            let back = covered(&render(&mut renderer, &scene(below, wall, at)));
            assert!(
                front > 2_000,
                "{}, scale {scale:?}: the wall's front is drawn ({front} pixels)",
                path.name
            );
            if !path.depth_reuse && !path.deferred {
                assert_eq!(
                    back, 0,
                    "{}, scale {scale:?}: and its back is not",
                    path.name
                );
            }
        }
    }
}

/// A mesh as virtual geometry's builder takes it.
fn for_clusters(mesh: &MeshData) -> ackee_geometry::Mesh {
    let mut out = ackee_geometry::Mesh::default();
    for (i, position) in mesh.positions.iter().enumerate() {
        out.vertices.push(ackee_geometry::Vertex {
            position: *position,
            normal: mesh.normals[i],
            uv: mesh.uvs[i],
            tangent: mesh.tangents[i],
            uv1: [0.0, 0.0],
        });
    }
    out.indices = mesh.indices.clone();
    out
}

/// Builds `mesh` as a virtual model in `dir` and uploads it; `None` where this renderer takes
/// no virtual geometry.
fn virtual_model(
    renderer: &mut Renderer,
    dir: &std::path::Path,
    name: &str,
    mesh: &MeshData,
) -> Option<ackee_core::Handle<ackee_render::VirtualMesh>> {
    let dag = ackee_geometry::build(&[ackee_geometry::Part {
        mesh: for_clusters(mesh),
        material: 0,
    }])
    .expect("a DAG");
    let asset = dir.join(name).to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    renderer.upload_virtual_mesh(&asset, &header, Vec::new(), None)
}

/// A mirrored virtual model draws what its mirror-image model draws: its clusters' triangles
/// are wound the other way for it in every raster of the visibility buffer, and read back the
/// same way where a pixel is shaded.
#[test]
fn a_mirrored_virtual_model_draws_its_mirror_image() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    renderer.set_deterministic_streaming(true);
    renderer.set_post_settings(post(false));
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/mirrored_virtual");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Finer than the mesh test's ball, so it is many clusters.
    let mut mesh = MeshData::sphere(1.0, 96, 64);
    for position in &mut mesh.positions {
        if position[0] > 0.0 {
            position[0] *= 1.7;
            position[1] *= 0.6;
        }
    }
    mesh.generate_tangents();
    let (Some(original), Some(reflected)) = (
        virtual_model(&mut renderer, &dir, "ball.ackgeo", &mesh),
        virtual_model(
            &mut renderer,
            &dir,
            "mirror.ackgeo",
            &mirrored_by_hand(&mesh),
        ),
    ) else {
        eprintln!("skipping: this renderer takes no virtual geometry");
        return;
    };
    let material = bumpy(&mut renderer, false);
    let material = renderer.create_material(material);
    let scene = |eye: Vec3, asset, at: Transform| {
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_translation(eye).looking_at(Vec3::ZERO, Vec3::Y),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(-0.5, -0.8, -0.35), Vec3::Y),
            DirectionalLight {
                ambient: [0.02; 3],
                ..Default::default()
            },
        ));
        world.spawn_bundle((at, ackee_render::VirtualMeshRenderer { asset, material }));
        world
    };
    let settle = |renderer: &mut Renderer, world: &World| {
        for _ in 0..12 {
            renderer.render_world(world).unwrap();
            renderer.finish_virtual_streaming();
        }
        renderer.read_pixels().unwrap()
    };
    let mirror = Transform::default().with_scale(Vec3::new(-1.0, 1.0, 1.0));
    for eye in [
        Vec3::new(2.5, 2.0, 5.0),
        Vec3::new(-4.0, 1.0, -3.5),
        Vec3::new(0.5, 4.5, -3.0),
    ] {
        let wanted = settle(&mut renderer, &scene(eye, reflected, Transform::default()));
        let drawn = settle(&mut renderer, &scene(eye, original, mirror));
        // Anything but the black the frame is cleared to, its unlit side included.
        let drawn_pixels = wanted
            .rgba8
            .chunks(4)
            .filter(|p| p[0] > 2 || p[1] > 2 || p[2] > 2)
            .count();
        assert!(
            drawn_pixels > 1_000,
            "the model is in the frame ({drawn_pixels} pixels)"
        );
        let error = mean_error(&wanted, &drawn);
        if error >= 0.6 {
            save(&wanted, "mirrored_virtual_wanted.png");
            save(&drawn, "mirrored_virtual_drawn.png");
        }
        assert!(
            error < 0.6,
            "from {eye:?}: the mirrored virtual model is {error:.2} levels a channel from \
             its mirror image"
        );
    }
    let eye = Vec3::new(2.5, 2.0, 5.0);
    let plain = settle(&mut renderer, &scene(eye, original, Transform::default()));
    let mirrored = settle(&mut renderer, &scene(eye, original, mirror));
    assert!(
        mean_error(&plain, &mirrored) > 3.0,
        "the model and its mirror image are different pictures"
    );
}

//! Virtual geometry everywhere (Phase 86, ADR 0122): what a cluster DAG draws beyond the opaque,
//! one-material statue Phase 18 drew, held against the vertex path drawing the same triangles.
//!
//! - Several materials per model, each cluster shaded with its own material slot's.
//! - Cut-out (masked) materials, alpha-tested where the visibility buffer and the cascades are
//!   written, and two-sided ones: leaf cards drawn as clusters match the vertex path's in the
//!   frame and in the shadow they cast, within the tolerances stated on each test.
//! - A masked material graph through the same passes (Phase 74's graphs on clusters).
//! - Wind: a swaying material leans on clusters as it does on the vertex path, and a model the
//!   wind leans across the edge of the frame is not culled where it was cooked.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set, and on a device without the Full tier.

use std::collections::BTreeMap;

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_geometry::{Mesh, Part, Vertex};
use ackee_render::{
    Camera, DirectionalLight, Exposure, GraphMaterial, GraphShader, Material, MaterialDesc,
    MaterialTemplate, MaterialTexture, MeshRenderer, PostSettings, RenderError, Renderer,
    TextureOptions, Tier, VirtualMesh, VirtualMeshRenderer, VirtualRasterPath, VirtualSettings,
    WindFrame,
};
use ackee_scene::Transform;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;

/// One renderer at a time: each streams pages and reads counters back, and a readback landing
/// a frame late is a cut this file has nothing to say about.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A Full-tier renderer that streams deterministically, without the post effects that would
/// smear a difference over its neighbours, or `None` (and a message) where there is none.
fn renderer() -> Option<Renderer> {
    let mut renderer = match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return None;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return None;
    }
    renderer.set_deterministic_streaming(true);
    // Shaders from a directory, where one is given: how a change to a shader is checked
    // against these tests without rebuilding them.
    if let Some(dir) = std::env::var_os("ACKEE_SHADER_DIR") {
        renderer
            .set_shader_sources(ackee_render::shader::ShaderSources::Directory(dir.into()))
            .expect("the shaders in ACKEE_SHADER_DIR build");
    }
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        ambient_occlusion: None,
        exposure: Exposure::Manual(1.0),
        ..Default::default()
    });
    // A cut all the way to the source triangles, so the clusters are exactly the vertex path's
    // triangles and what is under test is how they are drawn.
    renderer.set_virtual_geometry(VirtualSettings {
        error: 1e-4,
        ..renderer.virtual_geometry_settings()
    });
    Some(renderer)
}

/// The rasters the camera's opaque bins can take on this device.
fn rasters(renderer: &Renderer) -> Vec<VirtualRasterPath> {
    let mut rasters = vec![VirtualRasterPath::Vertex];
    if renderer.caps().mesh_shaders {
        rasters.push(VirtualRasterPath::Mesh);
    }
    rasters
}

fn set_raster(renderer: &mut Renderer, raster: VirtualRasterPath) {
    renderer.set_virtual_geometry(VirtualSettings {
        raster,
        ..renderer.virtual_geometry_settings()
    });
}

/// Cooks parts into a DAG where the VFS reads it from disk and takes it into the renderer with
/// the materials its slots name.
fn upload(
    renderer: &mut Renderer,
    name: &str,
    parts: &[Part],
    materials: Vec<Handle<Material>>,
    entity_slot: Option<u32>,
) -> Handle<VirtualMesh> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/virtual_geometry_breadth")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dag = ackee_geometry::build(parts).expect("a DAG");
    let asset = dir.join("model.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    renderer
        .upload_virtual_model(&asset, &header, materials, entity_slot, None)
        .expect("a Full-tier renderer takes the asset")
}

/// The same triangles as an ordinary mesh.
fn vertex_mesh(renderer: &mut Renderer, mesh: &Mesh) -> Handle<ackee_render::GpuMesh> {
    renderer.upload_mesh(&MeshData {
        positions: mesh.vertices.iter().map(|v| v.position).collect(),
        normals: mesh.vertices.iter().map(|v| v.normal).collect(),
        uvs: mesh.vertices.iter().map(|v| v.uv).collect(),
        tangents: mesh.vertices.iter().map(|v| v.tangent).collect(),
        uvs1: mesh.vertices.iter().map(|v| v.uv1).collect(),
        indices: mesh.indices.clone(),
        ..Default::default()
    })
}

/// A grid of `cells` × `cells` quads, `size` across, facing +Z around the origin, with UVs
/// over the whole of it: a leaf card, subdivided so that it is clusters rather than two
/// triangles.
fn card(size: f32, cells: u32) -> Mesh {
    let mut mesh = Mesh::default();
    for y in 0..=cells {
        for x in 0..=cells {
            let (u, v) = (x as f32 / cells as f32, y as f32 / cells as f32);
            mesh.vertices.push(Vertex {
                position: [(u - 0.5) * size, (v - 0.5) * size, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv: [u, 1.0 - v],
                tangent: [1.0, 0.0, 0.0, 1.0],
                uv1: [0.0, 0.0],
            });
        }
    }
    let row = cells + 1;
    for y in 0..cells {
        for x in 0..cells {
            let a = y * row + x;
            mesh.indices
                .extend_from_slice(&[a, a + 1, a + row + 1, a, a + row + 1, a + row]);
        }
    }
    mesh
}

/// Appends `part`, turned and moved, to `into`.
fn place(into: &mut Mesh, part: &Mesh, rotation: Quat, offset: Vec3) {
    let base = into.vertices.len() as u32;
    for v in &part.vertices {
        let position = rotation * Vec3::from(v.position) + offset;
        let normal = rotation * Vec3::from(v.normal);
        let tangent = rotation * Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]);
        into.vertices.push(Vertex {
            position: position.to_array(),
            normal: normal.to_array(),
            tangent: [tangent.x, tangent.y, tangent.z, v.tangent[3]],
            ..*v
        });
    }
    into.indices.extend(part.indices.iter().map(|i| i + base));
}

/// A canopy of leaf cards: forty cards turned every which way around a ball, as a tree's
/// crown is built.
fn canopy() -> Mesh {
    let leaf = card(0.55, 6);
    let mut mesh = Mesh::default();
    for k in 0..40u32 {
        // A golden-angle spiral over a sphere, so the cards are spread and deterministic.
        let t = (k as f32 + 0.5) / 40.0;
        let phi = (1.0 - 2.0 * t).acos();
        let theta = k as f32 * 2.399_963;
        let direction = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
        let rotation =
            Quat::from_rotation_arc(Vec3::Z, direction) * Quat::from_rotation_z(k as f32 * 0.7);
        place(&mut mesh, &leaf, rotation, direction * 0.75);
    }
    mesh
}

/// A leaf: an ellipse with a stem and three round holes, opaque inside and clear outside, in
/// a 64 × 64 texture.
fn leaf_image() -> ImageData {
    let size = 64u32;
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / size as f32 * 2.0 - 1.0;
            let inside = (u / 0.55).powi(2) + (v / 0.95).powi(2) < 1.0;
            let holes = [(0.0, -0.4), (0.15, 0.2), (-0.2, 0.5)]
                .iter()
                .any(|(hu, hv)| (u - hu).powi(2) + (v - hv).powi(2) < 0.012);
            let stem = u.abs() < 0.04 && v > 0.8;
            let alpha = if (inside && !holes) || stem { 255 } else { 0 };
            let shade = (120.0 + 60.0 * (1.0 - v.abs())) as u8;
            rgba8.extend_from_slice(&[40, shade, 30, alpha]);
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

/// A two-sided, cut-out leaf material.
fn leaf_material(renderer: &mut Renderer) -> MaterialDesc {
    let texture = renderer.upload_texture_with(&leaf_image(), TextureOptions::COLOR);
    MaterialDesc {
        template: MaterialTemplate::Masked,
        alpha_cutoff: 0.5,
        double_sided: true,
        base_color: [1.0, 1.0, 1.0, 1.0],
        base_color_texture: Some(MaterialTexture { texture, uv_set: 0 }),
        roughness: 0.7,
        ..Default::default()
    }
}

/// Draws a world until the streamer has caught up, and reads the frame back.
fn settle(renderer: &mut Renderer, world: &World) -> ImageData {
    for frame in 0..24 {
        renderer.render_world(world).unwrap();
        renderer.finish_virtual_streaming();
        if frame >= 3 && renderer.stats().vg_clusters_coarse == 0 {
            break;
        }
    }
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// How two frames compare: the mean absolute difference per channel, in 8-bit levels, and the
/// share of pixels that differ by more than `threshold` levels in any channel.
fn compare(a: &ImageData, b: &ImageData, threshold: u8) -> (f32, f32) {
    let mut total = 0u64;
    let mut differing = 0usize;
    for (p, q) in a.rgba8.chunks(4).zip(b.rgba8.chunks(4)) {
        let worst = (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap_or(0);
        total += (0..3).map(|c| u64::from(p[c].abs_diff(q[c]))).sum::<u64>();
        if worst > threshold {
            differing += 1;
        }
    }
    let pixels = a.rgba8.len() / 4;
    (
        total as f32 / (pixels * 3) as f32,
        differing as f32 / pixels as f32,
    )
}

/// Pixels that differ from `background` by more than a few levels: what a frame covers.
fn covered(frame: &ImageData, background: &ImageData) -> usize {
    frame
        .rgba8
        .chunks(4)
        .zip(background.rgba8.chunks(4))
        .filter(|(p, q)| (0..3).any(|c| p[c].abs_diff(q[c]) > 6))
        .count()
}

fn save(name: &str, image: &ImageData) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join(format!("{name}.png")))
            .unwrap();
    }
}

/// What a test draws a model with: as clusters, or as an ordinary mesh.
#[derive(Clone, Copy)]
enum Model {
    Virtual(Handle<VirtualMesh>, Handle<Material>),
    Vertex(Handle<ackee_render::GpuMesh>, Handle<Material>),
}

fn spawn(world: &mut World, transform: Transform, model: Model) {
    match model {
        Model::Virtual(asset, material) => {
            world.spawn_bundle((transform, VirtualMeshRenderer { asset, material }));
        }
        Model::Vertex(mesh, material) => {
            world.spawn_bundle((transform, MeshRenderer { mesh, material }));
        }
    }
}

/// A world of `models`, a camera at `eye` looking at `target`, and a sun.
fn scene(models: &[(Transform, Model)], eye: Vec3, target: Vec3, shadows: bool) -> World {
    let mut world = World::new();
    for (transform, model) in models {
        spawn(&mut world, *transform, *model);
    }
    world.spawn_bundle((
        Transform::from_translation(eye).looking_at(target, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_at(Vec3::new(-0.3, -1.0, -0.45), Vec3::Y),
        DirectionalLight {
            shadows,
            ..Default::default()
        },
    ));
    world
}

/// Alpha-tested leaves drawn as clusters match the vertex path's, in the frame.
///
/// Forty two-sided leaf cards, cut out of a texture at an alpha of a half: as clusters the cut
/// happens in the raster (the material bin, a material at a time), so the visibility buffer
/// holds exactly the texels the vertex path's masked fragment keeps, and the resolve shades
/// them. Back faces are kept and lit from the side they face.
///
/// Tolerance: a mean difference under 1.5 levels per channel, and under 1% of pixels differing
/// by more than 24 levels. What remains is the resolve's analytic texture gradients against the
/// fragment stage's quad derivatives at the cut edges, and the shading normal's interpolation.
#[test]
fn alpha_tested_leaves_match_the_vertex_path() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = canopy();
    let desc = leaf_material(&mut renderer);
    let leaf = renderer.create_material(desc);
    let asset = upload(
        &mut renderer,
        "leaves",
        &[Part {
            mesh: mesh.clone(),
            material: 0,
        }],
        Vec::new(),
        None,
    );
    let vertex = vertex_mesh(&mut renderer, &mesh);
    let eye = Vec3::new(0.4, 0.5, 3.2);
    let place = Transform::default();
    let empty = settle(&mut renderer, &scene(&[], eye, Vec3::ZERO, false));
    let reference = settle(
        &mut renderer,
        &scene(
            &[(place, Model::Vertex(vertex, leaf))],
            eye,
            Vec3::ZERO,
            false,
        ),
    );
    save("leaves_vertex", &reference);
    let covers = covered(&reference, &empty);
    assert!(
        covers > (WIDTH * HEIGHT / 20) as usize,
        "the leaves cover {covers} pixels: nothing to compare"
    );
    let mut first: Option<ImageData> = None;
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        let clusters = settle(
            &mut renderer,
            &scene(
                &[(place, Model::Virtual(asset, leaf))],
                eye,
                Vec3::ZERO,
                false,
            ),
        );
        save(&format!("leaves_virtual_{raster:?}"), &clusters);
        let stats = renderer.stats();
        assert!(
            stats.vg_clusters_material > 0 && stats.vg_clusters_hardware == 0,
            "{raster:?}: the leaves' clusters were not drawn in the material bin ({} there, {} \
             in the hardware bin)",
            stats.vg_clusters_material,
            stats.vg_clusters_hardware,
        );
        let (mean, share) = compare(&clusters, &reference, 24);
        eprintln!(
            "{raster:?}: leaves differ by {mean:.3} levels, {:.3}% of pixels",
            share * 100.0
        );
        assert!(
            mean < 1.5 && share < 0.01,
            "{raster:?}: the leaves drawn as clusters differ from the vertex path's by {mean:.3} \
             levels per channel, {:.2}% of pixels by more than 24",
            share * 100.0
        );
        // The cut-out is the texture's: as many pixels covered as the vertex path covers.
        let covers_too = covered(&clusters, &empty);
        let ratio = covers_too as f32 / covers as f32;
        assert!(
            (0.98..1.02).contains(&ratio),
            "{raster:?}: the clusters cover {covers_too} pixels, the vertex path {covers}"
        );
        // The material bin through mesh shaders draws the vertex raster's bits, as the opaque
        // bins do (ADR 0036's amendment).
        match &first {
            None => first = Some(clusters),
            Some(vertex) => assert!(
                vertex.rgba8 == clusters.rgba8,
                "{raster:?}: the material bin's frame is not the vertex raster's"
            ),
        }
    }
}

/// Alpha-tested leaves cast the vertex path's shadow: holes and all.
///
/// The cards hang over a floor under a shadowing sun; the floor is on the vertex path in both
/// frames, so what differs is the cascades' leaves. A cut-out caster drawn as clusters tests its
/// coverage where the cascade is written, so light comes through the leaf's holes and around
/// its outline as it does through the vertex path's masked shadow pipeline, and the shadow is
/// far lighter than the same cards' drawn opaque.
///
/// Tolerance: under 1.5% of the floor's pixels differing by more than 24 levels. The cascades
/// draw the leaves from a cut of their own and without the vertex path's depth bias, which
/// moves a shadow's edge by a texel here and there.
#[test]
fn alpha_tested_leaves_cast_the_vertex_paths_shadow() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = canopy();
    let desc = leaf_material(&mut renderer);
    let leaf = renderer.create_material(desc);
    let opaque = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Lit,
        ..desc
    });
    let asset = upload(
        &mut renderer,
        "leaf_shadows",
        &[Part {
            mesh: mesh.clone(),
            material: 0,
        }],
        Vec::new(),
        None,
    );
    let vertex = vertex_mesh(&mut renderer, &mesh);
    let floor_mesh = renderer.upload_mesh(&MeshData::plane(1.0, 1.0));
    let floor_material = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 0.9,
        ..Default::default()
    });
    let floor = (
        Transform::from_xyz(0.0, -2.0, 0.0).with_scale(Vec3::splat(14.0)),
        Model::Vertex(floor_mesh, floor_material),
    );
    // Looking down at the floor, the leaves above and behind the camera's view of it: the
    // frame is the floor and the shadow on it.
    let leaves_at = Transform::from_xyz(0.0, 1.0, 0.0);
    let eye = Vec3::new(0.0, 3.5, 4.5);
    let target = Vec3::new(0.0, -2.0, 0.5);
    let frame = |renderer: &mut Renderer, leaves: Option<Model>| {
        let mut models = vec![floor];
        models.extend(leaves.map(|model| (leaves_at, model)));
        settle(renderer, &scene(&models, eye, target, true))
    };
    let bare = frame(&mut renderer, None);
    let reference = frame(&mut renderer, Some(Model::Vertex(vertex, leaf)));
    save("leaf_shadow_vertex", &reference);
    let darkened = |image: &ImageData| {
        image
            .rgba8
            .chunks(4)
            .zip(bare.rgba8.chunks(4))
            .filter(|(p, q)| q[1] > p[1].saturating_add(16))
            .count()
    };
    let shadowed = darkened(&reference);
    assert!(
        shadowed > (WIDTH * HEIGHT / 50) as usize,
        "the vertex path's leaves darken only {shadowed} pixels: nothing to compare"
    );
    let mut casters = None;
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        let clusters = frame(&mut renderer, Some(Model::Virtual(asset, leaf)));
        save(&format!("leaf_shadow_virtual_{raster:?}"), &clusters);
        let (mean, share) = compare(&clusters, &reference, 24);
        eprintln!(
            "{raster:?}: leaf shadows differ by {mean:.3} levels, {:.3}% of pixels",
            share * 100.0
        );
        assert!(
            share < 0.015,
            "{raster:?}: the clusters' shadow differs from the vertex path's on {:.2}% of the \
             frame ({mean:.3} levels per channel)",
            share * 100.0
        );
        casters = Some(renderer.stats().vg_shadow_clusters);
        // The same cards opaque: the cut-out shadow has to be the lighter one by far, or the
        // cascades are not testing the coverage at all.
        let solid = frame(&mut renderer, Some(Model::Virtual(asset, opaque)));
        save(&format!("leaf_shadow_opaque_{raster:?}"), &solid);
        let (cut, whole) = (darkened(&clusters), darkened(&solid));
        assert!(
            (cut as f32) < whole as f32 * 0.8,
            "{raster:?}: the cut-out leaves' shadow darkens {cut} pixels and the opaque cards' \
             {whole}: the cascades did not cut the leaves out"
        );
    }
    assert!(
        casters.is_some_and(|c| c > 0),
        "the cascades selected no clusters"
    );
}

/// Two parts of one model, each with its own material, shade with their own materials as
/// clusters as two meshes do on the vertex path; and the entity's material stands for the
/// slot it names.
///
/// Tolerance: a mean difference under 1.0 level per channel, the bound `level_zero_shades_like_
/// the_vertex_path` holds a one-material model to.
#[test]
fn several_materials_shade_as_the_vertex_path_shades_them() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let sphere = |rings: u32, segments: u32| {
        let mut mesh = Mesh::default();
        for ring in 0..=rings {
            let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
            for segment in 0..segments {
                let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
                let n = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
                mesh.vertices.push(Vertex {
                    position: (n * 0.6).to_array(),
                    normal: n.to_array(),
                    uv: [segment as f32 / segments as f32, ring as f32 / rings as f32],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [0.0, 0.0],
                });
            }
        }
        for ring in 0..rings {
            for segment in 0..segments {
                let next = (segment + 1) % segments;
                let (a, b) = (ring * segments + segment, ring * segments + next);
                let (c, d) = (
                    (ring + 1) * segments + segment,
                    (ring + 1) * segments + next,
                );
                mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
            }
        }
        mesh
    };
    let mut left = Mesh::default();
    place(
        &mut left,
        &sphere(24, 32),
        Quat::IDENTITY,
        Vec3::new(-0.7, 0.0, 0.0),
    );
    let mut right = Mesh::default();
    place(
        &mut right,
        &sphere(24, 32),
        Quat::IDENTITY,
        Vec3::new(0.7, 0.0, 0.0),
    );
    let mut third = Mesh::default();
    place(
        &mut third,
        &sphere(16, 24),
        Quat::IDENTITY,
        Vec3::new(0.0, 0.9, -0.3),
    );
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.15, 0.1, 1.0],
        roughness: 0.4,
        ..Default::default()
    });
    let blue = renderer.create_material(MaterialDesc {
        base_color: [0.1, 0.25, 0.85, 1.0],
        metallic: 0.6,
        roughness: 0.3,
        ..Default::default()
    });
    let green = renderer.create_material(MaterialDesc {
        base_color: [0.2, 0.7, 0.2, 1.0],
        ..Default::default()
    });
    let grey = renderer.create_material(MaterialDesc::default());
    // The model's materials are red, blue and green; the entity wears green, which stands for
    // the slot the model's first part has (2), so that part is green and the blue slot is
    // untouched.
    let asset = upload(
        &mut renderer,
        "materials",
        &[
            Part {
                mesh: left.clone(),
                material: 2,
            },
            Part {
                mesh: right.clone(),
                material: 1,
            },
            Part {
                mesh: third.clone(),
                material: 0,
            },
        ],
        vec![red, blue, grey],
        Some(2),
    );
    let meshes = [&left, &right, &third].map(|mesh| vertex_mesh(&mut renderer, mesh));
    let eye = Vec3::new(0.0, 0.4, 3.4);
    let reference = settle(
        &mut renderer,
        &scene(
            &[
                (Transform::default(), Model::Vertex(meshes[0], green)),
                (Transform::default(), Model::Vertex(meshes[1], blue)),
                (Transform::default(), Model::Vertex(meshes[2], red)),
            ],
            eye,
            Vec3::ZERO,
            false,
        ),
    );
    save("materials_vertex", &reference);
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        let clusters = settle(
            &mut renderer,
            &scene(
                &[(Transform::default(), Model::Virtual(asset, green))],
                eye,
                Vec3::ZERO,
                false,
            ),
        );
        save(&format!("materials_virtual_{raster:?}"), &clusters);
        let (mean, share) = compare(&clusters, &reference, 24);
        eprintln!(
            "{raster:?}: materials differ by {mean:.3} levels, {:.3}% of pixels",
            share * 100.0
        );
        assert!(
            mean < 1.0,
            "{raster:?}: a model of three materials differs from three meshes by {mean:.3} \
             levels per channel ({:.2}% of pixels by more than 24)",
            share * 100.0
        );
    }
}

/// Compiles a material graph and registers it, answering the material that draws it over
/// `base`.
fn graph_material(
    renderer: &mut Renderer,
    asset: &ackee_material::GraphAsset,
    base: MaterialDesc,
) -> MaterialDesc {
    let switches = BTreeMap::new();
    let compile = |tier| {
        ackee_material::compile_material(
            asset,
            ackee_material::CompileOptions {
                tier,
                switches: &switches,
                loader: &|p| Err(format!("no `{p}`")),
            },
        )
        .unwrap_or_else(|e| panic!("{e}"))
    };
    let full = compile(ackee_material::Tier::Full);
    let downlevel = compile(ackee_material::Tier::Downlevel);
    let template = match full.program.settings.blend {
        ackee_material::Blend::Masked => MaterialTemplate::Masked,
        _ => MaterialTemplate::Lit,
    };
    let id = renderer
        .register_material_graph(GraphShader {
            name: "virtual geometry test graph".into(),
            full: full.wgsl.clone(),
            downlevel: Some(downlevel.wgsl.clone()),
            template,
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let block = ackee_material::ParameterBlock::new(&full.program, &BTreeMap::new());
    let mut globals = [None; ackee_render::GRAPH_GLOBALS];
    for (slot, name) in globals.iter_mut().zip(&full.program.globals) {
        *slot = renderer.material_parameter_slot(name);
    }
    MaterialDesc {
        template,
        graph: Some(GraphMaterial {
            id,
            parameters: block.values,
            globals,
            clear_coat: false,
            anisotropy: false,
        }),
        ..base
    }
}

/// A masked material graph draws on clusters through its graph: the leaf template written as
/// its graph (`ackee_material::template`), drawn as clusters, renders what the template renders
/// as clusters, in the frame and the shadow — and so what the vertex path renders, within the
/// tolerance above.
///
/// Tolerance: under 0.1% of pixels differing by more than 2 levels between the graph and the
/// template on clusters. A template drawn as its graph is byte-identical in forward (ADR
/// 0117); here the cut-out runs the graph's opacity mask where the template's alpha ran.
#[test]
fn a_masked_graph_draws_on_clusters_as_its_template_does() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = canopy();
    let desc = leaf_material(&mut renderer);
    let template = renderer.create_material(desc);
    let graph_asset =
        ackee_material::template::template_graph(&ackee_material::template::TemplateMaterial {
            kind: ackee_material::template::TemplateKind::Masked,
            maps: [
                true, false, false, false, false, false, false, false, false, false,
            ],
            base_color: desc.base_color,
            metallic: desc.metallic.clamp(0.0, 1.0),
            roughness: desc.roughness.clamp(0.04, 1.0),
            normal_scale: desc.normal_scale,
            height_scale: desc.height_scale.max(0.0),
            detail_scale: desc.detail_scale.max(1e-3),
            detail_strength: desc.detail_strength.clamp(0.0, 1.0),
            alpha_cutoff: desc.alpha_cutoff,
            double_sided: desc.double_sided,
            base_color_parameter: None,
            roughness_parameter: None,
            layered: false,
        })
        .expect("the leaf template as a graph");
    let graph_desc = graph_material(&mut renderer, &graph_asset, desc);
    let graph = renderer.create_material(graph_desc);
    let asset = upload(
        &mut renderer,
        "graph_leaves",
        &[Part {
            mesh: mesh.clone(),
            material: 0,
        }],
        Vec::new(),
        None,
    );
    let floor_mesh = renderer.upload_mesh(&MeshData::plane(1.0, 1.0));
    let floor_material = renderer.create_material(MaterialDesc::default());
    let eye = Vec3::new(0.5, 1.5, 3.4);
    let world = |material| {
        scene(
            &[
                (
                    Transform::from_xyz(0.0, -1.2, 0.0).with_scale(Vec3::splat(10.0)),
                    Model::Vertex(floor_mesh, floor_material),
                ),
                (Transform::default(), Model::Virtual(asset, material)),
            ],
            eye,
            Vec3::new(0.0, -0.4, 0.0),
            true,
        )
    };
    let from_template = settle(&mut renderer, &world(template));
    let from_graph = settle(&mut renderer, &world(graph));
    save("graph_leaves_template", &from_template);
    save("graph_leaves_graph", &from_graph);
    let (mean, share) = compare(&from_graph, &from_template, 2);
    eprintln!(
        "graph against template on clusters: {mean:.4} levels, {:.4}%",
        share * 100.0
    );
    assert!(
        share < 0.001,
        "the masked graph on clusters differs from its template on {:.3}% of pixels \
         ({mean:.4} levels per channel)",
        share * 100.0
    );
}

/// A swaying material leans on clusters as it leans on the vertex path: the same banner, the
/// same wind, the same frame — and its shadow leans with it.
///
/// Tolerance: a mean difference under 1.0 level per channel and under 1% of pixels differing by
/// more than 24 levels: the bound a still model is held to, since the lean is the vertex path's
/// arithmetic in its order.
#[test]
fn a_swaying_material_leans_on_clusters_as_on_the_vertex_path() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    // A tall banner, two metres of it above its origin, in a strong gusting wind.
    let mut mesh = Mesh::default();
    place(
        &mut mesh,
        &card(2.0, 24),
        Quat::IDENTITY,
        Vec3::new(0.0, 1.0, 0.0),
    );
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.75, 0.2, 0.15, 1.0],
        double_sided: true,
        sway: true,
        ..Default::default()
    });
    let still = renderer.create_material(MaterialDesc {
        sway: false,
        ..MaterialDesc {
            base_color: [0.75, 0.2, 0.15, 1.0],
            double_sided: true,
            ..Default::default()
        }
    });
    renderer.set_wind(WindFrame {
        direction: Vec3::new(1.0, 0.0, 0.0),
        speed: 18.0,
        gust: 0.4,
        // A time at which the sway is near its widest for an object at the origin.
        seconds: 0.4,
    });
    let asset = upload(
        &mut renderer,
        "banner",
        &[Part {
            mesh: mesh.clone(),
            material: 0,
        }],
        Vec::new(),
        None,
    );
    let vertex = vertex_mesh(&mut renderer, &mesh);
    let floor_mesh = renderer.upload_mesh(&MeshData::plane(1.0, 1.0));
    let floor_material = renderer.create_material(MaterialDesc::default());
    let floor = (
        Transform::from_xyz(0.0, -0.01, 0.0).with_scale(Vec3::splat(10.0)),
        Model::Vertex(floor_mesh, floor_material),
    );
    let eye = Vec3::new(0.0, 1.4, 4.5);
    let target = Vec3::new(0.0, 0.9, 0.0);
    let frame = |renderer: &mut Renderer, model: Model| {
        settle(
            renderer,
            &scene(&[floor, (Transform::default(), model)], eye, target, true),
        )
    };
    let reference = frame(&mut renderer, Model::Vertex(vertex, material));
    save("sway_vertex", &reference);
    let unswayed = frame(&mut renderer, Model::Vertex(vertex, still));
    let (lean, _) = compare(&unswayed, &reference, 24);
    assert!(
        lean > 1.0,
        "the wind barely moved the banner ({lean:.3} levels): nothing to compare"
    );
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        let clusters = frame(&mut renderer, Model::Virtual(asset, material));
        save(&format!("sway_virtual_{raster:?}"), &clusters);
        let (mean, share) = compare(&clusters, &reference, 24);
        eprintln!(
            "{raster:?}: sway differs by {mean:.3} levels, {:.3}% of pixels",
            share * 100.0
        );
        assert!(
            mean < 1.0 && share < 0.01,
            "{raster:?}: the swaying banner on clusters differs from the vertex path's by \
             {mean:.3} levels per channel, {:.2}% of pixels by more than 24",
            share * 100.0
        );
    }
}

/// A model the wind leans into the frame is drawn there: the traversal culls a swaying
/// material's clusters where the wind has put them this frame, not where they were cooked.
///
/// A small card three metres up a pole's height stands just outside the left edge of the
/// frame, and a strong wind leans it a metre and more into it. In a still frame it is out of
/// sight; in the wind it has to be drawn, which it would not be if the traversal culled it at
/// its cooked bounds.
#[test]
fn the_wind_leans_a_model_into_the_frame_and_it_is_drawn() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mut mesh = Mesh::default();
    place(
        &mut mesh,
        &card(0.3, 2),
        Quat::IDENTITY,
        Vec3::new(0.0, 3.0, 0.0),
    );
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.9, 0.9, 0.2, 1.0],
        double_sided: true,
        sway: true,
        ..Default::default()
    });
    let asset = upload(
        &mut renderer,
        "pole",
        &[Part {
            mesh: mesh.clone(),
            material: 0,
        }],
        Vec::new(),
        None,
    );
    // Where the left edge of the frame is at the card's depth, and the card a little past it.
    let eye = Vec3::new(0.0, 3.0, 6.0);
    let camera = Camera::default();
    let half_width = (camera.fov_y_radians * 0.5).tan() * 6.0 * WIDTH as f32 / HEIGHT as f32;
    let at = Transform::from_xyz(-half_width - 0.35, 0.0, 0.0);
    let target = Vec3::new(0.0, 3.0, 0.0);
    // The time the sway is at its widest towards +X for an object standing where the card
    // does: the phase is `dot(origin.xz, (0.37, 0.23))` and the sway 0.6 Hz
    // (`wind_sway` in common/object.wgsl).
    let phase = at.translation.x * 0.37 + at.translation.z * 0.23;
    let period = 1.0 / 0.6;
    let widest = (std::f32::consts::FRAC_PI_2 - phase) / (0.6 * std::f32::consts::TAU);
    let seconds = widest.rem_euclid(period);
    let wind = |speed: f32| WindFrame {
        direction: Vec3::new(1.0, 0.0, 0.0),
        speed,
        gust: 1.0,
        seconds,
    };
    renderer.set_wind(wind(0.0));
    let empty = settle(&mut renderer, &scene(&[], eye, target, false));
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        renderer.set_wind(wind(0.0));
        let still = settle(
            &mut renderer,
            &scene(&[(at, Model::Virtual(asset, material))], eye, target, false),
        );
        renderer.set_wind(wind(20.0));
        let leaning = settle(
            &mut renderer,
            &scene(&[(at, Model::Virtual(asset, material))], eye, target, false),
        );
        save(&format!("lean_virtual_{raster:?}"), &leaning);
        let (before, after) = (covered(&still, &empty), covered(&leaning, &empty));
        assert!(
            before < 4,
            "{raster:?}: the card is in the frame before the wind ({before} pixels)"
        );
        assert!(
            after > 40,
            "{raster:?}: the wind leans the card into the frame and it covers {after} pixels: \
             the traversal culled it where it was cooked"
        );
    }
}

/// The compute rasterizer in one pass of 64-bit atomics (Phase 86e) draws exactly the pixels
/// its two 32-bit passes draw: one word holds the depth's complement above the id's, so
/// `atomicMax` keeps the nearest depth and, on a tie, the lower id, which is the rule the two
/// passes keep. Byte for byte, on every raster the camera's other bins can take, and both a
/// fraction of a level from the hardware drawing the small bin itself.
#[test]
fn the_one_pass_compute_rasterizer_draws_what_the_two_passes_draw() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    if !renderer.caps().wide_atomics {
        eprintln!("skipping: the device has no 64-bit atomics");
        return;
    }
    // A field of spheres far enough off that most of their clusters are a few pixels across.
    let mut mesh = Mesh::default();
    let ball = {
        let mut ball = Mesh::default();
        let (rings, segments) = (32u32, 48u32);
        for ring in 0..=rings {
            let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
            for segment in 0..segments {
                let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
                let n = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
                ball.vertices.push(Vertex {
                    position: (n * 0.5).to_array(),
                    normal: n.to_array(),
                    uv: [segment as f32 / segments as f32, ring as f32 / rings as f32],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [0.0, 0.0],
                });
            }
        }
        for ring in 0..rings {
            for segment in 0..segments {
                let next = (segment + 1) % segments;
                let (a, b) = (ring * segments + segment, ring * segments + next);
                let (c, d) = (
                    (ring + 1) * segments + segment,
                    (ring + 1) * segments + next,
                );
                ball.indices.extend_from_slice(&[a, c, d, a, d, b]);
            }
        }
        ball
    };
    place(&mut mesh, &ball, Quat::IDENTITY, Vec3::ZERO);
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.7, 0.68, 0.62, 1.0],
        ..Default::default()
    });
    let asset = upload(
        &mut renderer,
        "small_clusters",
        &[Part { mesh, material: 0 }],
        Vec::new(),
        None,
    );
    let mut models = Vec::new();
    for x in 0..8 {
        for z in 0..6 {
            models.push((
                Transform::from_xyz(x as f32 * 1.4 - 4.9, 0.0, -(z as f32) * 1.6),
                Model::Virtual(asset, material),
            ));
        }
    }
    let world = scene(
        &models,
        Vec3::new(0.0, 1.5, 6.0),
        Vec3::new(0.0, 0.0, -4.0),
        false,
    );
    let draw = |renderer: &mut Renderer, software: bool, atomics| {
        renderer.set_virtual_software_atomics(atomics);
        renderer.set_virtual_geometry(VirtualSettings {
            software_raster: software,
            ..renderer.virtual_geometry_settings()
        });
        settle(renderer, &world)
    };
    for raster in rasters(&renderer) {
        set_raster(&mut renderer, raster);
        let wide = draw(&mut renderer, true, ackee_render::SoftwareAtomics::Auto);
        assert!(
            renderer.virtual_software_is_wide(),
            "the one pass was not taken"
        );
        let small = renderer.stats().vg_clusters_software;
        assert!(
            small > 100,
            "{raster:?}: only {small} clusters went to the compute rasterizer"
        );
        let narrow = draw(&mut renderer, true, ackee_render::SoftwareAtomics::Narrow);
        assert!(!renderer.virtual_software_is_wide());
        let hardware = draw(&mut renderer, false, ackee_render::SoftwareAtomics::Auto);
        save(&format!("software_wide_{raster:?}"), &wide);
        save(&format!("software_narrow_{raster:?}"), &narrow);
        save(&format!("software_hardware_{raster:?}"), &hardware);
        assert!(
            wide.rgba8 == narrow.rgba8,
            "{raster:?}: the one-pass compute rasterizer's frame is not the two passes' ({:.4} \
             levels apart)",
            compare(&wide, &narrow, 0).0
        );
        let (mean, _) = compare(&wide, &hardware, 24);
        assert!(
            mean < 1.0,
            "{raster:?}: the compute rasterizer and the hardware one differ by {mean:.3} levels"
        );
    }
}

/// A foliage layer drawn as virtual geometry (Phase 86d) draws its instances as the same
/// virtual models placed by hand would be drawn, frame for frame, and nothing of its levels or
/// its impostor: the traversal has the layer, and the foliage cull leaves it alone.
#[test]
fn a_foliage_layer_drawn_as_virtual_geometry_is_its_instances_as_virtual_models() {
    let _gpu = one_at_a_time();
    let Some(mut renderer) = renderer() else {
        return;
    };
    let mesh = canopy();
    let desc = leaf_material(&mut renderer);
    let leaf = renderer.create_material(desc);
    let asset = upload(
        &mut renderer,
        "foliage_layer",
        &[Part {
            mesh: mesh.clone(),
            material: 0,
        }],
        Vec::new(),
        None,
    );
    let level = vertex_mesh(&mut renderer, &mesh);
    let instances: Vec<ackee_render::FoliageInstanceDesc> = (0..12)
        .map(|i| ackee_render::FoliageInstanceDesc {
            position: Vec3::new((i % 4) as f32 * 2.2 - 3.3, 0.0, -((i / 4) as f32) * 2.5),
            rotation: Quat::from_rotation_y(i as f32 * 0.9),
            scale: 0.8 + (i % 3) as f32 * 0.2,
        })
        .collect();
    let foliage = renderer.create_foliage(&ackee_render::FoliageDesc {
        ground: None,
        layers: vec![ackee_render::FoliageLayerDesc {
            lods: vec![ackee_render::FoliageLodDesc {
                mesh: level,
                material: leaf,
                distance: 100.0,
            }],
            cull_distance: 100.0,
            shadows: true,
            wind_strength: 0.0,
            wind_frequency: 0.0,
            impostor: None,
            virtual_geometry: Some(asset),
            leaf: Default::default(),
        }],
    });
    renderer.set_foliage_patch(foliage, 0, 0, &instances);
    let eye = Vec3::new(0.0, 2.0, 5.0);
    let target = Vec3::new(0.0, 0.0, -2.0);
    let mut layer_world = scene(&[], eye, target, true);
    layer_world.spawn_bundle((
        Transform::default(),
        ackee_render::FoliageRenderer { foliage },
    ));
    let by_hand: Vec<(Transform, Model)> = instances
        .iter()
        .map(|i| {
            (
                Transform {
                    translation: i.position,
                    rotation: i.rotation,
                    scale: Vec3::splat(i.scale),
                },
                Model::Virtual(asset, leaf),
            )
        })
        .collect();
    let hand_world = scene(&by_hand, eye, target, true);
    let from_layer = settle(&mut renderer, &layer_world);
    let layer_stats = renderer.stats();
    let from_hand = settle(&mut renderer, &hand_world);
    save("foliage_layer_virtual", &from_layer);
    save("foliage_by_hand_virtual", &from_hand);
    assert_eq!(
        layer_stats.vg_instances, 12,
        "the layer's instances were not offered"
    );
    assert_eq!(
        layer_stats.foliage_instances, 0,
        "the foliage cull drew the virtual layer too"
    );
    let (mean, share) = compare(&from_layer, &from_hand, 0);
    assert!(
        from_layer.rgba8 == from_hand.rgba8,
        "the layer's frame differs from the same virtual models placed by hand ({mean:.4} \
         levels, {:.3}% of pixels)",
        share * 100.0
    );
}

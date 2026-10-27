//! Smaller vertices, opt-in per model (Phase 75e): a model whose settings say
//! `compact_vertices: true` is cooked with the compact layout's precision, renders within
//! tolerance of the full one, and every other model cooks byte for byte as before.
//!
//! The render half skips (and says so) without a GPU adapter, unless `ACKEE_REQUIRE_GPU=1` is
//! set.

use std::path::{Path, PathBuf};

use ackee_engine::asset::{
    ImageData, MaterialData, MeshData, ModelData, Primitive, compact_vertex, cooked, export_glb,
};
use ackee_engine::cook::{CookOptions, cook};
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::vfs;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A smooth ball with tangents and UVs, which is where normal precision shows: the highlight.
fn ball() -> MeshData {
    let mut mesh = MeshData::sphere(1.0, 48, 24);
    mesh.tangents = ackee_engine::asset::generate_tangents(
        &mesh.positions,
        &mesh.normals,
        &mesh.uvs,
        &mesh.indices,
    );
    mesh
}

fn model(mesh: MeshData) -> Vec<u8> {
    let mut model = ModelData::default();
    model.materials.push(MaterialData {
        roughness_factor: 0.25,
        ..Default::default()
    });
    model.primitives.push(Primitive::new(
        mesh,
        Some(0),
        ackee_engine::core::math::Mat4::IDENTITY.to_cols_array_2d(),
    ));
    export_glb(&model)
}

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/compact-vertices")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("models/full.glb"), model(ball())).unwrap();
    let mut compact = ball();
    compact_vertex::quantize_mesh(&mut compact);
    std::fs::write(dir.join("models/compact.glb"), model(compact)).unwrap();
    dir
}

fn render(dir: &Path, model: &str) -> Option<ImageData> {
    let renderer = headless_renderer()?;
    let scene = format!(
        r#"(entities: [
    (transform: (translation: (0.0, 0.0, 3.0)), camera: Some(())),
    (transform: (rotation: (-30.0, 20.0, 0.0)), directional_light: Some((shadows: false))),
    (mesh: Some(Gltf("{model}"))),
])"#
    );
    let file = SceneFile::parse(&scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, dir).unwrap();
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    Some(renderer.read_pixels().unwrap())
}

#[test]
fn a_compact_model_renders_within_tolerance() {
    let dir = assets("render");
    let Some(full) = render(&dir, "models/full.glb") else {
        return;
    };
    let compact = render(&dir, "models/compact.glb").unwrap();
    let worst = full
        .rgba8
        .iter()
        .zip(&compact.rgba8)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(
        worst <= 2,
        "the compact layout's precision shows: {worst} steps"
    );
    assert!(full.rgba8.chunks(4).any(|t| t[0] > 40), "the ball is lit");
}

#[test]
fn only_a_model_that_asks_is_cooked_compact() {
    let dir = assets("cook");
    std::fs::write(dir.join("models/compact.glb"), model(ball())).unwrap();
    std::fs::write(
        dir.join("models/compact.glb.model.ron"),
        "(compact_vertices: true)",
    )
    .unwrap();
    let (pack, _) = cook(&CookOptions {
        root: dir.clone(),
        ..Default::default()
    })
    .unwrap();
    let pack = vfs::Pack::from_bytes(pack.to_bytes()).unwrap();
    let read = |name: &str| cooked::decode_model(&pack.read(name).unwrap().unwrap()).unwrap();
    let (full, compact) = (read("models/full.glb"), read("models/compact.glb"));
    // As the cook read it: the glTF's own attributes.
    let source = ackee_engine::asset::load_gltf(dir.join("models/full.glb"))
        .unwrap()
        .primitives[0]
        .mesh
        .clone();
    let mut quantized = source.clone();
    compact_vertex::quantize_mesh(&mut quantized);
    let mesh = &compact.primitives[0].mesh;
    assert_eq!(mesh.normals, quantized.normals);
    assert_eq!(mesh.tangents, quantized.tangents);
    assert_eq!(mesh.uvs, quantized.uvs);
    assert_eq!(mesh.positions, source.positions, "positions stay exact");
    assert_ne!(mesh.normals, source.normals);
    // The other model is untouched: its normals are the source's, bit for bit.
    assert_eq!(full.primitives[0].mesh.normals, source.normals);
    // And the layout it is measured for is half the size.
    let (bytes_full, bytes_compact) = compact_vertex::vertex_bytes(mesh);
    assert_eq!(bytes_full, 2 * bytes_compact);
}

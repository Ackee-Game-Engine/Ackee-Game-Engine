//! Material graphs in scenes (Phase 74): the dissolve sample's scene loads its graph, instance
//! and instance of an instance as two programs (the static switch makes the second); the panning
//! water's graph loads with its texture; templates drawn through their graphs render the same;
//! a post effect names a graph as its shader.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::{Path, PathBuf};

use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(96, 96)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples")
}

/// A sample's scene, spawned with a renderer, rendered once.
fn load(sample: &str) -> Option<(World, Renderer, ImageData)> {
    load_with(sample, true)
}

/// [`load`], with the GPU-driven meshlet path on or off.
fn load_with(sample: &str, gpu_driven: bool) -> Option<(World, Renderer, ImageData)> {
    let mut renderer = headless_renderer()?;
    if !gpu_driven {
        renderer.set_gpu_driven(false).unwrap();
    }
    let dir = samples().join(format!("{sample}_assets"));
    let text = std::fs::read_to_string(dir.join("level.ron")).unwrap();
    let file = SceneFile::parse(&text, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    spawn_scene(&mut world, &file, &dir).unwrap();
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    Some((world, renderer, image))
}

#[test]
fn the_samples_graphs_load_as_their_programs() {
    let Some((world, mut renderer, _)) = load("dissolve") else {
        return;
    };
    // The global parameter the Dissolver sets each tick; unset, it reads one, which is gone.
    renderer.set_material_parameter("dissolve", [0.3; 4]);
    renderer.render_world(&world).unwrap();
    let image = renderer.read_pixels().unwrap();
    // The sphere's graph and the cube's instance are one program; the capsule's instance of an
    // instance switches the checker off, which is a second.
    assert_eq!(renderer.material_graph_count(), 2);
    let (pipelines, seconds) = renderer.material_graph_pipelines();
    println!(
        "dissolve: 2 graphs, {pipelines} pipelines in {:.1} ms",
        seconds * 1000.0
    );
    // The graphs drew something blue and something red-brown.
    let mut blue = 0;
    let mut ember = 0;
    for y in 0..image.height {
        for x in 0..image.width {
            let p = image.pixel(x, y).map(i32::from);
            blue += usize::from(p[2] > p[0] + 25);
            ember += usize::from(p[0] > p[2] + 25);
        }
    }
    assert!(blue > 30 && ember > 30, "blue {blue}, ember {ember}");
    let Some((_world, renderer, _)) = load("panning_water") else {
        return;
    };
    // The pool's graph and the lagoon's instance share one program.
    assert_eq!(renderer.material_graph_count(), 1);
}

#[test]
fn a_post_effect_can_be_a_material_graph() {
    let dir = std::env::temp_dir().join(format!("ackee-post-graph-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("invert.matgraph.ron"),
        r#"(
    version: 1,
    kind: Material,
    event_graphs: [
        (
            name: "Material",
            nodes: [
                (id: 1, key: "material.PostProcess", pos: (600.0, 0.0)),
                (id: 2, key: "material.SceneColor", pos: (0.0, 0.0)),
                (id: 3, key: "material.OneMinus", pos: (200.0, 0.0)),
                (id: 4, key: "material.ScalarParameter", pos: (200.0, 200.0), settings: {"default": 1.0, "name": "Amount"}),
            ],
            links: [
                (from: (2, "RGB"), to: (3, "X")),
                (from: (3, "Out"), to: (1, "Color")),
                (from: (4, "Out"), to: (1, "Opacity")),
            ],
        ),
    ],
)"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("invert.post.ron"),
        r#"(stage: AfterTonemap, shader: "invert.matgraph.ron", parameters: [("Amount", 0.5)])"#,
    )
    .unwrap();
    let (desc, shader) =
        ackee_engine::render_extras::load_post_effect(&dir, "invert.post.ron").unwrap();
    assert_eq!(desc.parameters.len(), 1);
    assert!(
        shader.contains("params.values[0]"),
        "the amount is the effect's parameter"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The scenes whose templates are drawn through their graphs, and how many of each scene's
/// materials converted.
const CONVERTED: &[&str] = &["showroom", "gallery", "demo", "dissolve", "villa"];

/// What a sample's frame is with its templates drawn as templates and as graphs: the pixels
/// that differ, the largest difference in a channel, and the SSIM.
fn compare(sample: &str, gpu_driven: bool) -> Option<(usize, u8, f64, usize)> {
    ackee_engine::material_graphs::set_templates_as_graphs(Some(false));
    let templates = load_with(sample, gpu_driven);
    ackee_engine::material_graphs::set_templates_as_graphs(Some(true));
    let graphs = load_with(sample, gpu_driven);
    ackee_engine::material_graphs::set_templates_as_graphs(None);
    let ((_, _, templates), (_, renderer, graphs)) = (templates?, graphs?);
    let mut differing = 0;
    let mut largest = 0u8;
    for (a, b) in templates.rgba8.chunks(4).zip(graphs.rgba8.chunks(4)) {
        if a != b {
            differing += 1;
            for (x, y) in a.iter().zip(b) {
                largest = largest.max(x.abs_diff(*y));
            }
        }
    }
    let ssim = ackee_engine::render::testing::ssim(&templates, &graphs);
    Some((differing, largest, ssim, renderer.material_graph_count()))
}

/// The samples' template materials drawn through their graphs.
///
/// With the GPU-driven path off -- every draw on the vertex path, as a graph material's always
/// are -- the frames are byte-identical. With it on (the default), a template mesh with meshlets
/// is drawn by the meshlet path and its graph by the vertex path, and the two rasterize a
/// triangle edge differently by a pixel here and there: the bound there is SSIM 0.9999 and at
/// most 0.2% of the pixels.
#[test]
fn the_samples_templates_drawn_as_graphs_render_byte_identically() {
    let _lock = gpu_lock();
    let mut report = Vec::new();
    for sample in CONVERTED {
        let dir = samples().join(format!("{sample}_assets"));
        if !dir.join("level.ron").exists() {
            continue;
        }
        let Some((differing, largest, ssim, programs)) = compare(sample, false) else {
            return;
        };
        report.push(format!(
            "{sample}, vertex path: {programs} template programs, {differing} pixels differ \
             (largest {largest}), SSIM {ssim:.6}"
        ));
        assert_eq!(differing, 0, "{}", report.last().unwrap());
        let (differing, largest, ssim, _) = compare(sample, true).expect("a renderer, as before");
        report.push(format!(
            "{sample}, GPU-driven: {differing} pixels differ (largest {largest}), SSIM {ssim:.6}"
        ));
        assert!(
            ssim >= 0.9999 && differing * 500 <= 96 * 96,
            "{}",
            report.last().unwrap()
        );
    }
    println!("{}", report.join("\n"));
}

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

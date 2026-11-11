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
    // Templates drawn as graphs is a process-wide switch another test turns on: not while this
    // one counts programs.
    let _lock = gpu_lock();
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

/// Phase 74c, ABI 1.51: parameters set on one entity. The cube reads its instance's glow and
/// the sphere the graph's default; a colour set on the sphere gives it a material of its own
/// with that colour over the shared block, which is left as it was and still drawn by the
/// others, and the frame changes; cleared, the sphere wears the shared material again and its
/// copy is freed.
#[test]
fn an_entity_with_its_own_parameters_draws_with_a_block_of_its_own() {
    use ackee_engine::entity_materials::{
        clear_parameters, parameter, set_parameter, update_entity_materials,
    };
    use ackee_engine::render::MeshRenderer;
    let _lock = gpu_lock();
    let Some((mut world, mut renderer, _)) = load("dissolve") else {
        return;
    };
    // Unset, the global `dissolve` burns everything away.
    renderer.set_material_parameter("dissolve", [0.3; 4]);
    renderer.render_world(&world).unwrap();
    let before = renderer.read_pixels().unwrap();
    world.insert_resource(renderer);
    let named = |world: &World, name: &str| {
        world
            .query_ref::<(Entity, &ackee_engine::scene::Name)>()
            .find(|(_, n)| n.0 == name)
            .map(|(e, _)| e)
            .unwrap()
    };
    let (sphere, cube) = (named(&world, "Sphere"), named(&world, "Cube"));
    assert_eq!(
        parameter(&world, cube, "Glow"),
        Some([9.0, 2.6, 0.45, 1.0]),
        "the instance's"
    );
    assert_eq!(
        parameter(&world, sphere, "Glow"),
        Some([6.0, 1.6, 0.25, 1.0]),
        "the graph's"
    );
    assert_eq!(
        parameter(&world, sphere, "NoiseScale"),
        Some([3.0, 0.0, 0.0, 0.0]),
        "a scalar"
    );
    assert_eq!(parameter(&world, sphere, "Nothing"), None);
    let shared = world.get::<MeshRenderer>(sphere).unwrap().material;
    let shared_block = world
        .resource::<Renderer>()
        .unwrap()
        .material_desc(shared)
        .unwrap()
        .graph
        .unwrap()
        .parameters;

    assert!(set_parameter(
        &mut world,
        sphere,
        "Color",
        [1.0, 0.0, 0.0, 1.0]
    ));
    assert!(!set_parameter(&mut world, sphere, "Color", [f32::NAN; 4]));
    update_entity_materials(&mut world);
    let own = world.get::<MeshRenderer>(sphere).unwrap().material;
    assert_ne!(own, shared, "a material of its own");
    assert_eq!(
        parameter(&world, sphere, "Color"),
        Some([1.0, 0.0, 0.0, 1.0])
    );
    let renderer = world.resource::<Renderer>().unwrap();
    let block = renderer
        .material_desc(own)
        .unwrap()
        .graph
        .unwrap()
        .parameters;
    assert!(
        block.contains(&[1.0, 0.0, 0.0, 1.0]),
        "the entity's colour in its block"
    );
    assert!(!block.contains(&[0.18, 0.3, 0.75, 1.0]), "over the graph's");
    assert_eq!(
        renderer
            .material_desc(shared)
            .unwrap()
            .graph
            .unwrap()
            .parameters,
        shared_block,
        "the shared block is left as it was"
    );
    let mut renderer = world.remove_resource::<Renderer>().unwrap();
    renderer.render_world(&world).unwrap();
    let after = renderer.read_pixels().unwrap();
    let differing = before
        .rgba8
        .chunks(4)
        .zip(after.rgba8.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing > 30,
        "the sphere is drawn red: {differing} pixels changed"
    );
    world.insert_resource(renderer);

    assert!(clear_parameters(&mut world, sphere));
    update_entity_materials(&mut world);
    assert_eq!(
        world.get::<MeshRenderer>(sphere).unwrap().material,
        shared,
        "shared again"
    );
    let renderer = world.resource::<Renderer>().unwrap();
    assert!(renderer.material_desc(own).is_none(), "its copy freed");
    assert_eq!(
        parameter(&world, sphere, "Color"),
        Some([0.18, 0.3, 0.75, 1.0])
    );
}

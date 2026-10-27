//! Graph materials in the renderer (Phase 74, ADR 0117).
//!
//! - The template materials drawn through their graphs (`ackee_material::template`) render
//!   byte for byte what the templates render: lit, unlit, masked and transparent, with every map
//!   a template has, global parameters, parallax and a detail normal, in forward on both tiers
//!   and in the deferred pipeline.
//! - Every pipeline a graph draws with is built when it is registered: drawing frames builds
//!   none.
//! - A graph of its own -- a dissolve -- cuts its mask out of the forward pass, the pre-pass and
//!   the shadow, and its colour is the CPU evaluator's.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use std::collections::BTreeMap;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_material::template::{TemplateKind, TemplateMaterial, template_graph};
use ackee_material::{CompileOptions, ParameterBlock, Tier as GraphTier};
use ackee_render::{
    Camera, DirectionalLight, Exposure, GraphMaterial, GraphShader, MaterialDesc, MaterialTemplate,
    MaterialTexture, MeshRenderer, PostSettings, RenderError, RenderPipeline, Renderer,
    TextureOptions, Tier,
};
use ackee_scene::Transform;

const SIZE: u32 = 128;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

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

/// A 16×16 image of smooth gradients with a pattern in it.
fn image(seed: u32, alpha: bool) -> ImageData {
    let mut rgba8 = Vec::new();
    for y in 0..16u32 {
        for x in 0..16u32 {
            let v = |k: u32| {
                ((x * 13 + y * 7 + seed * 31 + k * 5).wrapping_mul(2_654_435_761) >> 24) as u8
            };
            let a = if alpha { (x * 16) as u8 } else { 255 };
            rgba8.extend_from_slice(&[v(0), v(1), 128u8.saturating_add(v(2) / 2), a]);
        }
    }
    ImageData {
        width: 16,
        height: 16,
        rgba8,
    }
}

fn map(renderer: &mut Renderer, seed: u32, srgb: bool, alpha: bool) -> Option<MaterialTexture> {
    let options = if srgb {
        TextureOptions::COLOR
    } else {
        TextureOptions::DATA
    };
    Some(MaterialTexture::from(
        renderer.upload_texture_with(&image(seed, alpha), options),
    ))
}

/// What a template material is, as `ackee_material::template` reads it, with the clamps the
/// renderer's uniform applies.
fn template_of(desc: &MaterialDesc) -> TemplateMaterial {
    let maps = [
        desc.base_color_texture,
        desc.normal_texture,
        desc.metallic_roughness_texture,
        desc.occlusion_texture,
        desc.emissive_texture,
        desc.clearcoat_texture,
        desc.sheen_texture,
        desc.layer_texture,
        desc.height_texture,
        desc.detail_normal_texture,
    ]
    .map(|m| m.is_some());
    TemplateMaterial {
        kind: match desc.template {
            MaterialTemplate::Unlit => TemplateKind::Unlit,
            MaterialTemplate::Masked => TemplateKind::Masked,
            MaterialTemplate::Transparent => TemplateKind::Transparent,
            _ => TemplateKind::Lit,
        },
        maps,
        base_color: desc.base_color,
        metallic: desc.metallic.clamp(0.0, 1.0),
        roughness: desc.roughness.clamp(0.04, 1.0),
        normal_scale: desc.normal_scale,
        height_scale: desc.height_scale.max(0.0),
        detail_scale: desc.detail_scale.max(1e-3),
        detail_strength: desc.detail_strength.clamp(0.0, 1.0),
        alpha_cutoff: desc.alpha_cutoff,
        double_sided: desc.double_sided,
        base_color_parameter: desc.base_color_parameter.map(|_| "tint".to_owned()),
        roughness_parameter: desc.roughness_parameter.map(|_| "gloss".to_owned()),
        layered: false,
    }
}

fn compile(
    asset: &ackee_material::GraphAsset,
    tier: GraphTier,
) -> ackee_material::CompiledMaterial {
    let switches = BTreeMap::new();
    ackee_material::compile_material(
        asset,
        CompileOptions {
            tier,
            switches: &switches,
            loader: &|p| Err(format!("no `{p}`")),
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

/// Registers a graph and answers the material that draws it, over `base`.
fn graph_material(
    renderer: &mut Renderer,
    asset: &ackee_material::GraphAsset,
    base: MaterialDesc,
) -> MaterialDesc {
    let full = compile(asset, GraphTier::Full);
    let downlevel = compile(asset, GraphTier::Downlevel);
    let template = match full.program.settings.blend {
        ackee_material::Blend::Masked => MaterialTemplate::Masked,
        ackee_material::Blend::Translucent => MaterialTemplate::Transparent,
        ackee_material::Blend::Opaque if full.program.settings.unlit => MaterialTemplate::Unlit,
        ackee_material::Blend::Opaque => MaterialTemplate::Lit,
    };
    let id = renderer
        .register_material_graph(GraphShader {
            name: "test graph".into(),
            full: full.wgsl.clone(),
            downlevel: Some(downlevel.wgsl.clone()),
            template,
        })
        .unwrap_or_else(|e| panic!("{e}"));
    let block = ParameterBlock::new(&full.program, &BTreeMap::new());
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

/// A textured sphere and floor under a shadowing sun, seen from above the floor.
fn scene(renderer: &mut Renderer, sphere: MaterialDesc, floor: MaterialDesc) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.2, 3.2).looking_at(Vec3::new(0.0, 0.3, 0.0), Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            clear_color: [0.05, 0.05, 0.08, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.5, -0.8, -0.4).normalize(), Vec3::Y),
        DirectionalLight {
            intensity: 0.6,
            color: [1.0; 3],
            ambient: [0.05; 3],
            shadows: true,
            ..Default::default()
        },
    ));
    let sphere_mesh = renderer.upload_mesh(&MeshData::sphere(0.8, 48, 24));
    let floor_mesh = renderer.upload_mesh(&MeshData::plane(6.0, 3.0));
    let sphere = renderer.create_material(sphere);
    let floor = renderer.create_material(floor);
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.8, 0.0),
        MeshRenderer {
            mesh: sphere_mesh,
            material: sphere,
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor_mesh,
            material: floor,
        },
    ));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    // Two frames, so everything temporal has a history to agree on.
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The template materials the comparison draws: every map, factors off one, global
/// parameters, parallax and a detail normal, and each way a template blends.
fn templates(renderer: &mut Renderer) -> Vec<(&'static str, MaterialDesc)> {
    let tint = renderer.material_parameter_slot("tint");
    let gloss = renderer.material_parameter_slot("gloss");
    renderer.set_material_parameter("tint", [0.9, 0.8, 0.7, 1.0]);
    renderer.set_material_parameter("gloss", [0.8, 1.0, 1.0, 1.0]);
    let everything = MaterialDesc {
        base_color: [0.9, 0.85, 0.8, 1.0],
        base_color_texture: map(renderer, 1, true, false),
        metallic: 0.3,
        roughness: 0.55,
        metallic_roughness_texture: map(renderer, 2, false, false),
        normal_texture: map(renderer, 3, false, false),
        normal_scale: 0.8,
        occlusion_texture: map(renderer, 4, false, false),
        occlusion_strength: 0.7,
        emissive: [0.2, 0.1, 0.05],
        emissive_texture: map(renderer, 5, true, false),
        base_color_parameter: tint,
        roughness_parameter: gloss,
        ..Default::default()
    };
    let relief = MaterialDesc {
        base_color_texture: map(renderer, 6, true, false),
        normal_texture: map(renderer, 7, false, false),
        height_texture: map(renderer, 8, false, false),
        height_scale: 0.04,
        detail_normal_texture: map(renderer, 9, false, false),
        detail_scale: 6.0,
        detail_strength: 0.5,
        ..Default::default()
    };
    let plain = MaterialDesc {
        base_color: [0.3, 0.5, 0.7, 1.0],
        roughness: 0.35,
        ..Default::default()
    };
    let masked = MaterialDesc {
        template: MaterialTemplate::Masked,
        base_color_texture: map(renderer, 10, true, true),
        alpha_cutoff: 0.4,
        double_sided: true,
        ..Default::default()
    };
    let unlit = MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color_texture: map(renderer, 11, true, false),
        emissive: [0.3, 0.2, 0.1],
        ..Default::default()
    };
    let transparent = MaterialDesc {
        template: MaterialTemplate::Transparent,
        base_color: [0.4, 0.7, 0.3, 0.5],
        roughness: 0.2,
        ..Default::default()
    };
    vec![
        ("every map", everything),
        ("parallax and detail", relief),
        ("factors only", plain),
        ("masked", masked),
        ("unlit", unlit),
        ("transparent", transparent),
    ]
}

fn differing_pixels(a: &ImageData, b: &ImageData) -> usize {
    a.rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba8.as_chunks::<4>().0)
        .filter(|(x, y)| x != y)
        .count()
}

#[test]
fn templates_drawn_as_their_graphs_render_byte_identically() {
    let _guard = gpu_lock();
    let mut report = Vec::new();
    for (tier, pipeline) in [
        (Tier::Full, RenderPipeline::Forward),
        (Tier::Downlevel, RenderPipeline::Forward),
        (Tier::Full, RenderPipeline::Deferred),
    ] {
        let Some(mut renderer) = headless_renderer(tier) else {
            return;
        };
        renderer.set_render_pipeline(Some(pipeline));
        for (name, desc) in templates(&mut renderer) {
            let floor = MaterialDesc {
                base_color: [0.6, 0.6, 0.6, 1.0],
                ..Default::default()
            };
            let world = scene(&mut renderer, desc, floor);
            let template = render(&mut renderer, &world);
            let asset = template_graph(&template_of(&desc)).expect("converts");
            let graph = graph_material(&mut renderer, &asset, desc);
            let world = scene(&mut renderer, graph, floor);
            let drawn = render(&mut renderer, &world);
            let differing = differing_pixels(&template, &drawn);
            let ssim = ackee_render::testing::ssim(&template, &drawn);
            report.push(format!(
                "{tier:?} {pipeline:?} {name}: {differing} pixels differ, SSIM {ssim:.6}"
            ));
            assert_eq!(
                differing, 0,
                "{tier:?} {pipeline:?} {name}: the graph renders what the template does"
            );
        }
    }
    println!("{}", report.join("\n"));
}

/// A dissolve: noise over the world position against a threshold, masked, with a glowing
/// edge where it is about to go.
fn dissolve() -> ackee_material::GraphAsset {
    use ackee_material::template::{GraphBuilder, flag, number, text, vector};
    let mut g = GraphBuilder::new();
    let out = g.node(
        "Surface",
        &[],
        &[("blend", text("Masked")), ("two_sided", flag(true))],
    );
    let noise = g.node(
        "Noise",
        &[("Scale", number(4.0))],
        &[("octaves", number(2.0))],
    );
    let threshold = g.node(
        "ScalarParameter",
        &[],
        &[("name", text("Amount")), ("default", number(0.5))],
    );
    let mask = g.node("Subtract", &[], &[]);
    g.wire(noise, "Out", mask, "A");
    g.wire(threshold, "Out", mask, "B");
    let shifted = g.node("Add", &[("B", number(0.5))], &[]);
    g.wire(mask, "Out", shifted, "A");
    g.wire(shifted, "Out", out, "OpacityMask");
    let edge = g.node(
        "SmoothStep",
        &[("Min", number(0.08)), ("Max", number(0.0))],
        &[],
    );
    g.wire(mask, "Out", edge, "X");
    let glow = g.node(
        "VectorParameter",
        &[],
        &[
            ("name", text("Glow")),
            ("default", vector(&[4.0, 1.2, 0.2, 1.0])),
        ],
    );
    let emissive = g.node("Multiply", &[], &[]);
    g.wire(glow, "RGB", emissive, "A");
    g.wire(edge, "Out", emissive, "B");
    g.wire(emissive, "Out", out, "Emissive");
    let colour = g.node(
        "VectorParameter",
        &[],
        &[
            ("name", text("Color")),
            ("default", vector(&[0.2, 0.3, 0.8, 1.0])),
        ],
    );
    g.wire(colour, "RGB", out, "BaseColor");
    g.asset()
}

#[test]
fn a_dissolve_cuts_its_mask_from_every_pass_and_no_pipeline_is_built_while_drawing() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            return;
        };
        let asset = dissolve();
        // A graph's emissive is its own: the uniform's factor that multiplies it is one.
        let base = MaterialDesc {
            emissive: [1.0; 3],
            ..Default::default()
        };
        let graph = graph_material(&mut renderer, &asset, base);
        let amount = compile(&asset, GraphTier::Full)
            .program
            .parameter("Amount")
            .expect("the dissolve has an amount");
        let (built, seconds) = renderer.material_graph_pipelines();
        assert!(
            built >= 6,
            "{tier:?}: a graph builds its pipelines when registered"
        );
        println!(
            "{tier:?}: one graph, {built} pipelines in {:.1} ms",
            seconds * 1000.0
        );
        let floor = MaterialDesc {
            base_color: [0.6, 0.6, 0.6, 1.0],
            ..Default::default()
        };
        // The sphere's own blue, whole, half dissolved and gone: three values of one parameter
        // of one material, and no pipeline built for any of them.
        let blue_at = |renderer: &mut Renderer, value: f32| {
            let mut desc = graph;
            if let Some(g) = desc.graph.as_mut() {
                g.parameters[amount][0] = value;
            }
            let world = scene(renderer, desc, floor);
            let frame = render(renderer, &world);
            let mut blue = 0usize;
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let p = frame.pixel(x, y);
                    if i32::from(p[2]) > i32::from(p[0]) + 30 && p[2] > 40 {
                        blue += 1;
                    }
                }
            }
            blue
        };
        let whole = blue_at(&mut renderer, -1.0);
        let half = blue_at(&mut renderer, 0.5);
        let gone = blue_at(&mut renderer, 1.2);
        println!("{tier:?}: blue pixels whole {whole}, half {half}, gone {gone}");
        assert_eq!(renderer.material_graph_pipelines().0, built, "{tier:?}");
        assert!(whole > 1000, "{tier:?}: the sphere is drawn ({whole})");
        // Some of it is gone and some kept (the glowing rim along every cut is not blue, so
        // half the noise is less than half the pixels).
        assert!(
            half * 20 > whole && half * 20 < whole * 19,
            "{tier:?}: part of it dissolves ({half} of {whole})"
        );
        assert_eq!(gone, 0, "{tier:?}: dissolved completely");
    }
}

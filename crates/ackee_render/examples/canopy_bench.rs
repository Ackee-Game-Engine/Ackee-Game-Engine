//! What a forest's canopies cost drawn three ways, for Phase 86d's "measure, then build what
//! wins" (ADR 0122, `docs/perf.md`).
//!
//! The island's palm (`samples/terrain_assets/models/palm.glb`: 840 triangles of two-sided
//! cut-out fronds and trunk, one masked material) is planted `--count` times on a jittered grid
//! over a square `--extent` metres across, and the camera stands two metres up at one corner
//! looking across it, as a player in a wood does. A shadowing sun draws four cascades. Each way
//! of drawing the canopies is warmed up and then timed, and the GPU passes are printed as both
//! frame time and frame rate:
//!
//! - `foliage`: the terrain sample's foliage layer, as `palm.foliage.ron` sets it: the palm to
//!   40 m, `palm_mid` to 110 m, `palm_far` to 200 m, and from 160 m an octahedral impostor baked
//!   from it (Phase 51g, 77a's far level), culled at 450 m.
//! - `virtual`: every palm within 450 m as a virtual model: one cluster DAG, its cut chosen per
//!   instance by the screen error, its fronds alpha-tested in the raster and the cascades
//!   (Phase 86a).
//! - `hybrid`: the virtual palms out to 160 m, and the foliage layer's impostors past it.
//! - `layer`: the foliage layer drawn as virtual geometry (`FoliageLayerDesc::virtual_geometry`),
//!   which is `virtual` without an entity a palm: what Phase 86d built once `virtual` won.
//!
//! ```text
//! cargo run -p ackee_render --example canopy_bench -- [--count 20000] [--extent 900]
//!     [--width 1920] [--height 1080] [--warmup 60] [--frames 240]
//! ```
//!
//! `WGPU_BACKEND=dx12` (with DXC beside the binary or on `PATH`) measures D3D12.

use std::time::{Duration, Instant};

use ackee_asset::{AlphaMode, ModelData};
use ackee_core::Handle;
use ackee_core::math::{Quat, Vec3};
use ackee_core::profile;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, FoliageDesc, FoliageImpostor, FoliageInstanceDesc, FoliageLayerDesc,
    FoliageLodDesc, FoliageRenderer, GpuMesh, ImpostorSettings, Material, MaterialDesc,
    MaterialTemplate, MaterialTexture, PostSettings, Renderer, TextureOptions, VirtualMesh,
    VirtualMeshRenderer,
};
use ackee_scene::Transform;

struct Options {
    count: usize,
    extent: f32,
    width: u32,
    height: u32,
    warmup: usize,
    frames: usize,
}

fn options() -> Options {
    let mut options = Options {
        count: 20_000,
        extent: 900.0,
        width: 1920,
        height: 1080,
        warmup: 60,
        frames: 240,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || {
            args.next()
                .and_then(|value| value.parse::<f64>().ok())
                .expect("a number")
        };
        match arg.as_str() {
            "--count" => options.count = number() as usize,
            "--extent" => options.extent = number() as f32,
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--warmup" => options.warmup = number() as usize,
            "--frames" => options.frames = number() as usize,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// Where the palm and its coarser levels are.
fn model_path(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/terrain_assets/models")
        .join(name)
}

fn load(name: &str) -> ModelData {
    ackee_asset::load_gltf(model_path(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// The model's first material as the renderer's: its base colour map, cut out where the file
/// says, from both sides where it says.
fn material(renderer: &mut Renderer, model: &ModelData) -> Handle<Material> {
    let data = &model.materials[0];
    let texture = data.base_color_texture.map(|reference| MaterialTexture {
        texture: renderer
            .upload_texture_data(&model.images[reference.image], TextureOptions::COLOR),
        uv_set: reference.uv_set,
    });
    renderer.create_material(MaterialDesc {
        template: match data.alpha_mode {
            AlphaMode::Mask => MaterialTemplate::Masked,
            _ => MaterialTemplate::Lit,
        },
        alpha_cutoff: data.alpha_cutoff,
        double_sided: data.double_sided,
        base_color: data.base_color_factor,
        base_color_texture: texture,
        metallic: data.metallic_factor,
        roughness: data.roughness_factor,
        ..Default::default()
    })
}

/// A model's one primitive, placed by its node, as a mesh the renderer draws.
fn mesh(renderer: &mut Renderer, model: &ModelData) -> Handle<GpuMesh> {
    let primitive = &model.primitives[0];
    let mut data = primitive.mesh.clone();
    let transform = ackee_core::math::Mat4::from_cols_array_2d(&primitive.transform);
    for position in &mut data.positions {
        *position = transform.transform_point3(Vec3::from(*position)).to_array();
    }
    renderer.upload_mesh(&data)
}

/// The palm cooked into a cluster DAG, its pages written where the VFS reads them.
fn virtual_palm(renderer: &mut Renderer, model: &ModelData) -> Handle<VirtualMesh> {
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/canopy_bench");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let dag = ackee_asset::virtual_geometry::build(model).expect("a DAG");
    let asset = scratch.join("palm.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    for (index, page) in dag.pages.iter().enumerate() {
        std::fs::write(
            ackee_geometry::page_name(&asset, index as u32),
            ackee_geometry::encode_page(page),
        )
        .unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    println!(
        "palm: {} triangles, {} clusters in {} levels and {} pages",
        header.source_triangles,
        header.clusters.len(),
        header.levels,
        header.pages.len()
    );
    renderer
        .upload_virtual_mesh(&asset, &header, Vec::new(), None)
        .expect("a GPU-driven renderer")
}

/// A small deterministic hash, for the planting.
fn hash(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// The palms: a jittered grid over the square, each turned and scaled a little, as the
/// foliage painter plants them.
fn planting(options: &Options) -> Vec<FoliageInstanceDesc> {
    let side = (options.count as f32).sqrt().ceil() as usize;
    let spacing = options.extent / side as f32;
    let mut palms = Vec::with_capacity(options.count);
    for index in 0..options.count {
        let (x, z) = (index % side, index / side);
        let i = index as u32;
        palms.push(FoliageInstanceDesc {
            position: Vec3::new(
                (x as f32 + hash(i * 3)) * spacing,
                0.0,
                -(z as f32 + hash(i * 3 + 1)) * spacing,
            ),
            rotation: Quat::from_rotation_y(hash(i * 3 + 2) * std::f32::consts::TAU),
            scale: 0.9 + hash(i * 7) * 0.35,
        });
    }
    palms
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Foliage,
    Virtual,
    Hybrid,
    Layer,
}

/// The cull distance, impostor distance and fade of `palm.foliage.ron`.
const CULL: f32 = 450.0;
const IMPOSTOR: f32 = 160.0;
const FADE: f32 = 30.0;

struct Measured {
    way: Way,
    frame: Duration,
    passes: Vec<(String, Duration)>,
    clusters: u32,
    instances: u32,
}

fn both(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    format!("{ms:.3} ms ({:.0} fps)", 1000.0 / ms.max(1e-6))
}

fn measure(renderer: &mut Renderer, world: &World, way: Way, options: &Options) -> Measured {
    let scope = renderer
        .device()
        .push_error_scope(wgpu::ErrorFilter::Validation);
    let frame = |renderer: &mut Renderer| {
        let start = Instant::now();
        renderer.render_world(world).expect("the frame renders");
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        start.elapsed()
    };
    for _ in 0..options.warmup {
        frame(renderer);
        renderer.finish_virtual_streaming();
    }
    profile::set_capacity(options.frames + 8);
    profile::clear();
    profile::set_enabled(true);
    let mut times = Vec::with_capacity(options.frames);
    for index in 0..options.frames {
        profile::begin_frame(index as u64);
        times.push(frame(renderer));
        profile::end_frame();
    }
    for _ in 0..4 {
        frame(renderer);
    }
    profile::set_enabled(false);
    if let Some(error) = pollster::block_on(scope.pop()) {
        panic!("{way:?} raised a validation error: {error}");
    }
    let stats = renderer.stats();
    let mut passes: Vec<(String, Duration, u32)> = Vec::new();
    for record in profile::frames() {
        for scope in record
            .scopes
            .iter()
            .filter(|s| s.thread == profile::GPU_THREAD)
        {
            match passes.iter_mut().find(|(name, ..)| *name == scope.name) {
                Some((_, total, count)) => {
                    *total += scope.duration;
                    *count += 1;
                }
                None => passes.push((scope.name.to_string(), scope.duration, 1)),
            }
        }
    }
    times.sort();
    Measured {
        way,
        frame: times[times.len() / 2],
        passes: passes
            .into_iter()
            .map(|(name, total, count)| (name, total / count))
            .collect(),
        clusters: stats.vg_clusters,
        instances: stats.vg_instances,
    }
}

fn main() {
    let options = options();
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    renderer.set_post_settings(PostSettings {
        ambient_occlusion: None,
        bloom_intensity: 0.0,
        ..Default::default()
    });
    renderer.set_shadow_settings(ackee_render::shadows::ShadowSettings {
        cascades: 4,
        ..Default::default()
    });
    let near = load("palm.glb");
    let mid = load("palm_mid.glb");
    let far = load("palm_far.glb");
    let palm_material = material(&mut renderer, &near);
    let lods = [&near, &mid, &far].map(|model| mesh(&mut renderer, model));
    let impostor = renderer.bake_impostor(&[(lods[0], palm_material)], ImpostorSettings::default());
    let palm = virtual_palm(&mut renderer, &near);
    let palms = planting(&options);
    let camera_at = Vec3::new(4.0, 2.0, 4.0);
    let reach = |palm: &FoliageInstanceDesc| palm.position.distance(camera_at);

    let layer = |lods_on: bool, drawn_as: Option<Handle<VirtualMesh>>| FoliageLayerDesc {
        lods: match lods_on {
            true => vec![
                FoliageLodDesc {
                    mesh: lods[0],
                    material: palm_material,
                    distance: 40.0,
                },
                FoliageLodDesc {
                    mesh: lods[1],
                    material: palm_material,
                    distance: 110.0,
                },
                FoliageLodDesc {
                    mesh: lods[2],
                    material: palm_material,
                    distance: 200.0,
                },
            ],
            // The hybrid's layer draws its impostors alone: the meshes are the clusters', so
            // its only level is drawn nowhere (a distance of nothing).
            false => vec![FoliageLodDesc {
                mesh: lods[2],
                material: palm_material,
                distance: 0.0,
            }],
        },
        cull_distance: CULL,
        shadows: true,
        wind_strength: 0.06,
        wind_frequency: 0.5,
        impostor: Some(FoliageImpostor {
            impostor,
            distance: IMPOSTOR,
            fade: FADE,
        }),
        virtual_geometry: drawn_as,
        leaf: Default::default(),
    };

    let world_for = |renderer: &mut Renderer, way: Way| {
        let mut world = World::new();
        let patch = |renderer: &mut Renderer,
                     world: &mut World,
                     lods_on: bool,
                     drawn_as: Option<Handle<VirtualMesh>>| {
            let foliage = renderer.create_foliage(&FoliageDesc {
                ground: None,
                layers: vec![layer(lods_on, drawn_as)],
            });
            renderer.set_foliage_patch(foliage, 0, 0, &palms);
            world.spawn_bundle((Transform::default(), FoliageRenderer { foliage }));
        };
        match way {
            Way::Foliage => patch(renderer, &mut world, true, None),
            Way::Layer => patch(renderer, &mut world, true, Some(palm)),
            Way::Virtual | Way::Hybrid => {
                let limit = match way {
                    Way::Virtual => CULL,
                    _ => IMPOSTOR + FADE,
                };
                for p in palms.iter().filter(|p| reach(p) < limit) {
                    world.spawn_bundle((
                        Transform {
                            translation: p.position,
                            rotation: p.rotation,
                            scale: Vec3::splat(p.scale),
                        },
                        VirtualMeshRenderer {
                            asset: palm,
                            material: palm_material,
                        },
                    ));
                }
                if way == Way::Hybrid {
                    patch(renderer, &mut world, false, None);
                }
            }
        }
        world.spawn_bundle((
            Transform::from_translation(camera_at).looking_at(
                Vec3::new(options.extent * 0.5, 2.0, -options.extent * 0.5),
                Vec3::Y,
            ),
            Camera {
                far: 600.0,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3), Vec3::Y),
            DirectionalLight::default(),
        ));
        world
    };

    let info = renderer.info();
    println!(
        "{} ({}), {}x{}, {} palms over {} m",
        info.adapter_name,
        info.backend,
        options.width,
        options.height,
        palms.len(),
        options.extent
    );
    let ways = [Way::Foliage, Way::Virtual, Way::Hybrid, Way::Layer];
    let worlds: Vec<World> = ways
        .iter()
        .map(|&way| world_for(&mut renderer, way))
        .collect();
    let mut results = Vec::new();
    for round in 0..2 {
        for (way, world) in ways.iter().zip(&worlds) {
            let measured = measure(&mut renderer, world, *way, &options);
            if round == 1 {
                results.push(measured);
            }
        }
    }
    for measured in &results {
        let clusters = match measured.way {
            Way::Foliage => String::new(),
            _ => format!(
                "; {} virtual instances, {} clusters",
                measured.instances, measured.clusters
            ),
        };
        println!(
            "{:?}: frame (median) {}{clusters}",
            measured.way,
            both(measured.frame),
        );
        let mut total = Duration::ZERO;
        for (name, time) in &measured.passes {
            total += *time;
            if time.as_secs_f64() > 0.02e-3 {
                println!("    {name:<32} {}", both(*time));
            }
        }
        println!("  {:<34} {}", "GPU total", both(total));
    }
}

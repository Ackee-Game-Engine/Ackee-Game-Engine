//! What displacement costs on rock and ground close-ups, drawn four ways, for Phase 86f's
//! "measured first" (ADR 0122, `docs/perf.md`).
//!
//! Two close-ups at 1920 × 1080, each filling the frame from a couple of metres away under a
//! shadowing sun:
//!
//! - **rock**: the island's `rock_a.glb` (5,120 triangles) with its rock maps, scaled to three
//!   metres;
//! - **ground**: a 6 m square of ground (a 64 × 64 grid, 8,192 triangles) with the island's
//!   rocky ground maps tiled over it, seen from head height as a terrain close-up is.
//!
//! Each is drawn four ways:
//!
//! - `normal map`: the mesh and its normal map, which is what the island draws today;
//! - `parallax`: the same with a height map and parallax occlusion (`MaterialDesc::height_texture`),
//!   the vertex path's way of faking depth;
//! - `displaced`: the mesh subdivided and displaced by the height map at cook time
//!   (`ackee_geometry::displace`), drawn as an ordinary mesh;
//! - `displaced virtual`: the same displaced mesh as a cluster DAG (virtual geometry).
//!
//! The island has no height maps, so the height is the albedo's luminance, contrast-stretched:
//! crevices are dark. Close enough to measure what a height map costs, which is the question.
//!
//! ```text
//! cargo run -p ackee_render --example displacement_bench -- [--levels 4] [--scale 0.06]
//!     [--warmup 60] [--frames 240]
//! ```

use std::time::{Duration, Instant};

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec2, Vec3};
use ackee_core::profile;
use ackee_ecs::World;
use ackee_geometry::displace::{Displacement, displace};
use ackee_geometry::{Mesh, Part, Vertex};
use ackee_render::{
    Camera, DirectionalLight, GpuMesh, Material, MaterialDesc, MaterialTexture, MeshRenderer,
    PostSettings, Renderer, TextureOptions, VirtualMeshRenderer, VirtualSettings,
};
use ackee_scene::Transform;

struct Options {
    levels: u32,
    scale: f32,
    warmup: usize,
    frames: usize,
}

fn options() -> Options {
    let mut options = Options {
        levels: 4,
        scale: 0.06,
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
            "--levels" => options.levels = number() as u32,
            "--scale" => options.scale = number() as f32,
            "--warmup" => options.warmup = number() as usize,
            "--frames" => options.frames = number() as usize,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

fn assets() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/terrain_assets")
}

fn image(name: &str) -> ImageData {
    ackee_asset::load_image(assets().join("textures").join(name))
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// A height map out of an albedo: its luminance, stretched to fill 0 to 1.
fn height_from(albedo: &ImageData) -> ImageData {
    let luminance: Vec<f32> = albedo
        .rgba8
        .chunks(4)
        .map(|p| 0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]))
        .collect();
    let (low, high) = luminance
        .iter()
        .fold((f32::MAX, f32::MIN), |(l, h), &v| (l.min(v), h.max(v)));
    let rgba8 = luminance
        .iter()
        .flat_map(|&v| {
            let h = ((v - low) / (high - low).max(1.0) * 255.0) as u8;
            [h, h, h, 255]
        })
        .collect();
    ImageData {
        width: albedo.width,
        height: albedo.height,
        rgba8,
    }
}

/// Samples a height map bilinearly, wrapping, at a UV.
fn sample(height: &ImageData, uv: Vec2) -> f32 {
    let (w, h) = (height.width as f32, height.height as f32);
    let x = (uv.x * w - 0.5).rem_euclid(w);
    let y = (uv.y * h - 0.5).rem_euclid(h);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |x: f32, y: f32| {
        let (x, y) = (x as u32 % height.width, y as u32 % height.height);
        f32::from(height.pixel(x, y)[0]) / 255.0
    };
    let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1.0, y0) * fx;
    let bottom = at(x0, y0 + 1.0) * (1.0 - fx) + at(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bottom * fy
}

fn to_geometry(data: &MeshData, transform: Mat4) -> Mesh {
    let normal_matrix = transform.inverse().transpose();
    Mesh {
        vertices: (0..data.positions.len())
            .map(|i| {
                let t = data
                    .tangents
                    .get(i)
                    .copied()
                    .unwrap_or([1.0, 0.0, 0.0, 1.0]);
                let t3 = transform.transform_vector3(Vec3::new(t[0], t[1], t[2]));
                Vertex {
                    position: transform
                        .transform_point3(Vec3::from(data.positions[i]))
                        .to_array(),
                    normal: normal_matrix
                        .transform_vector3(Vec3::from(data.normals[i]))
                        .normalize_or_zero()
                        .to_array(),
                    uv: data.uvs.get(i).copied().unwrap_or([0.0, 0.0]),
                    tangent: [t3.x, t3.y, t3.z, t[3]],
                    uv1: [0.0, 0.0],
                }
            })
            .collect(),
        indices: data.indices.clone(),
    }
}

fn to_mesh_data(mesh: &Mesh) -> MeshData {
    MeshData {
        positions: mesh.vertices.iter().map(|v| v.position).collect(),
        normals: mesh.vertices.iter().map(|v| v.normal).collect(),
        uvs: mesh.vertices.iter().map(|v| v.uv).collect(),
        tangents: mesh.vertices.iter().map(|v| v.tangent).collect(),
        indices: mesh.indices.clone(),
        ..Default::default()
    }
}

/// A cluster DAG of `mesh`, uploaded.
fn virtual_mesh(
    renderer: &mut Renderer,
    name: &str,
    mesh: &Mesh,
) -> Handle<ackee_render::VirtualMesh> {
    let scratch = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/displacement_bench")
        .join(name);
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let start = Instant::now();
    let dag = ackee_geometry::build(&[Part {
        mesh: mesh.clone(),
        material: 0,
    }])
    .expect("a DAG");
    let asset = scratch.join("model.ackgeo").to_string_lossy().into_owned();
    std::fs::write(&asset, ackee_geometry::encode(&dag)).unwrap();
    let mut bytes = 0;
    for (index, page) in dag.pages.iter().enumerate() {
        let encoded = ackee_geometry::encode_page(page);
        bytes += encoded.len();
        std::fs::write(ackee_geometry::page_name(&asset, index as u32), encoded).unwrap();
    }
    let header = ackee_geometry::decode(&std::fs::read(&asset).unwrap()).expect("a header");
    println!(
        "  {name}: {} triangles as {} clusters in {} levels, {} pages ({:.1} MB), cooked in {:.1} s",
        header.source_triangles,
        header.clusters.len(),
        header.levels,
        header.pages.len(),
        bytes as f64 / 1e6,
        start.elapsed().as_secs_f64()
    );
    renderer
        .upload_virtual_mesh(&asset, &header, Vec::new(), None)
        .expect("a GPU-driven renderer")
}

#[derive(Clone, Copy)]
enum Draw {
    Mesh(Handle<GpuMesh>, Handle<Material>),
    Virtual(Handle<ackee_render::VirtualMesh>, Handle<Material>),
}

fn both(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    format!("{ms:.3} ms ({:.0} fps)", 1000.0 / ms.max(1e-6))
}

fn measure(renderer: &mut Renderer, world: &World, options: &Options) -> (Duration, Duration) {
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
    let mut times = Vec::new();
    for index in 0..options.frames {
        profile::begin_frame(index as u64);
        times.push(frame(renderer));
        profile::end_frame();
    }
    for _ in 0..4 {
        frame(renderer);
    }
    profile::set_enabled(false);
    let mut gpu = Duration::ZERO;
    let mut frames = 0u32;
    for record in profile::frames() {
        let total: Duration = record
            .scopes
            .iter()
            .filter(|s| s.thread == profile::GPU_THREAD)
            .map(|s| s.duration)
            .sum();
        if total > Duration::ZERO {
            gpu += total;
            frames += 1;
        }
    }
    times.sort();
    (times[times.len() / 2], gpu / frames.max(1))
}

fn main() {
    let options = options();
    let mut renderer = pollster::block_on(Renderer::headless(1920, 1080)).expect("a GPU adapter");
    renderer.set_post_settings(PostSettings {
        ambient_occlusion: None,
        bloom_intensity: 0.0,
        ..Default::default()
    });
    renderer.set_virtual_geometry(VirtualSettings {
        error: 1.0,
        ..renderer.virtual_geometry_settings()
    });
    let info = renderer.info();
    println!(
        "{} ({}), 1920x1080, {} subdivision levels at most, displaced by {} m",
        info.adapter_name, info.backend, options.levels, options.scale
    );

    let rock_model = ackee_asset::load_gltf(assets().join("models/rock_a.glb")).expect("rock_a");
    let rock_scale = 3.0;
    let primitive = &rock_model.primitives[0];
    let rock = to_geometry(
        &primitive.mesh,
        Mat4::from_scale(Vec3::splat(rock_scale)) * Mat4::from_cols_array_2d(&primitive.transform),
    );
    let ground = {
        // A 64 × 64 grid, so the plain mesh is a ground's worth of triangles.
        let mut data = MeshData::default();
        let cells = 64u32;
        for y in 0..=cells {
            for x in 0..=cells {
                let (u, v) = (x as f32 / cells as f32, y as f32 / cells as f32);
                data.positions.push([(u - 0.5) * 6.0, 0.0, (v - 0.5) * 6.0]);
                data.normals.push([0.0, 1.0, 0.0]);
                data.uvs.push([u * 3.0, v * 3.0]);
                data.tangents.push([1.0, 0.0, 0.0, 1.0]);
            }
        }
        let row = cells + 1;
        for y in 0..cells {
            for x in 0..cells {
                let a = y * row + x;
                data.indices
                    .extend_from_slice(&[a, a + row, a + row + 1, a, a + row + 1, a + 1]);
            }
        }
        to_geometry(&data, Mat4::IDENTITY)
    };

    let surfaces = [
        (
            "rock",
            rock,
            "rock",
            Vec3::new(0.0, 1.2, 3.4),
            Vec3::new(0.0, 0.6, 0.0),
        ),
        (
            "ground",
            ground,
            "ground_rock",
            Vec3::new(0.0, 1.7, 2.2),
            Vec3::new(0.0, 0.0, -1.0),
        ),
    ];
    for (name, mesh, maps, eye, target) in surfaces {
        let albedo = image(&format!(
            "{maps}{}.png",
            if maps == "rock" { "_albedo" } else { "" }
        ));
        let normal = image(&format!("{maps}_normal.png"));
        let orm = image(&format!("{maps}_orm.png"));
        let height = height_from(&albedo);
        let albedo_texture = renderer.upload_texture_with(&albedo, TextureOptions::COLOR);
        let normal_texture = renderer.upload_texture_with(&normal, TextureOptions::DATA);
        let orm_texture = renderer.upload_texture_with(&orm, TextureOptions::DATA);
        let height_texture = renderer.upload_texture_with(&height, TextureOptions::DATA);
        let base = MaterialDesc {
            base_color_texture: Some(MaterialTexture::from(albedo_texture)),
            normal_texture: Some(MaterialTexture::from(normal_texture)),
            metallic_roughness_texture: Some(MaterialTexture::from(orm_texture)),
            occlusion_texture: Some(MaterialTexture::from(orm_texture)),
            roughness: 1.0,
            metallic: 0.0,
            ..Default::default()
        };
        let mapped = renderer.create_material(base);
        // The texture's UVs scale differs from the mesh's metres: the parallax depth is in UV
        // units, the displacement in metres, so a tile of the map over `uv_metres` of surface
        // is `scale / uv_metres` deep.
        let uv_metres = match name {
            "rock" => rock_scale,
            _ => 2.0,
        };
        let parallax = renderer.create_material(MaterialDesc {
            height_texture: Some(MaterialTexture::from(height_texture)),
            height_scale: options.scale / uv_metres,
            ..base
        });
        // Displaced geometry carries its own relief: the normal map's would count it twice.
        let flat = renderer.create_material(MaterialDesc {
            normal_texture: None,
            ..base
        });
        println!("{name}: {} triangles", mesh.triangle_count());
        let start = Instant::now();
        let displaced = displace(
            &mesh,
            &Displacement {
                max_edge: 0.0,
                max_levels: options.levels,
                scale: options.scale,
            },
            |uv| sample(&height, uv),
        );
        println!(
            "  displaced: {} triangles in {:.1} s",
            displaced.triangle_count(),
            start.elapsed().as_secs_f64()
        );
        let plain = renderer.upload_mesh(&to_mesh_data(&mesh));
        let displaced_mesh = renderer.upload_mesh(&to_mesh_data(&displaced));
        let displaced_virtual = virtual_mesh(&mut renderer, name, &displaced);
        let ways = [
            ("normal map", Draw::Mesh(plain, mapped)),
            ("parallax", Draw::Mesh(plain, parallax)),
            ("displaced", Draw::Mesh(displaced_mesh, flat)),
            ("displaced virtual", Draw::Virtual(displaced_virtual, flat)),
        ];
        let world_for = |draw: Draw| {
            let mut world = World::new();
            match draw {
                Draw::Mesh(mesh, material) => {
                    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
                }
                Draw::Virtual(asset, material) => {
                    world.spawn_bundle((
                        Transform::default(),
                        VirtualMeshRenderer { asset, material },
                    ));
                }
            }
            world.spawn_bundle((
                Transform::from_translation(eye).looking_at(target, Vec3::Y),
                Camera::default(),
            ));
            world.spawn_bundle((
                Transform::default().looking_at(Vec3::new(-0.5, -0.8, -0.4), Vec3::Y),
                DirectionalLight::default(),
            ));
            world
        };
        let worlds: Vec<World> = ways.iter().map(|(_, draw)| world_for(*draw)).collect();
        let mut results = Vec::new();
        for round in 0..2 {
            for ((way, _), world) in ways.iter().zip(&worlds) {
                let (frame, gpu) = measure(&mut renderer, world, &options);
                if round == 1 {
                    results.push((*way, frame, gpu, renderer.stats().vg_clusters));
                }
                if let (1, Some(dir)) = (round, std::env::var_os("ACKEE_BENCH_OUTPUT")) {
                    renderer
                        .read_pixels()
                        .unwrap()
                        .save_png(
                            std::path::PathBuf::from(dir)
                                .join(format!("{name}_{}.png", way.replace(' ', "_"))),
                        )
                        .unwrap();
                }
            }
        }
        for (way, frame, gpu, clusters) in results {
            let clusters = match way {
                "displaced virtual" => format!(", {clusters} clusters drawn"),
                _ => String::new(),
            };
            println!(
                "  {way:<18} GPU {}, frame (median) {}{clusters}",
                both(gpu),
                both(frame)
            );
        }
    }
}

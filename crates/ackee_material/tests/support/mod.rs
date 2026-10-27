//! The GPU harness: a material graph's generated WGSL run at sample points in a fragment
//! shader, beside the CPU evaluator at the same points.
//!
//! Each pixel of a one-row target is one sample point; the points are a uniform table both
//! sides read, so neither works out its inputs differently from the other. Textures are small,
//! single-level and sampled at that level, which is how the evaluator samples them.

#![allow(dead_code)]

use ackee_material::eval::{Bindings, CpuTexture, SampleContext};
use ackee_material::{Program, Tier, wgsl};

/// Sample points per run.
pub const POINTS: usize = 48;

pub fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The sample points: varied, inside the ranges a surface sees, and away from the edges where
/// a node is discontinuous (a floor at an integer, a step at its edge).
pub fn points() -> Vec<SampleContext> {
    (0..POINTS)
        .map(|i| {
            let f = i as f32;
            let fr = |k: f32, c: f32| ((f * k + c).fract() * 0.9) + 0.05;
            let n = [fr(0.31, 0.1) - 0.5, 1.0, fr(0.47, 0.3) - 0.5];
            let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let e = [0.3 + fr(0.19, 0.2) - 0.5, 0.5, 1.0];
            let el = (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
            SampleContext {
                uv: [fr(0.137, 0.05), fr(0.311, 0.13)],
                uv1: [fr(0.211, 0.4), fr(0.173, 0.7)],
                world_position: [f * 0.17 - 3.93, fr(0.17, 0.2) * 3.0, -fr(0.23, 0.6) * 2.0],
                geometry_normal: [n[0] / nl, n[1] / nl, n[2] / nl],
                to_eye: [e[0] / el, e[1] / el, e[2] / el],
                view_tangent: [e[0] / el * 0.6, e[1] / el * 0.3, (e[2] / el).max(0.4)],
                camera_position: [0.1, 2.0, 5.0],
                screen_uv: [(f + 0.5) / POINTS as f32, 0.5],
                view_depth: 1.0 + f * 0.1,
                time: 1.25 + f * 0.013,
                vertex_color: [
                    0.2 + fr(0.21, 0.0) * 0.8,
                    0.2 + fr(0.33, 0.1) * 0.8,
                    0.2 + fr(0.41, 0.2) * 0.8,
                    1.0,
                ],
                paint: [fr(0.13, 0.0), fr(0.29, 0.5), fr(0.37, 0.25), fr(0.53, 0.75)],
            }
        })
        .collect()
}

/// An 8×8 texture of smooth gradients and a pattern, as bytes.
pub fn texture_bytes(seed: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..8u32 {
        for x in 0..8u32 {
            let v = |k: u32| {
                ((x * 31 + y * 17 + seed * 13 + k * 7).wrapping_mul(2_654_435_761) >> 24) as u8
            };
            out.extend_from_slice(&[v(0), v(1), v(2), 128 + v(3) / 2]);
        }
    }
    out
}

/// Which output of a surface graph a run reads: 0 base colour and opacity, 1 normal and
/// roughness, 2 emissive and metallic, 3 occlusion, opacity mask, clear coat, anisotropy.
pub type Field = u32;

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Gpu {
    pub fn new() -> Option<Self> {
        let instance = wgpu::Instance::default();
        let adapter =
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })) {
                Ok(adapter) => adapter,
                Err(e) => {
                    assert!(
                        std::env::var_os("ACKEE_REQUIRE_GPU").is_none(),
                        "no GPU adapter: {e}"
                    );
                    eprintln!("skipping GPU test: no adapter ({e})");
                    return None;
                }
            };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("material graph tests"),
            ..Default::default()
        }))
        .expect("a device");
        Some(Self { device, queue })
    }

    /// Runs a compiled program's function (`graph_function_0` for a function graph, the
    /// surface field for a surface one) at every point.
    pub fn run(
        &self,
        program: &Program,
        generated: &str,
        bindings: &Bindings,
        textures: &Textures,
        field: Field,
    ) -> Vec<[f32; 4]> {
        let tier_define = ackee_material::tier_define(program.tier);
        let prelude = ackee_material::preprocess(ackee_material::PRELUDE, &[tier_define]);
        let call = match program.domain {
            ackee_graph::MaterialDomain::Function => "return graph_function_0(c);".to_owned(),
            ackee_graph::MaterialDomain::Surface => "let s = graph_surface(c);
    switch field.x {
        case 0u: { return vec4<f32>(s.base_color, s.opacity); }
        case 1u: { return vec4<f32>(s.normal, s.roughness); }
        case 2u: { return vec4<f32>(s.emissive, s.metallic); }
        default: { return vec4<f32>(s.occlusion, s.opacity_mask, s.clear_coat, s.anisotropy); }
    }"
            .to_owned(),
            ackee_graph::MaterialDomain::Decal => {
                "let s = graph_decal(c); return vec4<f32>(s.base_color, s.opacity);".to_owned()
            }
            ackee_graph::MaterialDomain::LightFunction => {
                "return vec4<f32>(graph_light_function(c), 1.0);".to_owned()
            }
            ackee_graph::MaterialDomain::FogDensity => "return graph_fog_density(c);".to_owned(),
            ackee_graph::MaterialDomain::PostProcess => {
                "return graph_post_process(c, vec3<f32>(0.25, 0.5, 0.75));".to_owned()
            }
            ackee_graph::MaterialDomain::Ui => "return graph_ui(c);".to_owned(),
        };
        let source = format!(
            "{prelude}\n{library}\n{generated}\n{harness}",
            library = wgsl::LIBRARY,
            harness = HARNESS.replace("CALL", &call)
        );
        ackee_material::validate_wgsl(&source).unwrap_or_else(|e| panic!("{e}\n{source}"));
        let device = &self.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("material graph harness"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let slots = program.tier.texture_slots();
        let mut entries = vec![
            uniform_entry(0),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ];
        for slot in 0..slots as u32 {
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: 2 + slot,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        entries.push(uniform_entry(12));
        entries.push(uniform_entry(13));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("harness_vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("harness_fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba32Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        // The block: parameters, globals, the scene and the wetness.
        let mut block: Vec<f32> = Vec::new();
        for i in 0..32 {
            let v = bindings
                .parameters
                .get(i)
                .copied()
                .or_else(|| program.parameters.get(i).map(|p| p.default))
                .unwrap_or([0.0; 4]);
            block.extend_from_slice(&v);
        }
        for i in 0..8 {
            block.extend_from_slice(&bindings.globals.get(i).copied().unwrap_or([1.0; 4]));
        }
        let sc = bindings.scene_color;
        block.extend_from_slice(&[sc[0], sc[1], sc[2], bindings.depth_behind]);
        block.extend_from_slice(&[bindings.wetness, 0.0, 0.0, 0.0]);
        let ir = bindings.irradiance;
        block.extend_from_slice(&[ir[0], ir[1], ir[2], 0.0]);
        let mut rows: Vec<f32> = Vec::new();
        for p in points() {
            rows.extend_from_slice(&[p.uv[0], p.uv[1], p.uv1[0], p.uv1[1]]);
            let w = p.world_position;
            rows.extend_from_slice(&[w[0], w[1], w[2], p.time]);
            let n = p.geometry_normal;
            rows.extend_from_slice(&[n[0], n[1], n[2], p.view_depth]);
            let e = p.to_eye;
            rows.extend_from_slice(&[e[0], e[1], e[2], 0.0]);
            let t = p.view_tangent;
            rows.extend_from_slice(&[t[0], t[1], t[2], 0.0]);
            let c = p.camera_position;
            rows.extend_from_slice(&[c[0], c[1], c[2], 0.0]);
            rows.extend_from_slice(&[p.screen_uv[0], p.screen_uv[1], 0.0, 0.0]);
            rows.extend_from_slice(&p.vertex_color);
            rows.extend_from_slice(&p.paint);
        }
        let buffer = |data: &[f32]| {
            let b = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (data.len() * 4) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&b, 0, bytemuck::cast_slice(data));
            b
        };
        let block_buffer = buffer(&block);
        let rows_buffer = buffer(&rows);
        let field_buffer = buffer(&[f32::from_bits(field), 0.0, 0.0, 0.0]);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let white = (vec![255u8; 4], false);
        let views: Vec<wgpu::TextureView> = (0..slots)
            .map(|slot| {
                let (bytes, srgb) = textures[slot].as_ref().unwrap_or(&white);
                self.upload(bytes, *srgb)
            })
            .collect();
        let mut group_entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: block_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ];
        for (slot, view) in views.iter().enumerate() {
            group_entries.push(wgpu::BindGroupEntry {
                binding: 2 + slot as u32,
                resource: wgpu::BindingResource::TextureView(view),
            });
        }
        group_entries.push(wgpu::BindGroupEntry {
            binding: 12,
            resource: rows_buffer.as_entire_binding(),
        });
        group_entries.push(wgpu::BindGroupEntry {
            binding: 13,
            resource: field_buffer.as_entire_binding(),
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &group_entries,
        });
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: POINTS as u32,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (POINTS * 16) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some((POINTS * 16) as u32),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: POINTS as u32,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("mapped"));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finished");
        let data = slice.get_mapped_range().expect("the readback maps");
        let floats: &[f32] = bytemuck::cast_slice(&data);
        floats.as_chunks::<4>().0.to_vec()
    }

    fn upload(&self, bytes: &[u8], srgb: bool) -> wgpu::TextureView {
        let side = if bytes.len() == 4 { 1 } else { 8 };
        let t = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            t.as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
        t.create_view(&Default::default())
    }
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

const HARNESS: &str = r"
struct HarnessRow {
    uvs: vec4<f32>,
    world_time: vec4<f32>,
    normal_depth: vec4<f32>,
    to_eye: vec4<f32>,
    view_tangent: vec4<f32>,
    camera: vec4<f32>,
    screen: vec4<f32>,
    vertex_color: vec4<f32>,
    paint: vec4<f32>,
};

struct HarnessRows {
    rows: array<HarnessRow, 48>,
};

@group(0) @binding(12) var<uniform> harness: HarnessRows;
@group(0) @binding(13) var<uniform> field: vec4<u32>;

@vertex
fn harness_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(i) / 2) * 4.0 - 1.0;
    let y = f32(i32(i) % 2) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn harness_fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let row = harness.rows[u32(position.x)];
    var c: GraphContext;
    c.uv = row.uvs.xy;
    c.uv1 = row.uvs.zw;
    c.world_position = row.world_time.xyz;
    c.time = row.world_time.w;
    c.geometry_normal = row.normal_depth.xyz;
    c.view_depth = row.normal_depth.w;
    c.to_eye = row.to_eye.xyz;
    c.view_tangent = row.view_tangent.xyz;
    c.camera_position = row.camera.xyz;
    c.screen_uv = row.screen.xy;
    c.vertex_color = row.vertex_color;
    c.paint = row.paint;
    c.clip_position = position;
    CALL
}
";

/// The CPU's answer at every point, as the harness reads it.
pub fn cpu(program: &Program, bindings: &Bindings, field: Field) -> Vec<[f32; 4]> {
    let pad = |v: ackee_material::Value| -> [f32; 4] {
        match v.width {
            1 => [v.v[0]; 4],
            2 => [v.v[0], v.v[1], 0.0, 1.0],
            3 => [v.v[0], v.v[1], v.v[2], 1.0],
            _ => v.v,
        }
    };
    points()
        .iter()
        .map(|point| {
            let values = ackee_material::evaluate(program, point, bindings);
            let get = |name: &str| values[program.output(name).expect(name) as usize];
            match program.domain {
                ackee_graph::MaterialDomain::Function => pad(values[program.outputs[0].1 as usize]),
                ackee_graph::MaterialDomain::Surface => {
                    let (a, b) = match field {
                        0 => (get("BaseColor"), get("Opacity")),
                        1 => (get("Normal"), get("Roughness")),
                        2 => (get("Emissive"), get("Metallic")),
                        _ => {
                            return [
                                get("Occlusion").v[0],
                                get("OpacityMask").v[0],
                                get("ClearCoat").v[0],
                                get("Anisotropy").v[0],
                            ];
                        }
                    };
                    [a.v[0], a.v[1], a.v[2], b.v[0]]
                }
                _ => panic!("only function and surface graphs are compared here"),
            }
        })
        .collect()
}

/// The largest difference between the GPU's and the CPU's answers, and where.
pub fn compare(gpu: &[[f32; 4]], cpu: &[[f32; 4]], tolerance: f32) -> Result<f32, String> {
    let mut worst = 0.0f32;
    for (i, (g, c)) in gpu.iter().zip(cpu).enumerate() {
        for lane in 0..4 {
            let d = (g[lane] - c[lane]).abs();
            let allowed = tolerance * (1.0 + c[lane].abs());
            // A NaN on either side fails too.
            if d.is_nan() || d > allowed {
                return Err(format!(
                    "point {i} lane {lane}: GPU {} against CPU {} (difference {d}, allowed {allowed})",
                    g[lane], c[lane]
                ));
            }
            worst = worst.max(d);
        }
    }
    Ok(worst)
}

/// The bytes of each slot's texture and whether it is sRGB, as the GPU is given them.
pub type Textures = [Option<(Vec<u8>, bool)>; 10];

/// Bindings with a texture in every slot the program uses, and the same textures for the GPU.
pub fn textured(program: &Program) -> (Bindings, Textures) {
    let mut bindings = Bindings::default();
    let mut textures: Textures = Default::default();
    for (i, texture) in program.textures.iter().enumerate() {
        let bytes = texture_bytes(i as u32 + 1);
        bindings.textures[texture.slot as usize] =
            Some(CpuTexture::from_rgba8(8, 8, &bytes, texture.srgb));
        textures[texture.slot as usize] = Some((bytes, texture.srgb));
    }
    (bindings, textures)
}

pub fn compile_for(
    asset: &ackee_graph::GraphAsset,
    tier: Tier,
) -> ackee_material::CompiledMaterial {
    compile_with(asset, tier, &|path| Err(format!("no file `{path}`")))
}

pub fn compile_with(
    asset: &ackee_graph::GraphAsset,
    tier: Tier,
    loader: &dyn Fn(&str) -> Result<ackee_graph::GraphAsset, String>,
) -> ackee_material::CompiledMaterial {
    let switches = std::collections::BTreeMap::new();
    ackee_material::compile_material(
        asset,
        ackee_material::CompileOptions {
            tier,
            switches: &switches,
            loader,
        },
    )
    .unwrap_or_else(|e| panic!("{e}"))
}

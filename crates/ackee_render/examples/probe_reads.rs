//! What reading baked light probes costs per pixel, for `docs/perf.md`.
//!
//! A baked probe volume is read the way `probe_corner` in `common/lighting.wgsl` reads it: four
//! texels of the volume's `Rgba16Float` 3D texture a probe, a wrap-around weight from the
//! normal, a visibility weight from the probe's distance to geometry, and the order-1 spherical
//! harmonics evaluated along the normal. One volume is eight probes a pixel, the corners of the
//! cell the pixel is in. Overlapping volumes would read more: this measures 8, 16 (two volumes),
//! 27 (a 3 x 3 x 3 neighbourhood) and 64 (4 x 4 x 4) probes a pixel, and none at all as the
//! floor, in a full-screen pass over a sloped surface that crosses the volume, so neighbouring
//! pixels read neighbouring probes as a real frame's do. The pass's GPU time comes from
//! timestamps around it, averaged over `--frames` frames after a warm-up.
//!
//! ```text
//! cargo run --release -p ackee_render --example probe_reads -- [--width 1920] [--height 1080]
//!     [--frames 300]
//! ```
//!
//! `WGPU_BACKEND` picks the backend (`vulkan`, `dx12`).

use ackee_render::{RenderError, Renderer};

struct Options {
    width: u32,
    height: u32,
    frames: u32,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        frames: 300,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> u32 {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--width" => options.width = number(),
            "--height" => options.height = number(),
            "--frames" => options.frames = number(),
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// The probe grid: as large as a big baked volume gets.
const GRID: [u32; 3] = [48, 16, 48];

/// `READS` is replaced by the neighbourhood the pass reads: `0` none, `1` the cell's eight
/// corners, `2` those of two volumes, `3` a 3 x 3 x 3 neighbourhood, `4` a 4 x 4 x 4 one.
const SHADER: &str = r#"
@group(0) @binding(0) var probes: texture_3d<f32>;

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) index: u32) -> Out {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: Out;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

const GRID: vec3<f32> = vec3<f32>(GRID_X, GRID_Y, GRID_Z);

// One probe, as `probe_corner` reads it, with a trilinear weight already worked out.
fn probe(cell: vec3<i32>, trilinear: f32, position: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let c = clamp(cell, vec3<i32>(0), vec3<i32>(GRID) - vec3<i32>(1));
    let to_probe = vec3<f32>(c) - position;
    let distance = length(to_probe);
    let wrap = (dot(to_probe / max(distance, 1e-4), n) + 1.0) * 0.5;
    let z = c.z * 4;
    let b0 = textureLoad(probes, vec3<i32>(c.x, c.y, z), 0);
    let b1 = textureLoad(probes, vec3<i32>(c.x, c.y, z + 1), 0);
    let b2 = textureLoad(probes, vec3<i32>(c.x, c.y, z + 2), 0);
    let b3 = textureLoad(probes, vec3<i32>(c.x, c.y, z + 3), 0);
    let visibility = clamp(b0.a * b0.a / max(distance * distance, 1e-8), 0.05, 1.0);
    let weight = trilinear * (wrap * wrap + 0.2) * visibility * b1.a;
    let irradiance = b0.rgb * 0.282095 + (b1.rgb * n.y + b2.rgb * n.z + b3.rgb * n.x) * 0.488603;
    return vec4<f32>(max(irradiance, vec3<f32>(0.0)) * weight, weight);
}

// A neighbourhood of `side` probes a side around the pixel's cell, offset by `shift` cells
// (a second, overlapping volume), weighted by a tent over it.
fn neighbourhood(position: vec3<f32>, n: vec3<f32>, side: i32, shift: vec3<f32>) -> vec4<f32> {
    let grid = position + shift;
    let low = vec3<i32>(floor(grid)) - vec3<i32>((side - 2) / 2);
    let f = grid - floor(grid);
    var sum = vec4<f32>(0.0);
    for (var z = 0; z < side; z++) {
        for (var y = 0; y < side; y++) {
            for (var x = 0; x < side; x++) {
                let offset = vec3<i32>(x, y, z);
                let cell = low + offset;
                let d = abs(vec3<f32>(cell) - grid);
                let t = max(vec3<f32>(1.0) - d / f32(side / 2 + 1), vec3<f32>(0.0));
                sum += probe(cell, t.x * t.y * t.z + 1e-3 * f.x, grid, n);
            }
        }
    }
    return sum;
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
    // A surface sloping through the volume: x and z across the screen, y rising along it.
    let position = vec3<f32>(
        2.0 + in.uv.x * (GRID.x - 4.0),
        1.0 + (GRID.y - 3.0) * (0.5 + 0.5 * sin(in.uv.x * 6.0 + in.uv.y * 3.0)),
        2.0 + in.uv.y * (GRID.z - 4.0),
    );
    let n = normalize(vec3<f32>(cos(in.uv.x * 6.0) * 0.5, 1.0, sin(in.uv.y * 3.0) * 0.5));
    var sum = vec4<f32>(0.0);
    switch READS {
        case 1: { sum = neighbourhood(position, n, 2, vec3<f32>(0.0)); }
        case 2: {
            sum = neighbourhood(position, n, 2, vec3<f32>(0.0))
                + neighbourhood(position * 0.5, n, 2, vec3<f32>(0.25, 0.0, 0.25));
        }
        case 3: { sum = neighbourhood(position, n, 3, vec3<f32>(0.0)); }
        case 4: { sum = neighbourhood(position, n, 4, vec3<f32>(0.0)); }
        default: { sum = vec4<f32>(n * 0.5 + 0.5, 1.0); }
    }
    return vec4<f32>(sum.rgb / max(sum.a, 1e-6), 1.0);
}
"#;

/// A float in 0 to 1 as half-float bits (normal numbers only; tiny ones are taken as zero).
fn f16_bits(value: f32) -> u16 {
    if value < 6.2e-5 {
        return 0;
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = (bits >> 13) & 0x3ff;
    ((exponent as u32) << 10 | mantissa) as u16
}

fn main() {
    let options = options();
    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) => panic!("no GPU adapter: {e}"),
        Err(e) => panic!("cannot create a renderer: {e}"),
    };
    let device = renderer.device().clone();
    let queue = renderer.queue().clone();
    let info = renderer.info();
    assert!(
        device.features().contains(wgpu::Features::TIMESTAMP_QUERY),
        "the device writes no timestamps"
    );
    println!(
        "{} ({}), {}x{}, {} frames",
        info.adapter_name, info.backend, options.width, options.height, options.frames
    );

    // The volume: four texels a probe along Z, random coefficients and visibility.
    let [gx, gy, gz] = GRID;
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let unit = ((state >> 40) as f32 / (1u64 << 24) as f32).clamp(0.0, 0.999);
        f16_bits(unit)
    };
    let texels: Vec<u16> = (0..gx * gy * gz * 4 * 4).map(|_| random()).collect();
    let volume = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("probe reads volume"),
        size: wgpu::Extent3d {
            width: gx,
            height: gy,
            depth_or_array_layers: gz * 4,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        volume.as_image_copy(),
        bytemuck::cast_slice(&texels),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(gx * 8),
            rows_per_image: Some(gy),
        },
        wgpu::Extent3d {
            width: gx,
            height: gy,
            depth_or_array_layers: gz * 4,
        },
    );
    let volume_view = volume.create_view(&Default::default());
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("probe reads"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            count: None,
        }],
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("probe reads"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&volume_view),
        }],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("probe reads"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("probe reads target"),
        size: wgpu::Extent3d {
            width: options.width,
            height: options.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let target_view = target.create_view(&Default::default());
    let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
        label: Some("probe reads timestamps"),
        ty: wgpu::QueryType::Timestamp,
        count: 2,
    });
    let resolve = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("probe reads resolve"),
        size: 16,
        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("probe reads readback"),
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let period = f64::from(queue.get_timestamp_period());

    let mut floor = None;
    for (reads, probes) in [(0, 0), (1, 8), (2, 16), (3, 27), (4, 64)] {
        let source = SHADER
            .replace("READS", &reads.to_string())
            .replace("GRID_X", &format!("{gx}.0"))
            .replace("GRID_Y", &format!("{gy}.0"))
            .replace("GRID_Z", &format!("{gz}.0"));
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("probe reads"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("probe reads"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let mut times = Vec::new();
        for frame in 0..options.frames + 30 {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("probe reads"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: Some(wgpu::RenderPassTimestampWrites {
                        query_set: &queries,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: Some(1),
                    }),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.draw(0..3, 0..1);
            }
            encoder.resolve_query_set(&queries, 0..2, &resolve, 0);
            encoder.copy_buffer_to_buffer(&resolve, 0, &readback, 0, 16);
            queue.submit([encoder.finish()]);
            readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the GPU finishes the frame");
            let ticks: [u64; 2] = {
                let data = readback
                    .slice(..)
                    .get_mapped_range()
                    .expect("the read-back maps");
                let words: &[u64] = bytemuck::cast_slice(&data);
                [words[0], words[1]]
            };
            readback.unmap();
            // The first frames warm the caches and the clocks up.
            if frame >= 30 {
                times.push(ticks[1].saturating_sub(ticks[0]) as f64 * period / 1.0e6);
            }
        }
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        let p95 = times[times.len() * 95 / 100];
        let base = *floor.get_or_insert(median);
        let extra = median - base;
        // What the reads would leave of a 60 fps frame.
        let at_60 = 1000.0 / (1000.0 / 60.0 + extra);
        println!(
            "{probes:>2} probes a pixel: median {median:.3} ms (mean {mean:.3}, 95th {p95:.3}), \
             {extra:.3} ms over none; a 16.67 ms (60 fps) frame would become {:.2} ms ({at_60:.1} fps)",
            1000.0 / 60.0 + extra
        );
    }
}

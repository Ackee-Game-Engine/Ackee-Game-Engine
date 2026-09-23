//! The FSR 3.1 port against a synthetic scene.
//!
//! A small renderer draws the scene analytically in a fragment shader: a static background of
//! a rotated checkerboard crossed by thin bright lines (detail between the render size's
//! resolution and the output's), and a striped red disk in front of it that can move. The
//! inputs are drawn at the render size with the jittered projection, one sample per pixel, and
//! carry colour, depth and motion exactly in the engine's conventions (see the crate
//! documentation); the ground truth is the same scene at the output size with 8x8 samples per
//! pixel and no jitter.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU`
//! is set.

use ackee_upscale::bilinear::Bilinear;
use ackee_upscale::fsr3::Fsr3;
use ackee_upscale::{UpscaleInputs, Upscaler, jitter_phases};
use wgpu::util::DeviceExt;

const NEAR: f32 = 0.1;
const FAR: f32 = 100.0;
const VERTICAL_FOV: f32 = 1.0;

const SCENE_SHADER: &str = r#"
struct Scene {
    size: vec2<f32>,
    jitter: vec2<f32>,
    disk_center: vec2<f32>,
    disk_velocity: vec2<f32>,
    near: f32,
    far: f32,
    disk_radius: f32,
    samples: u32,
    motion_scale: f32,
    pad0: f32,
    // Where the background has moved to (NDC) and how far it moved since the last frame.
    pan: vec2<f32>,
    pan_velocity: vec2<f32>,
}

@group(0) @binding(0) var<uniform> scene: Scene;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// NDC with x scaled by the aspect ratio, so the patterns are square.
fn to_scene(ndc: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(ndc.x * scene.size.x / scene.size.y, ndc.y);
}

fn in_disk(ndc: vec2<f32>) -> bool {
    return length(to_scene(ndc) - to_scene(scene.disk_center)) < scene.disk_radius;
}

fn background(ndc: vec2<f32>) -> vec3<f32> {
    let q = to_scene(ndc);
    let c = cos(0.35);
    let s = sin(0.35);
    let r = vec2<f32>(c * q.x - s * q.y, s * q.x + c * q.y);
    let cells = vec2<i32>(floor(r * 18.0));
    var colour = select(vec3<f32>(0.08, 0.09, 0.1), vec3<f32>(0.7, 0.72, 0.75), ((cells.x + cells.y) & 1) == 1);
    if (abs(fract(r.x * 5.0 + 0.5 * r.y) - 0.5) < 0.012) {
        colour = vec3<f32>(1.6, 1.5, 1.2);
    }
    return colour * vec3<f32>(0.8 + 0.2 * q.x, 1.0, 0.9 + 0.1 * q.y);
}

fn disk(ndc: vec2<f32>) -> vec3<f32> {
    let local = to_scene(ndc) - to_scene(scene.disk_center);
    return select(vec3<f32>(1.8, 0.15, 0.1), vec3<f32>(0.9, 0.05, 0.05), fract(local.x * 12.0) > 0.5);
}

fn shade(ndc: vec2<f32>) -> vec3<f32> {
    if (in_disk(ndc)) {
        return disk(ndc);
    }
    return background(ndc - scene.pan);
}

// A D3D-style perspective depth: 0 at the near plane, 1 at the far plane.
fn device_depth(view_z: f32) -> f32 {
    return scene.far / (scene.far - scene.near) * (1.0 - scene.near / view_z);
}

fn pixel_ndc(position: vec2<f32>) -> vec2<f32> {
    let uv = position / scene.size;
    return vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
}

struct Inputs {
    @location(0) colour: vec4<f32>,
    @location(1) depth: vec4<f32>,
    @location(2) motion: vec4<f32>,
}

@fragment
fn fs_inputs(@builtin(position) position: vec4<f32>) -> Inputs {
    // The jittered projection moves the scene by 2 * jitter / size in NDC (+y up), so this
    // pixel's centre sees what is there minus that.
    let ndc = pixel_ndc(position.xy) - 2.0 * scene.jitter / scene.size;
    var out: Inputs;
    out.colour = vec4<f32>(shade(ndc), 1.0);
    if (in_disk(ndc)) {
        out.depth = vec4<f32>(device_depth(5.0), 0.0, 0.0, 0.0);
        // Current minus previous NDC, without the jitter.
        out.motion = vec4<f32>(scene.disk_velocity * scene.motion_scale, 0.0, 0.0);
    } else {
        out.depth = vec4<f32>(device_depth(50.0), 0.0, 0.0, 0.0);
        out.motion = vec4<f32>(scene.pan_velocity * scene.motion_scale, 0.0, 0.0);
    }
    return out;
}

@fragment
fn fs_reference(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var sum = vec3<f32>(0.0);
    let n = scene.samples;
    for (var y = 0u; y < n; y++) {
        for (var x = 0u; x < n; x++) {
            let offset = (vec2<f32>(f32(x), f32(y)) + 0.5) / f32(n) - 0.5;
            sum += shade(pixel_ndc(position.xy + offset));
        }
    }
    return vec4<f32>(sum / f32(n * n), 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    size: [f32; 2],
    jitter: [f32; 2],
    disk_center: [f32; 2],
    disk_velocity: [f32; 2],
    near: f32,
    far: f32,
    disk_radius: f32,
    samples: u32,
    motion_scale: f32,
    pad0: f32,
    pan: [f32; 2],
    pan_velocity: [f32; 2],
    pad1: [f32; 2],
}

/// Where the disk and the background are on a frame and how they moved since the last, and
/// what the upscaler is told about it.
#[derive(Clone, Copy, Debug)]
struct SceneState {
    disk_center: [f32; 2],
    disk_velocity: [f32; 2],
    /// The background's offset (NDC) and its motion since the last frame.
    pan: [f32; 2],
    pan_velocity: [f32; 2],
    /// What the motion the renderer writes is multiplied by: 1, or -1 to tell the upscaler the
    /// wrong direction.
    motion_scale: f32,
    /// What the jitter the upscaler is told is multiplied by, per axis: 1, or -1 to tell it the
    /// wrong way up.
    told_jitter: [f32; 2],
}

const DISK_RADIUS: f32 = 0.25;

fn static_scene(_frame: u32) -> SceneState {
    SceneState {
        disk_center: [0.3, -0.2],
        disk_velocity: [0.0, 0.0],
        pan: [0.0, 0.0],
        pan_velocity: [0.0, 0.0],
        motion_scale: 1.0,
        told_jitter: [1.0, 1.0],
    }
}

/// The disk crosses the screen from the left, 0.03 NDC (about six output pixels at 384) a frame.
fn moving_scene(frame: u32) -> SceneState {
    let velocity = [0.03, 0.0];
    SceneState {
        disk_center: [-0.7 + velocity[0] * frame as f32, 0.1],
        disk_velocity: velocity,
        ..static_scene(frame)
    }
}

/// The camera pans: the background moves a fraction of a pixel a frame, down and to the right,
/// with the disk held still in front of it.
fn panning_scene(frame: u32) -> SceneState {
    let velocity = [0.0061, -0.0043];
    SceneState {
        pan: [velocity[0] * frame as f32, velocity[1] * frame as f32],
        pan_velocity: velocity,
        ..static_scene(frame)
    }
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    timestamps: bool,
}

fn gpu() -> Option<Gpu> {
    // WGPU_BACKEND (and WGPU_DX12_COMPILER) pick the backend, as they do for the engine.
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    })) {
        Ok(adapter) => {
            let info = adapter.get_info();
            println!("adapter: {} ({:?})", info.name, info.backend);
            adapter
        }
        Err(error) => {
            if std::env::var_os("ACKEE_REQUIRE_GPU").is_some() {
                panic!("no GPU adapter: {error}");
            }
            println!("skipping: no GPU adapter ({error})");
            return None;
        }
    };
    let wanted = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    let features = adapter.features() & wanted;
    // The limits the engine's device asks for, so the passes are held to the same budget.
    let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("fsr3 test"),
        required_features: features,
        required_limits: limits,
        ..Default::default()
    }))
    .expect("device");
    Some(Gpu {
        device,
        queue,
        timestamps: features == wanted,
    })
}

struct SceneRenderer {
    layout: wgpu::BindGroupLayout,
    inputs: wgpu::RenderPipeline,
    reference: wgpu::RenderPipeline,
}

impl SceneRenderer {
    fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene"),
            source: wgpu::ShaderSource::Wgsl(SCENE_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let inputs = pipeline(
            "fs_inputs",
            &[
                Some(wgpu::TextureFormat::Rgba16Float.into()),
                Some(wgpu::TextureFormat::R32Float.into()),
                Some(wgpu::TextureFormat::Rg16Float.into()),
            ],
        );
        let reference = pipeline(
            "fs_reference",
            &[Some(wgpu::TextureFormat::Rgba32Float.into())],
        );
        Self {
            layout,
            inputs,
            reference,
        }
    }

    fn bind(&self, device: &wgpu::Device, uniform: SceneUniform) -> wgpu::BindGroup {
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scene"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    /// Draws the inputs into the render-size rectangle at the top left of `targets`.
    fn draw_inputs(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        targets: &InputTargets,
        render_size: [u32; 2],
        state: SceneState,
        jitter: [f32; 2],
    ) {
        let group = self.bind(
            device,
            SceneUniform {
                size: [render_size[0] as f32, render_size[1] as f32],
                jitter,
                disk_center: state.disk_center,
                disk_velocity: state.disk_velocity,
                near: NEAR,
                far: FAR,
                disk_radius: DISK_RADIUS,
                samples: 1,
                motion_scale: state.motion_scale,
                pad0: 0.0,
                pan: state.pan,
                pan_velocity: state.pan_velocity,
                pad1: [0.0; 2],
            },
        );
        let views = [&targets.colour, &targets.depth, &targets.motion]
            .map(|t| t.create_view(&Default::default()));
        let attachments: Vec<_> = views
            .iter()
            .map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene inputs"),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(
            0.0,
            0.0,
            render_size[0] as f32,
            render_size[1] as f32,
            0.0,
            1.0,
        );
        pass.set_pipeline(&self.inputs);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The ground truth at `size`: 8x8 samples a pixel, no jitter.
    fn reference(&self, gpu: &Gpu, size: [u32; 2], state: SceneState) -> Image {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reference"),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let group = self.bind(
            &gpu.device,
            SceneUniform {
                size: [size[0] as f32, size[1] as f32],
                jitter: [0.0; 2],
                disk_center: state.disk_center,
                disk_velocity: state.disk_velocity,
                near: NEAR,
                far: FAR,
                disk_radius: DISK_RADIUS,
                samples: 8,
                motion_scale: 1.0,
                pad0: 0.0,
                pan: state.pan,
                pan_velocity: state.pan_velocity,
                pad1: [0.0; 2],
            },
        );
        let view = texture.create_view(&Default::default());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("reference"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.reference);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
        read(gpu, &texture, size).0
    }
}

fn extent(size: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: size[0],
        height: size[1],
        depth_or_array_layers: 1,
    }
}

struct InputTargets {
    colour: wgpu::Texture,
    depth: wgpu::Texture,
    motion: wgpu::Texture,
}

fn input_targets(device: &wgpu::Device, size: [u32; 2]) -> InputTargets {
    let target = |label: &str, format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    InputTargets {
        colour: target("colour", wgpu::TextureFormat::Rgba16Float),
        depth: target("depth", wgpu::TextureFormat::R32Float),
        motion: target("motion", wgpu::TextureFormat::Rg16Float),
    }
}

fn output_texture(device: &wgpu::Device, size: [u32; 2]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("output"),
        size: extent(size),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// An RGBA image in linear HDR.
struct Image {
    size: [u32; 2],
    pixels: Vec<[f32; 4]>,
}

impl Image {
    fn at(&self, x: u32, y: u32) -> [f32; 4] {
        self.pixels[(y * self.size[0] + x) as usize]
    }
}

fn f16_to_f32(half: u16) -> f32 {
    let sign = if half & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((half >> 10) & 0x1f);
    let mantissa = f32::from(half & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        31 if mantissa == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// Reads the `size` rectangle of an `Rgba16Float` or `Rgba32Float` texture: the pixels, and
/// the rows' raw bytes.
fn read(gpu: &Gpu, texture: &wgpu::Texture, size: [u32; 2]) -> (Image, Vec<u8>) {
    let bytes_per_pixel = texture
        .format()
        .block_copy_size(None)
        .expect("colour format");
    let row = size[0] * bytes_per_pixel;
    let stride =
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(stride * size[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(size[1]),
            },
        },
        extent(size),
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped readback");
    let mut raw = Vec::with_capacity((row * size[1]) as usize);
    let mut pixels = Vec::with_capacity((size[0] * size[1]) as usize);
    for y in 0..size[1] {
        let line = &data[(y * stride) as usize..(y * stride + row) as usize];
        raw.extend_from_slice(line);
        for texel in line.chunks_exact(bytes_per_pixel as usize) {
            let channel = |i: usize| {
                if bytes_per_pixel == 8 {
                    f16_to_f32(u16::from_le_bytes([texel[2 * i], texel[2 * i + 1]]))
                } else {
                    f32::from_le_bytes(texel[4 * i..4 * i + 4].try_into().unwrap())
                }
            };
            pixels.push([channel(0), channel(1), channel(2), channel(3)]);
        }
    }
    drop(data);
    buffer.unmap();
    (Image { size, pixels }, raw)
}

fn halton(mut index: u32, base: u32) -> f32 {
    let mut f = 1.0;
    let mut result = 0.0;
    while index > 0 {
        f /= base as f32;
        result += f * (index % base) as f32;
        index /= base;
    }
    result
}

/// The SDK's Halton(2, 3) jitter, in render pixels (the engine's +y up; the sequence does not
/// care which way up it is).
fn jitter(frame: u32, phases: u32) -> [f32; 2] {
    let index = frame % phases + 1;
    [halton(index, 2) - 0.5, halton(index, 3) - 0.5]
}

/// One upscaler's run over a sequence.
struct Sequence<'a> {
    render_size: [u32; 2],
    output_size: [u32; 2],
    frames: u32,
    scene: &'a dyn Fn(u32) -> SceneState,
    sharpness: f32,
}

/// One frame for every upscaler, on the same inputs.
struct Frame<'a> {
    targets: &'a InputTargets,
    render_size: [u32; 2],
    output_size: [u32; 2],
    index: u32,
    state: SceneState,
    reset: bool,
    sharpness: f32,
}

/// Draws a frame's inputs and records every upscaler on them, each into its own output.
fn upscale_frame(
    gpu: &Gpu,
    renderer: &SceneRenderer,
    upscalers: &mut [&mut dyn Upscaler],
    outputs: &[&wgpu::Texture],
    frame: &Frame<'_>,
) {
    let phases = jitter_phases(frame.render_size[0], frame.output_size[0]);
    let jitter = jitter(frame.index, phases);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    renderer.draw_inputs(
        &gpu.device,
        &mut encoder,
        frame.targets,
        frame.render_size,
        frame.state,
        jitter,
    );
    for (upscaler, output) in upscalers.iter_mut().zip(outputs) {
        let inputs = UpscaleInputs {
            colour: &frame.targets.colour,
            depth: &frame.targets.depth,
            motion: &frame.targets.motion,
            reactive: None,
            transparency: None,
            output,
            render_size: frame.render_size,
            output_size: frame.output_size,
            jitter: [
                jitter[0] * frame.state.told_jitter[0],
                jitter[1] * frame.state.told_jitter[1],
            ],
            jitter_phases: phases,
            reset: frame.reset,
            sharpness: frame.sharpness,
            delta_seconds: 1.0 / 60.0,
            near: NEAR,
            far: FAR,
            vertical_fov: VERTICAL_FOV,
            exposure: 1.0,
        };
        upscaler
            .record(&gpu.device, &gpu.queue, &mut encoder, &inputs)
            .expect("record");
    }
    gpu.queue.submit([encoder.finish()]);
}

/// Runs `upscalers` side by side on the same inputs and returns each one's last output.
fn run(
    gpu: &Gpu,
    renderer: &SceneRenderer,
    upscalers: &mut [&mut dyn Upscaler],
    sequence: &Sequence<'_>,
) -> Vec<(Image, Vec<u8>)> {
    let targets = input_targets(&gpu.device, sequence.render_size);
    let outputs: Vec<_> = upscalers
        .iter()
        .map(|_| output_texture(&gpu.device, sequence.output_size))
        .collect();
    let output_refs: Vec<_> = outputs.iter().collect();
    for index in 0..sequence.frames {
        upscale_frame(
            gpu,
            renderer,
            upscalers,
            &output_refs,
            &Frame {
                targets: &targets,
                render_size: sequence.render_size,
                output_size: sequence.output_size,
                index,
                state: (sequence.scene)(index),
                reset: index == 0,
                sharpness: sequence.sharpness,
            },
        );
    }
    outputs
        .iter()
        .map(|output| read(gpu, output, sequence.output_size))
        .collect()
}

fn tonemapped(pixel: [f32; 4]) -> [f32; 3] {
    let t = |c: f32| c.max(0.0) / (1.0 + c.max(0.0));
    [t(pixel[0]), t(pixel[1]), t(pixel[2])]
}

fn luma(pixel: [f32; 4]) -> f32 {
    let [r, g, b] = tonemapped(pixel);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Mean SSIM of the tonemapped luma over 8x8 windows every 4 pixels.
fn ssim(a: &Image, b: &Image) -> f64 {
    assert_eq!(a.size, b.size);
    let [width, height] = a.size;
    let (c1, c2) = (0.01f64.powi(2), 0.03f64.powi(2));
    let (mut total, mut count) = (0.0, 0);
    for y0 in (0..height - 8).step_by(4) {
        for x0 in (0..width - 8).step_by(4) {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in y0..y0 + 8 {
                for x in x0..x0 + 8 {
                    let (va, vb) = (f64::from(luma(a.at(x, y))), f64::from(luma(b.at(x, y))));
                    sa += va;
                    sb += vb;
                    saa += va * va;
                    sbb += vb * vb;
                    sab += va * vb;
                }
            }
            let n = 64.0;
            let (ma, mb) = (sa / n, sb / n);
            let (va, vb, cov) = (saa / n - ma * ma, sbb / n - mb * mb, sab / n - ma * mb);
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2))
                / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            count += 1;
        }
    }
    total / f64::from(count)
}

const OUTPUT: [u32; 2] = [384, 216];

#[test]
fn a_static_scene_converges_closer_to_the_truth_than_bilinear() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let reference = renderer.reference(&gpu, OUTPUT, static_scene(0));
    for (mode, render_size) in [("Quality", [256, 144]), ("Performance", [192, 108])] {
        let mut fsr = Fsr3::new(&gpu.device);
        let mut bilinear = Bilinear::new(&gpu.device);
        let outputs = run(
            &gpu,
            &renderer,
            &mut [&mut fsr, &mut bilinear],
            &Sequence {
                render_size,
                output_size: OUTPUT,
                frames: 32,
                scene: &static_scene,
                sharpness: 0.0,
            },
        );
        let fsr_ssim = ssim(&outputs[0].0, &reference);
        let bilinear_ssim = ssim(&outputs[1].0, &reference);
        println!("{mode}: SSIM fsr3 {fsr_ssim:.4}, bilinear {bilinear_ssim:.4}");
        dump(&format!("static_{mode}_fsr3"), &outputs[0].0);
        dump(&format!("static_{mode}_bilinear"), &outputs[1].0);
        dump("static_reference", &reference);
        assert!(
            fsr_ssim > bilinear_ssim + 0.05,
            "{mode}: fsr3 {fsr_ssim:.4} is not clearly closer than bilinear {bilinear_ssim:.4}"
        );
    }
}

/// The scene position (NDC x scaled by the aspect ratio) of an output pixel's centre.
fn scene_position(size: [u32; 2], x: u32, y: u32) -> [f32; 2] {
    let ndc = [
        (x as f32 + 0.5) / size[0] as f32 * 2.0 - 1.0,
        1.0 - (y as f32 + 0.5) / size[1] as f32 * 2.0,
    ];
    [ndc[0] * size[0] as f32 / size[1] as f32, ndc[1]]
}

/// How far a scene position is from the disk's edge on a frame (negative inside).
fn disk_distance(size: [u32; 2], state: SceneState, position: [f32; 2]) -> f32 {
    let aspect = size[0] as f32 / size[1] as f32;
    let dx = position[0] - state.disk_center[0] * aspect;
    let dy = position[1] - state.disk_center[1];
    (dx * dx + dy * dy).sqrt() - DISK_RADIUS
}

/// The mean absolute difference of the tonemapped colour over `pixels`, and the mean redness
/// (red minus green, tonemapped) of each image there.
fn compare_region(a: &Image, reference: &Image, pixels: &[(u32, u32)]) -> (f32, f32, f32) {
    let (mut error, mut red_a, mut red_reference) = (0.0, 0.0, 0.0);
    for &(x, y) in pixels {
        let ta = tonemapped(a.at(x, y));
        let tr = tonemapped(reference.at(x, y));
        error += (0..3).map(|c| (ta[c] - tr[c]).abs()).sum::<f32>() / 3.0;
        red_a += ta[0] - ta[1];
        red_reference += tr[0] - tr[1];
    }
    let n = pixels.len() as f32;
    (error / n, red_a / n, red_reference / n)
}

#[test]
fn a_moving_disk_leaves_no_ghost_trail() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let frames = 40;
    let last = frames - 1;
    let reference = renderer.reference(&gpu, OUTPUT, moving_scene(last));
    let mut fsr = Fsr3::new(&gpu.device);
    let mut bilinear = Bilinear::new(&gpu.device);
    let outputs = run(
        &gpu,
        &renderer,
        &mut [&mut fsr, &mut bilinear],
        &Sequence {
            render_size: [256, 144],
            output_size: OUTPUT,
            frames,
            scene: &moving_scene,
            sharpness: 0.0,
        },
    );
    let (fsr_output, bilinear_output) = (&outputs[0].0, &outputs[1].0);
    dump("moving_fsr3", fsr_output);
    dump("moving_bilinear", bilinear_output);
    dump("moving_reference", &reference);

    // Where the disk was 3 to 12 frames ago and is not now (with a margin of a few pixels
    // either side of its edges).
    let margin = 4.0 * 2.0 / OUTPUT[1] as f32;
    let mut vacated = Vec::new();
    let mut untouched = Vec::new();
    for y in 0..OUTPUT[1] {
        for x in 0..OUTPUT[0] {
            let p = scene_position(OUTPUT, x, y);
            let now = disk_distance(OUTPUT, moving_scene(last), p);
            let was = (3..=12)
                .map(|back| disk_distance(OUTPUT, moving_scene(last - back), p))
                .fold(f32::MAX, f32::min);
            let ever = (0..=last)
                .map(|frame| disk_distance(OUTPUT, moving_scene(frame), p))
                .fold(f32::MAX, f32::min);
            if now > margin && was < -margin {
                vacated.push((x, y));
            } else if ever > margin {
                untouched.push((x, y));
            }
        }
    }
    assert!(vacated.len() > 1000, "{} vacated pixels", vacated.len());
    let (fsr_error, fsr_red, reference_red) = compare_region(fsr_output, &reference, &vacated);
    let (bilinear_error, bilinear_red, _) = compare_region(bilinear_output, &reference, &vacated);
    let (fsr_static_error, _, _) = compare_region(fsr_output, &reference, &untouched);
    println!(
        "vacated ({} px): fsr3 error {fsr_error:.4} redness {fsr_red:.4}; bilinear error {bilinear_error:.4} \
         redness {bilinear_red:.4}; reference redness {reference_red:.4}; fsr3 error where the disk never was \
         {fsr_static_error:.4}; SSIM fsr3 {:.4} bilinear {:.4}",
        vacated.len(),
        ssim(fsr_output, &reference),
        ssim(bilinear_output, &reference),
    );
    // A trail would be the disk's red left behind on the background.
    assert!(
        (fsr_red - reference_red).abs() < 0.01,
        "the disk's red lingers where it was: {fsr_red:.4} against {reference_red:.4}"
    );
    // Freshly uncovered background has had few frames to accumulate, so it is compared with
    // what one frame gives (bilinear), not with the converged background.
    assert!(
        fsr_error < bilinear_error * 1.1,
        "where the disk was, fsr3 is further from the truth ({fsr_error:.4}) than bilinear ({bilinear_error:.4})"
    );
}

/// The conversions of the jitter and the motion to FSR's conventions are checked by telling
/// the upscaler the wrong ones: the right convention has to give the clearly better image.
#[test]
fn the_jitter_and_motion_conventions_are_the_right_way_round() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);

    let run_static = |told_jitter: [f32; 2]| {
        let scene = move |frame| SceneState {
            told_jitter,
            ..static_scene(frame)
        };
        let mut fsr = Fsr3::new(&gpu.device);
        let output = run(
            &gpu,
            &renderer,
            &mut [&mut fsr],
            &Sequence {
                render_size: [192, 108],
                output_size: OUTPUT,
                frames: 32,
                scene: &scene,
                sharpness: 0.0,
            },
        );
        ssim(
            &output[0].0,
            &renderer.reference(&gpu, OUTPUT, static_scene(0)),
        )
    };
    let right = run_static([1.0, 1.0]);
    let y_flipped = run_static([1.0, -1.0]);
    let x_flipped = run_static([-1.0, 1.0]);
    println!(
        "static SSIM with the jitter as given {right:.4}, y flipped {y_flipped:.4}, x flipped {x_flipped:.4}"
    );
    assert!(right > y_flipped + 0.02 && right > x_flipped + 0.02);

    let frames = 40;
    let reference = renderer.reference(&gpu, OUTPUT, panning_scene(frames - 1));
    let run_panning = |motion_scale: f32| {
        let scene = move |frame| SceneState {
            motion_scale,
            ..panning_scene(frame)
        };
        let mut fsr = Fsr3::new(&gpu.device);
        let output = run(
            &gpu,
            &renderer,
            &mut [&mut fsr],
            &Sequence {
                render_size: [192, 108],
                output_size: OUTPUT,
                frames,
                scene: &scene,
                sharpness: 0.0,
            },
        );
        dump(&format!("panning_{motion_scale}"), &output[0].0);
        ssim(&output[0].0, &reference)
    };
    let right = run_panning(1.0);
    let reversed = run_panning(-1.0);
    let none = run_panning(0.0);
    println!(
        "panning SSIM with the motion as given {right:.4}, reversed {reversed:.4}, none {none:.4}"
    );
    assert!(right > reversed + 0.02 && right > none + 0.02);
}

#[test]
fn a_panning_camera_still_converges() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let frames = 40;
    let reference = renderer.reference(&gpu, OUTPUT, panning_scene(frames - 1));
    let mut fsr = Fsr3::new(&gpu.device);
    let mut bilinear = Bilinear::new(&gpu.device);
    let outputs = run(
        &gpu,
        &renderer,
        &mut [&mut fsr, &mut bilinear],
        &Sequence {
            render_size: [256, 144],
            output_size: OUTPUT,
            frames,
            scene: &panning_scene,
            sharpness: 0.0,
        },
    );
    let (fsr_ssim, bilinear_ssim) = (
        ssim(&outputs[0].0, &reference),
        ssim(&outputs[1].0, &reference),
    );
    println!("panning, Quality: SSIM fsr3 {fsr_ssim:.4}, bilinear {bilinear_ssim:.4}");
    assert!(fsr_ssim > bilinear_ssim + 0.05);
}

#[test]
fn two_upscalers_on_the_same_frames_agree_to_the_bit() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let sequence = Sequence {
        render_size: [256, 144],
        output_size: OUTPUT,
        frames: 20,
        scene: &moving_scene,
        sharpness: 0.5,
    };
    let mut first = Fsr3::new(&gpu.device);
    let mut second = Fsr3::new(&gpu.device);
    let together = run(&gpu, &renderer, &mut [&mut first, &mut second], &sequence);
    assert!(
        together[0].1 == together[1].1,
        "two upscalers recorded side by side differ"
    );
    let mut third = Fsr3::new(&gpu.device);
    let alone = run(&gpu, &renderer, &mut [&mut third], &sequence);
    assert!(
        together[0].1 == alone[0].1,
        "an upscaler run on its own differs from one run beside another"
    );
    assert!(
        together[0].0.pixels.iter().flatten().all(|c| c.is_finite()),
        "the output is not finite"
    );
}

#[test]
fn a_reset_discards_the_history() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let render_size = [256, 144];
    let targets = input_targets(&gpu.device, render_size);
    let (output_a, output_b) = (
        output_texture(&gpu.device, OUTPUT),
        output_texture(&gpu.device, OUTPUT),
    );
    let mut used = Fsr3::new(&gpu.device);
    let mut fresh = Fsr3::new(&gpu.device);
    let frame = |index: u32, reset: bool| Frame {
        targets: &targets,
        render_size,
        output_size: OUTPUT,
        index,
        state: moving_scene(index),
        reset,
        sharpness: 0.3,
    };
    // Twelve frames of history, then a cut.
    for index in 0..12 {
        upscale_frame(
            &gpu,
            &renderer,
            &mut [&mut used],
            &[&output_a],
            &frame(index, index == 0),
        );
    }
    for index in 12..14 {
        upscale_frame(
            &gpu,
            &renderer,
            &mut [&mut used, &mut fresh],
            &[&output_a, &output_b],
            &frame(index, index == 12),
        );
        let (a, b) = (
            read(&gpu, &output_a, OUTPUT).1,
            read(&gpu, &output_b, OUTPUT).1,
        );
        assert!(
            a == b,
            "frame {index}: the reset upscaler differs from a new one"
        );
    }
}

#[test]
fn render_and_output_size_changes_are_followed() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let mut fsr = Fsr3::new(&gpu.device);
    let mut index = 0;
    let mut frames = |fsr: &mut Fsr3,
                      targets: &InputTargets,
                      output: &wgpu::Texture,
                      render_size: [u32; 2],
                      output_size: [u32; 2],
                      count: u32,
                      sharpness: f32| {
        for _ in 0..count {
            upscale_frame(
                &gpu,
                &renderer,
                &mut [fsr],
                &[output],
                &Frame {
                    targets,
                    render_size,
                    output_size,
                    index,
                    state: static_scene(index),
                    reset: index == 0,
                    sharpness,
                },
            );
            index += 1;
        }
    };

    // Quality, then a lower render size in the same textures (dynamic resolution, no reset).
    let targets = input_targets(&gpu.device, [256, 144]);
    let output = output_texture(&gpu.device, OUTPUT);
    frames(&mut fsr, &targets, &output, [256, 144], OUTPUT, 8, 0.0);
    frames(&mut fsr, &targets, &output, [200, 112], OUTPUT, 24, 0.0);
    let dynamic = read(&gpu, &output, OUTPUT).0;
    let reference = renderer.reference(&gpu, OUTPUT, static_scene(0));
    let dynamic_ssim = ssim(&dynamic, &reference);
    dump("resize_dynamic", &dynamic);

    // New input textures and a larger output: the resources are reallocated.
    let larger = [480, 270];
    let targets = input_targets(&gpu.device, [240, 135]);
    let output = output_texture(&gpu.device, larger);
    frames(&mut fsr, &targets, &output, [240, 135], larger, 8, 0.0);
    frames(&mut fsr, &targets, &output, [240, 135], larger, 24, 0.8);
    let sharpened = read(&gpu, &output, larger).0;
    let larger_reference = renderer.reference(&gpu, larger, static_scene(0));
    let sharpened_ssim = ssim(&sharpened, &larger_reference);
    dump("resize_sharpened", &sharpened);

    // An output size smaller than the output texture: nothing outside it is written.
    let smaller = [400, 225];
    let output = output_texture(&gpu.device, larger);
    frames(&mut fsr, &targets, &output, [240, 135], smaller, 4, 0.8);
    let (whole, _) = read(&gpu, &output, larger);
    let outside = (0..larger[1])
        .flat_map(|y| (0..larger[0]).map(move |x| (x, y)))
        .filter(|&(x, y)| x >= smaller[0] || y >= smaller[1]);
    assert!(
        outside.clone().all(|(x, y)| whole.at(x, y) == [0.0; 4]),
        "pixels outside the output size were written"
    );
    assert!(
        whole.pixels.iter().flatten().all(|c| c.is_finite()),
        "the output is not finite"
    );

    println!(
        "SSIM after dynamic resolution {dynamic_ssim:.4}, sharpened at 480x270 {sharpened_ssim:.4}"
    );
    assert!(
        dynamic_ssim > 0.85,
        "dynamic resolution: SSIM {dynamic_ssim:.4}"
    );
    assert!(
        sharpened_ssim > 0.85,
        "after reallocating: SSIM {sharpened_ssim:.4}"
    );
}

/// The GPU cost at the sizes the engine runs, measured with timestamp queries where the device
/// has them (and by the wall clock otherwise). Run with `--ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn cost() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    for (render_size, output_size) in [([2560, 1440], [3840, 2160]), ([1280, 720], [1920, 1080])] {
        let targets = input_targets(&gpu.device, render_size);
        let output = output_texture(&gpu.device, output_size);
        let mut fsr = Fsr3::new(&gpu.device);
        let phases = jitter_phases(render_size[0], output_size[0]);
        let query_set = gpu.timestamps.then(|| {
            gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("fsr3 cost"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            })
        });
        let resolve = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fsr3 cost"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fsr3 cost readback"),
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut gpu_ms = Vec::new();
        let mut wall_ms = Vec::new();
        for frame in 0..40u32 {
            let jitter = jitter(frame, phases);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            renderer.draw_inputs(
                &gpu.device,
                &mut encoder,
                &targets,
                render_size,
                moving_scene(frame),
                jitter,
            );
            gpu.queue.submit([encoder.finish()]);
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");

            let start = std::time::Instant::now();
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            if let Some(query_set) = &query_set {
                encoder.write_timestamp(query_set, 0);
            }
            let inputs = UpscaleInputs {
                colour: &targets.colour,
                depth: &targets.depth,
                motion: &targets.motion,
                reactive: None,
                transparency: None,
                output: &output,
                render_size,
                output_size,
                jitter,
                jitter_phases: phases,
                reset: frame == 0,
                sharpness: 0.5,
                delta_seconds: 1.0 / 60.0,
                near: NEAR,
                far: FAR,
                vertical_fov: VERTICAL_FOV,
                exposure: 1.0,
            };
            fsr.record(&gpu.device, &gpu.queue, &mut encoder, &inputs)
                .expect("record");
            if let Some(query_set) = &query_set {
                encoder.write_timestamp(query_set, 1);
                encoder.resolve_query_set(query_set, 0..2, &resolve, 0);
                encoder.copy_buffer_to_buffer(&resolve, 0, &readback, 0, 16);
            }
            gpu.queue.submit([encoder.finish()]);
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");
            let wall = start.elapsed().as_secs_f64() * 1000.0;
            // The first frames allocate and warm up.
            if frame < 8 {
                continue;
            }
            wall_ms.push(wall);
            if query_set.is_some() {
                readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
                gpu.device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .expect("poll");
                let data = readback.slice(..).get_mapped_range().expect("mapped");
                let t0 = u64::from_le_bytes(data[0..8].try_into().unwrap());
                let t1 = u64::from_le_bytes(data[8..16].try_into().unwrap());
                drop(data);
                readback.unmap();
                gpu_ms.push(
                    t1.wrapping_sub(t0) as f64 * f64::from(gpu.queue.get_timestamp_period()) / 1e6,
                );
            }
        }
        let median = |values: &mut Vec<f64>| {
            values.sort_by(|a, b| a.total_cmp(b));
            values.get(values.len() / 2).copied().unwrap_or(f64::NAN)
        };
        println!(
            "{}x{} -> {}x{}: GPU {:.3} ms (timestamps; median of {}), submit to idle {:.3} ms",
            render_size[0],
            render_size[1],
            output_size[0],
            output_size[1],
            median(&mut gpu_ms),
            gpu_ms.len(),
            median(&mut wall_ms),
        );
    }
}

/// Writes `image`, tonemapped, as a PNG into the directory `ACKEE_FSR3_DUMP` names, when it is
/// set: a way to look at what the tests compare.
fn dump(name: &str, image: &Image) {
    let Some(directory) = std::env::var_os("ACKEE_FSR3_DUMP") else {
        return;
    };
    let [width, height] = image.size;
    let mut raw = Vec::with_capacity(((width * 3 + 1) * height) as usize);
    for y in 0..height {
        raw.push(0); // no filter
        for x in 0..width {
            for c in tonemapped(image.at(x, y)) {
                raw.push((c.powf(1.0 / 2.2) * 255.0).round().clamp(0.0, 255.0) as u8);
            }
        }
    }
    let path = std::path::Path::new(&directory).join(format!("{name}.png"));
    std::fs::write(&path, png(width, height, &raw)).expect("write the dump");
}

/// A minimal PNG encoder: 8-bit RGB rows with a filter byte each, in stored deflate blocks.
fn png(width: u32, height: u32, raw: &[u8]) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    0xedb8_8320 ^ (crc >> 1)
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc(&body).to_be_bytes());
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<_> = raw.chunks(65535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(i + 1 == blocks.len()));
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in raw {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

//! The FSR 3 frame generation port against synthetic frames.
//!
//! A small renderer draws the scene analytically in a fragment shader: a textured background (a
//! rotated checkerboard under noise at several scales, and bright lines) that can pan, and a striped disk in front
//! of it that can move. The frames are tonemapped LDR colour, sRGB-encoded in `Rgba8Unorm`, with
//! 4x4 samples a pixel; the depth and motion are one sample a pixel at the render size, in the
//! engine's conventions (see the crate documentation). The ground truth for a generated frame is
//! the same scene drawn at the time halfway between the two frames it sits between.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU`
//! is set.

use ackee_upscale::frame_generation::{
    FrameGenerator, Fsr3FrameGeneration, InterpolationInputs, TransferFunction,
};
use wgpu::util::DeviceExt;

const NEAR: f32 = 0.1;
const FAR: f32 = 100.0;
const VERTICAL_FOV: f32 = 1.0;
const DISK_RADIUS: f32 = 0.3;

const SCENE_SHADER: &str = r#"
struct Scene {
    size: vec2<f32>,
    disk_center: vec2<f32>,
    disk_velocity: vec2<f32>,
    pan: vec2<f32>,
    pan_velocity: vec2<f32>,
    near: f32,
    far: f32,
    disk_radius: f32,
    samples: u32,
    // What the motion written is multiplied by: 1, or 0 to withhold it.
    motion_scale: f32,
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

fn hash(cell: vec2<i32>) -> f32 {
    var h = u32(cell.x) * 0x8da6b343u ^ u32(cell.y) * 0xd8163841u;
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    return f32(h >> 8u) / 16777216.0;
}

fn value_noise(p: vec2<f32>) -> f32 {
    let cell = vec2<i32>(floor(p));
    let f = fract(p);
    let t = f * f * (3.0 - 2.0 * f);
    let a = mix(hash(cell), hash(cell + vec2<i32>(1, 0)), t.x);
    let b = mix(hash(cell + vec2<i32>(0, 1)), hash(cell + vec2<i32>(1, 1)), t.x);
    return mix(a, b, t.y);
}

fn background(ndc: vec2<f32>) -> vec3<f32> {
    let q = to_scene(ndc);
    let c = cos(0.35);
    let s = sin(0.35);
    let r = vec2<f32>(c * q.x - s * q.y, s * q.x + c * q.y);
    let cells = vec2<i32>(floor(r * 9.0));
    var colour = select(vec3<f32>(0.3, 0.31, 0.34), vec3<f32>(0.6, 0.62, 0.66), ((cells.x + cells.y) & 1) == 1);
    // Noise at every scale over the checkerboard, so the texture has features at every level
    // of a pyramid and no period a block search could mistake for motion.
    var noise = 0.0;
    var frequency = 1.5;
    var amplitude = 0.5;
    for (var octave = 0; octave < 5; octave++) {
        noise += amplitude * value_noise(q * frequency + vec2<f32>(f32(octave) * 17.3, 0.0));
        frequency *= 2.0;
        amplitude *= 0.5;
    }
    colour *= 0.35 + 0.9 * noise;
    if (abs(fract(r.x * 4.0 + 0.5 * r.y) - 0.5) < 0.02) {
        colour = vec3<f32>(0.95, 0.9, 0.7);
    }
    return clamp(colour * vec3<f32>(0.85 + 0.15 * q.x, 1.0, 0.9 + 0.1 * q.y), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn disk(ndc: vec2<f32>) -> vec3<f32> {
    let local = to_scene(ndc) - to_scene(scene.disk_center);
    return select(vec3<f32>(0.85, 0.18, 0.1), vec3<f32>(0.95, 0.78, 0.25), fract(local.x * 10.0 + local.y * 4.0) > 0.5);
}

fn shade(ndc: vec2<f32>) -> vec3<f32> {
    if (in_disk(ndc)) {
        return disk(ndc);
    }
    return background(ndc - scene.pan);
}

fn encode_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

// A D3D-style perspective depth: 0 at the near plane, 1 at the far plane.
fn device_depth(view_z: f32) -> f32 {
    return scene.far / (scene.far - scene.near) * (1.0 - scene.near / view_z);
}

fn pixel_ndc(position: vec2<f32>) -> vec2<f32> {
    let uv = position / scene.size;
    return vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
}

@fragment
fn fs_colour(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    var sum = vec3<f32>(0.0);
    let n = scene.samples;
    for (var y = 0u; y < n; y++) {
        for (var x = 0u; x < n; x++) {
            let offset = (vec2<f32>(f32(x), f32(y)) + 0.5) / f32(n) - 0.5;
            sum += shade(pixel_ndc(position.xy + offset));
        }
    }
    return vec4<f32>(encode_srgb(sum / f32(n * n)), 1.0);
}

struct Geometry {
    @location(0) depth: vec4<f32>,
    @location(1) motion: vec4<f32>,
}

@fragment
fn fs_geometry(@builtin(position) position: vec4<f32>) -> Geometry {
    let ndc = pixel_ndc(position.xy);
    var out: Geometry;
    if (in_disk(ndc)) {
        out.depth = vec4<f32>(device_depth(5.0), 0.0, 0.0, 0.0);
        // Current minus previous NDC.
        out.motion = vec4<f32>(scene.disk_velocity * scene.motion_scale, 0.0, 0.0);
    } else {
        out.depth = vec4<f32>(device_depth(50.0), 0.0, 0.0, 0.0);
        out.motion = vec4<f32>(scene.pan_velocity * scene.motion_scale, 0.0, 0.0);
    }
    return out;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SceneUniform {
    size: [f32; 2],
    disk_center: [f32; 2],
    disk_velocity: [f32; 2],
    pan: [f32; 2],
    pan_velocity: [f32; 2],
    near: f32,
    far: f32,
    disk_radius: f32,
    samples: u32,
    motion_scale: f32,
    pad: u32,
}

/// Where the disk and the background are at a time (in frames) and how fast they move.
#[derive(Clone, Copy, Debug)]
struct SceneState {
    disk_center: [f32; 2],
    disk_velocity: [f32; 2],
    pan: [f32; 2],
    pan_velocity: [f32; 2],
    /// What the motion the renderer writes is multiplied by: 1, or 0 to withhold it.
    motion_scale: f32,
}

/// The disk crosses the screen from the left, 0.035 NDC a frame (about nine output pixels at
/// 512 wide), over a still background.
fn moving_disk(time: f32) -> SceneState {
    let velocity = [0.035, 0.0];
    SceneState {
        disk_center: [-0.55 + velocity[0] * time, 0.05],
        disk_velocity: velocity,
        pan: [0.0; 2],
        pan_velocity: [0.0; 2],
        motion_scale: 1.0,
    }
}

/// The camera pans: the background moves about five pixels right and two down a frame, with the
/// disk held still in front of it.
fn panning(time: f32) -> SceneState {
    let velocity = [0.02, -0.013];
    SceneState {
        disk_center: [0.35, -0.2],
        disk_velocity: [0.0; 2],
        pan: [velocity[0] * time, velocity[1] * time],
        pan_velocity: velocity,
        motion_scale: 1.0,
    }
}

/// The panning camera with its motion vectors withheld (all zero), which leaves the optical flow
/// the only source of motion.
fn panning_without_motion(time: f32) -> SceneState {
    SceneState {
        motion_scale: 0.0,
        ..panning(time)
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
    // The limits the engine's device asks for, so the passes are held to the same budget: the
    // downlevel defaults at the adapter's resolution, with eight storage buffers a stage where
    // the adapter has them (the renderer's `request_device`; three passes bind five).
    let mut limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    limits.max_storage_buffers_per_shader_stage = limits
        .max_storage_buffers_per_shader_stage
        .max(adapter.limits().max_storage_buffers_per_shader_stage.min(8));
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("frame generation test"),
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

fn extent(size: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: size[0],
        height: size[1],
        depth_or_array_layers: 1,
    }
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent(size),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

struct SceneRenderer {
    layout: wgpu::BindGroupLayout,
    colour: wgpu::RenderPipeline,
    geometry: wgpu::RenderPipeline,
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
        let colour = pipeline("fs_colour", &[Some(wgpu::TextureFormat::Rgba8Unorm.into())]);
        let geometry = pipeline(
            "fs_geometry",
            &[
                Some(wgpu::TextureFormat::R32Float.into()),
                Some(wgpu::TextureFormat::Rg16Float.into()),
            ],
        );
        Self {
            layout,
            colour,
            geometry,
        }
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        state: SceneState,
        samples: u32,
    ) -> wgpu::BindGroup {
        let uniform = SceneUniform {
            size: [size[0] as f32, size[1] as f32],
            disk_center: state.disk_center,
            disk_velocity: state.disk_velocity,
            pan: state.pan,
            pan_velocity: state.pan_velocity,
            near: NEAR,
            far: FAR,
            disk_radius: DISK_RADIUS,
            samples,
            motion_scale: state.motion_scale,
            pad: 0,
        };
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

    fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
        targets: &[&wgpu::Texture],
        viewport: [u32; 2],
    ) {
        let views: Vec<_> = targets
            .iter()
            .map(|t| t.create_view(&Default::default()))
            .collect();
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
            label: Some("scene"),
            color_attachments: &attachments,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, viewport[0] as f32, viewport[1] as f32, 0.0, 1.0);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Draws the frame at `time` into `frame.current` and its depth and motion.
    fn draw_frame(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &Frame,
        time: f32,
        scene: fn(f32) -> SceneState,
    ) {
        let state = scene(time);
        let group = self.bind(device, frame.display_size, state, 4);
        self.draw(
            encoder,
            &self.colour,
            &group,
            &[&frame.current],
            frame.display_size,
        );
        let group = self.bind(device, frame.render_size, state, 1);
        self.draw(
            encoder,
            &self.geometry,
            &group,
            &[&frame.depth, &frame.motion],
            frame.render_size,
        );
    }

    /// The scene at `time` at `size`, as the frames are drawn: the ground truth.
    fn truth(&self, gpu: &Gpu, size: [u32; 2], time: f32, scene: fn(f32) -> SceneState) -> Image {
        let target = texture(
            &gpu.device,
            "truth",
            size,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let group = self.bind(&gpu.device, size, scene(time), 4);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        self.draw(&mut encoder, &self.colour, &group, &[&target], size);
        gpu.queue.submit([encoder.finish()]);
        read(gpu, &target, size)
    }
}

/// One frame's inputs. The depth and motion textures may be larger than the render size (a
/// pool), in which case the frame is drawn into their top left.
struct Frame {
    display_size: [u32; 2],
    render_size: [u32; 2],
    current: wgpu::Texture,
    depth: wgpu::Texture,
    motion: wgpu::Texture,
}

impl Frame {
    fn new(device: &wgpu::Device, display_size: [u32; 2], render_size: [u32; 2]) -> Self {
        Self::pooled(device, display_size, render_size, render_size)
    }

    fn pooled(
        device: &wgpu::Device,
        display_size: [u32; 2],
        render_size: [u32; 2],
        pool_size: [u32; 2],
    ) -> Self {
        use wgpu::TextureUsages as U;
        let target = U::RENDER_ATTACHMENT | U::TEXTURE_BINDING;
        Self {
            display_size,
            render_size,
            current: texture(
                device,
                "current",
                display_size,
                wgpu::TextureFormat::Rgba8Unorm,
                target | U::COPY_SRC,
            ),
            depth: texture(
                device,
                "depth",
                pool_size,
                wgpu::TextureFormat::R32Float,
                target,
            ),
            motion: texture(
                device,
                "motion",
                pool_size,
                wgpu::TextureFormat::Rg16Float,
                target,
            ),
        }
    }
}

/// A generator and where it writes.
struct Generator<'a> {
    fg: &'a mut Fsr3FrameGeneration,
    output: &'a wgpu::Texture,
    ui: Option<&'a wgpu::Texture>,
}

/// Draws the frame at `time` and records every generator on it.
fn step(
    gpu: &Gpu,
    renderer: &SceneRenderer,
    frame: &Frame,
    scene: fn(f32) -> SceneState,
    time: f32,
    reset: bool,
    generators: &mut [Generator<'_>],
) {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    renderer.draw_frame(&gpu.device, &mut encoder, frame, time, scene);
    for generator in generators.iter_mut() {
        let inputs = InterpolationInputs {
            current: &frame.current,
            depth: &frame.depth,
            motion: &frame.motion,
            ui: generator.ui,
            output: generator.output,
            render_size: frame.render_size,
            output_size: frame.display_size,
            jitter: [0.0; 2],
            near: NEAR,
            far: FAR,
            vertical_fov: VERTICAL_FOV,
            reset,
            delta_seconds: 1.0 / 60.0,
            transfer_function: TransferFunction::Srgb,
        };
        generator
            .fg
            .record(&gpu.device, &gpu.queue, &mut encoder, &inputs)
            .expect("record");
    }
    gpu.queue.submit([encoder.finish()]);
}

fn output_texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    use wgpu::TextureUsages as U;
    let usage = if matches!(
        format,
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba16Float
    ) {
        U::STORAGE_BINDING
    } else {
        U::RENDER_ATTACHMENT
    };
    texture(
        device,
        "output",
        size,
        format,
        usage | U::TEXTURE_BINDING | U::COPY_SRC,
    )
}

/// An image's RGBA values, 0 to 1, and the texture's raw bytes.
struct Image {
    size: [u32; 2],
    pixels: Vec<[f32; 4]>,
    raw: Vec<u8>,
}

impl Image {
    fn at(&self, x: u32, y: u32) -> [f32; 4] {
        self.pixels[(y * self.size[0] + x) as usize]
    }

    fn average(&self, other: &Image) -> Image {
        Image {
            size: self.size,
            pixels: self
                .pixels
                .iter()
                .zip(&other.pixels)
                .map(|(a, b)| std::array::from_fn(|c| (a[c] + b[c]) * 0.5))
                .collect(),
            raw: Vec::new(),
        }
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

/// Reads the `size` rectangle of an 8-bit or `Rgba16Float` texture.
fn read(gpu: &Gpu, texture: &wgpu::Texture, size: [u32; 2]) -> Image {
    let format = texture.format();
    let bytes_per_pixel = format.block_copy_size(None).expect("colour format");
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
            let pixel = match format {
                wgpu::TextureFormat::Rgba16Float => std::array::from_fn(|i| {
                    f16_to_f32(u16::from_le_bytes([texel[2 * i], texel[2 * i + 1]]))
                }),
                wgpu::TextureFormat::Bgra8Unorm => {
                    [texel[2], texel[1], texel[0], texel[3]].map(|v| f32::from(v) / 255.0)
                }
                _ => [texel[0], texel[1], texel[2], texel[3]].map(|v| f32::from(v) / 255.0),
            };
            pixels.push(pixel);
        }
    }
    drop(data);
    buffer.unmap();
    Image { size, pixels, raw }
}

fn luma(pixel: [f32; 4]) -> f64 {
    f64::from(0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2])
}

/// Mean SSIM of the (encoded) luma over 8x8 windows every 4 pixels.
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
                    let (va, vb) = (luma(a.at(x, y)), luma(b.at(x, y)));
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

/// The mean absolute RGB error, over the pixels `mask` keeps.
fn mean_error(a: &Image, b: &Image, mask: impl Fn(u32, u32) -> bool) -> (f64, u32) {
    assert_eq!(a.size, b.size);
    let (mut total, mut count) = (0.0, 0);
    for y in 0..a.size[1] {
        for x in 0..a.size[0] {
            if mask(x, y) {
                let (p, q) = (a.at(x, y), b.at(x, y));
                total += (0..3).map(|c| f64::from((p[c] - q[c]).abs())).sum::<f64>() / 3.0;
                count += 1;
            }
        }
    }
    (total / f64::from(count.max(1)), count)
}

/// Whether the pixel's centre is inside the disk of `state` (as the scene shader decides).
fn in_disk(size: [u32; 2], state: SceneState, x: u32, y: u32) -> bool {
    let aspect = size[0] as f32 / size[1] as f32;
    let ndc = [
        (x as f32 + 0.5) / size[0] as f32 * 2.0 - 1.0,
        1.0 - (y as f32 + 0.5) / size[1] as f32 * 2.0,
    ];
    let d = [
        (ndc[0] - state.disk_center[0]) * aspect,
        ndc[1] - state.disk_center[1],
    ];
    (d[0] * d[0] + d[1] * d[1]).sqrt() < DISK_RADIUS
}

/// The generated frame and its neighbours against the truth.
struct Comparison {
    generated_ssim: f64,
    generated_error: f64,
    previous_ssim: f64,
    previous_error: f64,
    current_ssim: f64,
    current_error: f64,
    blend_ssim: f64,
    blend_error: f64,
}

impl Comparison {
    fn new(generated: &Image, previous: &Image, current: &Image, truth: &Image) -> Self {
        let blend = previous.average(current);
        let all = |_, _| true;
        Self {
            generated_ssim: ssim(generated, truth),
            generated_error: mean_error(generated, truth, all).0,
            previous_ssim: ssim(previous, truth),
            previous_error: mean_error(previous, truth, all).0,
            current_ssim: ssim(current, truth),
            current_error: mean_error(current, truth, all).0,
            blend_ssim: ssim(&blend, truth),
            blend_error: mean_error(&blend, truth, all).0,
        }
    }

    fn report(&self, name: &str) {
        println!(
            "{name}: SSIM generated {:.4}, previous {:.4}, current {:.4}, 50/50 blend {:.4}; \
             mean error generated {:.5}, previous {:.5}, current {:.5}, blend {:.5}",
            self.generated_ssim,
            self.previous_ssim,
            self.current_ssim,
            self.blend_ssim,
            self.generated_error,
            self.previous_error,
            self.current_error,
            self.blend_error,
        );
    }

    fn assert_better(&self, name: &str) {
        for (what, ssim, error) in [
            (
                "the previous frame",
                self.previous_ssim,
                self.previous_error,
            ),
            ("the current frame", self.current_ssim, self.current_error),
            ("a 50/50 blend", self.blend_ssim, self.blend_error),
        ] {
            assert!(
                self.generated_ssim > ssim,
                "{name}: generated SSIM {:.4} is not above {what}'s {ssim:.4}",
                self.generated_ssim
            );
            assert!(
                self.generated_error < error,
                "{name}: generated mean error {:.5} is not below {what}'s {error:.5}",
                self.generated_error
            );
        }
    }
}

const DISPLAY: [u32; 2] = [512, 288];
/// Enough frames that the optical flow has run (after five) and joined the game vectors (after
/// ten frames since the reset).
const FRAMES: u32 = 14;

/// Runs a sequence and returns the last generated frame and the two frames it sits between.
fn generate(
    gpu: &Gpu,
    renderer: &SceneRenderer,
    display_size: [u32; 2],
    render_size: [u32; 2],
    scene: fn(f32) -> SceneState,
    ui: Option<&wgpu::Texture>,
) -> (Image, Image, Image) {
    let frame = Frame::new(&gpu.device, display_size, render_size);
    let output = output_texture(&gpu.device, display_size, wgpu::TextureFormat::Rgba8Unorm);
    let mut fg = Fsr3FrameGeneration::new(&gpu.device);
    let mut previous = None;
    for index in 0..FRAMES {
        if index == FRAMES - 1 {
            previous = Some(read(gpu, &frame.current, display_size));
        }
        step(
            gpu,
            renderer,
            &frame,
            scene,
            index as f32,
            index == 0,
            &mut [Generator {
                fg: &mut fg,
                output: &output,
                ui,
            }],
        );
    }
    let generated = read(gpu, &output, display_size);
    let current = read(gpu, &frame.current, display_size);
    (generated, previous.expect("previous frame"), current)
}

#[test]
fn a_moving_object_is_interpolated_closer_to_the_truth_than_its_neighbours() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let (generated, previous, current) =
        generate(&gpu, &renderer, DISPLAY, DISPLAY, moving_disk, None);
    let time = (FRAMES - 1) as f32 - 0.5;
    let truth = renderer.truth(&gpu, DISPLAY, time, moving_disk);
    let comparison = Comparison::new(&generated, &previous, &current, &truth);
    comparison.report("moving disk");
    comparison.assert_better("moving disk");

    // Disocclusion: behind the disk, what the previous frame's disk covered and the truth shows
    // uncovered.
    let revealed = |x, y| {
        in_disk(DISPLAY, moving_disk(time - 0.5), x, y)
            && !in_disk(DISPLAY, moving_disk(time), x, y)
    };
    let (generated_error, pixels) = mean_error(&generated, &truth, revealed);
    let (blend_error, _) = mean_error(&previous.average(&current), &truth, revealed);
    let (current_error, _) = mean_error(&current, &truth, revealed);
    println!(
        "disocclusion: {pixels} revealed pixels, mean error generated {generated_error:.5}, \
         50/50 blend {blend_error:.5}, current frame {current_error:.5}"
    );
    assert!(pixels > 100, "only {pixels} revealed pixels");
    assert!(
        generated_error < blend_error,
        "the revealed background ({generated_error:.5}) is no better than a blend ({blend_error:.5})"
    );
    assert!(
        generated_error < 0.1,
        "the revealed background is filled implausibly: mean error {generated_error:.5}"
    );
}

#[test]
fn a_panning_camera_is_interpolated_closer_to_the_truth_than_its_neighbours() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    // Rendered at two thirds of the output, as with the upscaler's Quality mode.
    let render = [DISPLAY[0] * 2 / 3, DISPLAY[1] * 2 / 3];
    let (generated, previous, current) = generate(&gpu, &renderer, DISPLAY, render, panning, None);
    let truth = renderer.truth(&gpu, DISPLAY, (FRAMES - 1) as f32 - 0.5, panning);
    let comparison = Comparison::new(&generated, &previous, &current, &truth);
    comparison.report("panning");
    comparison.assert_better("panning");
}

#[test]
fn the_optical_flow_finds_motion_the_game_vectors_miss() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let (generated, previous, current) = generate(
        &gpu,
        &renderer,
        DISPLAY,
        DISPLAY,
        panning_without_motion,
        None,
    );
    let truth = renderer.truth(&gpu, DISPLAY, (FRAMES - 1) as f32 - 0.5, panning);
    let comparison = Comparison::new(&generated, &previous, &current, &truth);
    comparison.report("panning, optical flow only");
    comparison.assert_better("panning, optical flow only");
}

/// A premultiplied UI: a translucent panel with opaque bars (text) on it.
fn ui_texture(gpu: &Gpu, size: [u32; 2]) -> (wgpu::Texture, Vec<[u8; 4]>) {
    let mut pixels = vec![[0u8; 4]; (size[0] * size[1]) as usize];
    for y in 0..size[1] {
        for x in 0..size[0] {
            let panel = (20..220).contains(&x) && (size[1] - 70..size[1] - 16).contains(&y);
            let text = panel && (x / 6) % 3 != 0 && (y / 5) % 2 == 1;
            let pixel = &mut pixels[(y * size[0] + x) as usize];
            if text {
                *pixel = [240, 240, 250, 255];
            } else if panel {
                // 50% dark blue, premultiplied.
                *pixel = [10, 20, 60, 128];
            }
        }
    }
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("ui"),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(&pixels),
    );
    (texture, pixels)
}

#[test]
fn the_ui_is_composited_and_never_interpolated() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let (ui, ui_pixels) = ui_texture(&gpu, DISPLAY);
    let frame = Frame::new(&gpu.device, DISPLAY, DISPLAY);
    let plain = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm);
    let with_ui = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm);
    let mut fg_plain = Fsr3FrameGeneration::new(&gpu.device);
    let mut fg_ui = Fsr3FrameGeneration::new(&gpu.device);
    for index in 0..FRAMES {
        step(
            &gpu,
            &renderer,
            &frame,
            moving_disk,
            index as f32,
            index == 0,
            &mut [
                Generator {
                    fg: &mut fg_plain,
                    output: &plain,
                    ui: None,
                },
                Generator {
                    fg: &mut fg_ui,
                    output: &with_ui,
                    ui: Some(&ui),
                },
            ],
        );
    }
    let plain = read(&gpu, &plain, DISPLAY);
    let with_ui = read(&gpu, &with_ui, DISPLAY);
    let (mut opaque, mut translucent, mut clear) = (0, 0, 0);
    let mut worst = 0i32;
    for (i, ui) in ui_pixels.iter().enumerate() {
        let got = &with_ui.raw[4 * i..4 * i + 3];
        let under = &plain.raw[4 * i..4 * i + 3];
        match ui[3] {
            // The UI's own pixels, exactly.
            255 => {
                assert_eq!(got, &ui[..3], "an opaque UI pixel at {i} was not the UI");
                opaque += 1;
            }
            // Nothing over the generated frame: the frame, exactly.
            0 => {
                assert_eq!(got, under, "a pixel without UI at {i} changed");
                clear += 1;
            }
            // (1 - a) * colour + ui, from the unrounded colour: within one step of 8 bits.
            alpha => {
                let a = f32::from(alpha) / 255.0;
                for c in 0..3 {
                    let expected = (1.0 - a) * f32::from(under[c]) + f32::from(ui[c]);
                    let difference = (f32::from(got[c]) - expected).abs();
                    worst = worst.max(difference.ceil() as i32);
                    assert!(
                        difference <= 1.0,
                        "a translucent UI pixel at {i} is {got:?}, expected about {expected}"
                    );
                }
                translucent += 1;
            }
        }
    }
    println!(
        "ui: {opaque} opaque pixels exact, {clear} clear pixels exact, {translucent} translucent \
         within {worst} step(s)"
    );
    assert!(opaque > 1000 && translucent > 1000);
}

#[test]
fn a_reset_copies_the_current_frame_and_two_runs_are_identical() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let frame = Frame::new(
        &gpu.device,
        DISPLAY,
        [DISPLAY[0] * 2 / 3, DISPLAY[1] * 2 / 3],
    );
    let outputs = [
        output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm),
        output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm),
        output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba16Float),
    ];
    let mut fgs = [
        Fsr3FrameGeneration::new(&gpu.device),
        Fsr3FrameGeneration::new(&gpu.device),
        Fsr3FrameGeneration::new(&gpu.device),
    ];
    let reset_frames = [0, 9];
    for index in 0..FRAMES {
        let reset = reset_frames.contains(&index);
        let [a, b, c] = &mut fgs;
        step(
            &gpu,
            &renderer,
            &frame,
            panning,
            index as f32,
            reset,
            &mut [
                Generator {
                    fg: a,
                    output: &outputs[0],
                    ui: None,
                },
                Generator {
                    fg: b,
                    output: &outputs[1],
                    ui: None,
                },
                Generator {
                    fg: c,
                    output: &outputs[2],
                    ui: None,
                },
            ],
        );
        let first = read(&gpu, &outputs[0], DISPLAY);
        let second = read(&gpu, &outputs[1], DISPLAY);
        assert!(
            first.raw == second.raw,
            "frame {index}: two generators on the same inputs differ"
        );
        let float = read(&gpu, &outputs[2], DISPLAY);
        assert!(
            float.pixels.iter().flatten().all(|v| v.is_finite()),
            "frame {index}: the Rgba16Float output has a NaN or infinity"
        );
        if reset {
            // The generated frame after a reset is the current frame.
            let current = read(&gpu, &frame.current, DISPLAY);
            for (i, (got, expected)) in first.raw.chunks(4).zip(current.raw.chunks(4)).enumerate() {
                assert_eq!(
                    &got[..3],
                    &expected[..3],
                    "frame {index}: pixel {i} is not the current frame's"
                );
            }
            let (error, _) = mean_error(&float, &current, |_, _| true);
            assert!(
                error < 1e-3,
                "frame {index}: the Rgba16Float copy is off by {error}"
            );
        }
    }
    println!(
        "reset: frames 0 and 9 copy the current frame; two generators byte-identical over {FRAMES} frames"
    );
}

#[test]
fn sizes_and_formats_reallocate_and_every_pipeline_validates() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut fg = Fsr3FrameGeneration::new(&gpu.device);
    let mut direct = Fsr3FrameGeneration::new(&gpu.device);
    for (display, render) in [
        (DISPLAY, DISPLAY),
        ([320, 200], [240, 150]),
        ([100, 70], [100, 70]),
        (DISPLAY, [384, 216]),
    ] {
        let frame = Frame::new(&gpu.device, display, render);
        // A format only a draw can fill, and one written directly, side by side.
        let drawn = output_texture(&gpu.device, display, wgpu::TextureFormat::Bgra8Unorm);
        let stored = output_texture(&gpu.device, display, wgpu::TextureFormat::Rgba8Unorm);
        for index in 0..8 {
            step(
                &gpu,
                &renderer,
                &frame,
                moving_disk,
                index as f32,
                index == 0,
                &mut [
                    Generator {
                        fg: &mut fg,
                        output: &drawn,
                        ui: None,
                    },
                    Generator {
                        fg: &mut direct,
                        output: &stored,
                        ui: None,
                    },
                ],
            );
        }
        let drawn = read(&gpu, &drawn, display);
        let stored = read(&gpu, &stored, display);
        let (error, _) = mean_error(&drawn, &stored, |_, _| true);
        println!(
            "{display:?} from {render:?}: Bgra8Unorm (drawn) against Rgba8Unorm (stored): mean difference {error:.6}"
        );
        assert!(
            error < 1e-6,
            "{display:?}: the drawn output differs from the stored one"
        );
        let truth = renderer.truth(&gpu, display, 6.5, moving_disk);
        let similarity = ssim(&stored, &truth);
        assert!(
            similarity > 0.5,
            "{display:?}: SSIM {similarity:.4} against the truth"
        );
    }

    // Dynamic resolution: the render size changes every frame inside a pool the size of the
    // output, with no reset, as the engine's controller would change it.
    let mut frame = Frame::pooled(&gpu.device, DISPLAY, DISPLAY, DISPLAY);
    let output = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm);
    let mut dynamic = Fsr3FrameGeneration::new(&gpu.device);
    let render_sizes = [[384, 216], [448, 252], [512, 288], [400, 225]];
    for index in 0..FRAMES {
        frame.render_size = render_sizes[index as usize % render_sizes.len()];
        step(
            &gpu,
            &renderer,
            &frame,
            moving_disk,
            index as f32,
            index == 0,
            &mut [Generator {
                fg: &mut dynamic,
                output: &output,
                ui: None,
            }],
        );
    }
    let generated = read(&gpu, &output, DISPLAY);
    let truth = renderer.truth(&gpu, DISPLAY, (FRAMES - 1) as f32 - 0.5, moving_disk);
    let similarity = ssim(&generated, &truth);
    println!("dynamic render size inside a pool: SSIM {similarity:.4} against the truth");
    assert!(
        similarity > 0.95,
        "dynamic resolution: SSIM {similarity:.4}"
    );
    println!("{dynamic:?}");

    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "validation error: {error:?}");
}

/// A 4K output with a maximum render size of 1.5x: 5760x3240, also the size of the window that
/// panicked on its first generated frame (`--window-size 3840x2160` on a display scaled to
/// 150%). The game vector field's X and Y are 74.6 MB each; one buffer of both was 149.3 MB, over
/// the 128 MiB binding limit the engine's device has.
#[test]
fn a_4k_output_with_a_1_5x_maximum_render_size_binds_within_the_limits() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    let display = [3840, 2160];
    let pool = [5760, 3240];
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let mut fg = Fsr3FrameGeneration::new(&gpu.device);
    let output = output_texture(&gpu.device, display, wgpu::TextureFormat::Rgba8Unorm);
    // At the pool's size, then inside it at the output's.
    for render in [pool, display] {
        let frame = Frame::pooled(&gpu.device, display, render, pool);
        for index in 0..3 {
            step(
                &gpu,
                &renderer,
                &frame,
                moving_disk,
                index as f32,
                index == 0,
                &mut [Generator {
                    fg: &mut fg,
                    output: &output,
                    ui: None,
                }],
            );
        }
    }
    let generated = read(&gpu, &output, display);
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "validation error: {error:?}");
    assert!(
        generated.raw.chunks(4).any(|pixel| pixel[..3] != [0, 0, 0]),
        "the generated frame is black"
    );
    println!("{fg:?}");
}

/// Past the device's limits (an 8K output with a maximum render size of 1.5x, 11520x6480, whose
/// render-sized buffers would be 298.6 MB each), the frame fails with the reason before anything
/// is made: no validation error, no panic.
#[test]
fn a_frame_past_the_binding_limit_fails_with_a_reason() {
    let Some(gpu) = gpu() else { return };
    let display = [7680, 4320];
    let pool = [11520, 6480];
    let limits = gpu.device.limits();
    if limits.max_texture_dimension_2d < pool[0] {
        println!(
            "skipping: the device's textures stop at {}",
            limits.max_texture_dimension_2d
        );
        return;
    }
    if limits.max_storage_buffer_binding_size >= 4 * u64::from(pool[0] * pool[1]) {
        println!("skipping: the device binds the buffers this size takes");
        return;
    }
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    // Nothing is drawn: the generator refuses the frame before it reads a texel.
    let frame = Frame::pooled(&gpu.device, display, display, pool);
    let output = output_texture(&gpu.device, display, wgpu::TextureFormat::Rgba8Unorm);
    let mut fg = Fsr3FrameGeneration::new(&gpu.device);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let inputs = InterpolationInputs {
        current: &frame.current,
        depth: &frame.depth,
        motion: &frame.motion,
        ui: None,
        output: &output,
        render_size: frame.render_size,
        output_size: frame.display_size,
        jitter: [0.0; 2],
        near: NEAR,
        far: FAR,
        vertical_fov: VERTICAL_FOV,
        reset: true,
        delta_seconds: 1.0 / 60.0,
        transfer_function: TransferFunction::Srgb,
    };
    let error = fg
        .record(&gpu.device, &gpu.queue, &mut encoder, &inputs)
        .expect_err("past the binding limit");
    println!("{error}");
    assert!(error.to_string().contains("game vector field"), "{error}");
    gpu.queue.submit([encoder.finish()]);
    let validation = pollster::block_on(scope.pop());
    assert!(validation.is_none(), "validation error: {validation:?}");
}

/// The GPU cost at the sizes the engine runs, measured with timestamp queries where the device
/// has them (and by the wall clock otherwise). Run with `--ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn cost() {
    let Some(gpu) = gpu() else { return };
    let renderer = SceneRenderer::new(&gpu.device);
    for (render_size, display_size) in [([1280, 720], [1920, 1080]), ([2560, 1440], [3840, 2160])] {
        let frame = Frame::new(&gpu.device, display_size, render_size);
        let output = output_texture(&gpu.device, display_size, wgpu::TextureFormat::Rgba8Unorm);
        let mut fg = Fsr3FrameGeneration::new(&gpu.device);
        let query_set = gpu.timestamps.then(|| {
            gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("frame generation cost"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            })
        });
        let resolve = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame generation cost"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame generation cost readback"),
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut gpu_ms = Vec::new();
        let mut wall_ms = Vec::new();
        for index in 0..40u32 {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            renderer.draw_frame(&gpu.device, &mut encoder, &frame, index as f32, moving_disk);
            gpu.queue.submit([encoder.finish()]);
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("poll");

            let start = std::time::Instant::now();
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            if let Some(query_set) = &query_set {
                encoder.write_timestamp(query_set, 0);
            }
            let inputs = InterpolationInputs {
                current: &frame.current,
                depth: &frame.depth,
                motion: &frame.motion,
                ui: None,
                output: &output,
                render_size,
                output_size: display_size,
                jitter: [0.0; 2],
                near: NEAR,
                far: FAR,
                vertical_fov: VERTICAL_FOV,
                reset: index == 0,
                delta_seconds: 1.0 / 60.0,
                transfer_function: TransferFunction::Srgb,
            };
            fg.record(&gpu.device, &gpu.queue, &mut encoder, &inputs)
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
            // The first frames allocate and warm up; the optical flow runs in full from frame 6.
            if index < 12 {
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
            "{}x{} output from {}x{}: GPU {:.3} ms (timestamps; median of {}), submit to idle {:.3} ms",
            display_size[0],
            display_size[1],
            render_size[0],
            render_size[1],
            median(&mut gpu_ms),
            gpu_ms.len(),
            median(&mut wall_ms),
        );
    }
}

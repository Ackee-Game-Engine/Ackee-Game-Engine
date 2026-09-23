//! DLSS Frame Generation through `ackee_ngx` (Phase 22, milestone 22g), against the synthetic
//! frames the FSR 3 generator is tested on.
//!
//! - Without the shim, or on the wrong GPU or backend, Frame Generation says it is unavailable
//!   and why (always runs).
//! - With the shim built against the DLSS SDK, `nvngx_dlss.dll` and `nvngx_dlssg.dll` beside it,
//!   on an NVIDIA GPU that has Frame Generation, on D3D12 and then on Vulkan (with the instance
//!   and device made through `ackee_upscale::dlss`): a disk moving over a still background and a
//!   panning background are each generated closer to the true midpoint than the previous frame,
//!   the current frame and a 50/50 blend, by SSIM and by mean error; the UI comes through
//!   un-interpolated; a reset gives the current frame; the output formats and a render size that
//!   changes inside a pool all work without a validation error.
//!
//! A small renderer draws the scene analytically in a fragment shader: a textured background (a
//! rotated checkerboard under noise at several scales, and bright lines) that can pan, and a
//! striped disk in front of it that can move. The frames are tonemapped LDR colour, sRGB-encoded
//! in `Rgba8Unorm`, with 4x4 samples a pixel; the depth and motion are one sample a pixel at the
//! render size, in the engine's conventions (see the crate documentation). The ground truth for a
//! generated frame is the same scene drawn at the time halfway between its two frames.
//!
//! The GPU tests skip (pass with a message) when the machine cannot run Frame Generation, unless
//! `ACKEE_REQUIRE_DLSS=1`. When `DLSS_SDK` is set and `nvngx_dlss.dll` or `nvngx_dlssg.dll` is
//! missing beside the shim, it is copied there from the SDK's `lib/Windows_x86_64/rel` (inside
//! `target/`, never the repository).

use std::sync::Mutex;

use ackee_upscale::UpscaleError;
use ackee_upscale::dlss::{self, DlssFrameGeneration, FrameGenerationCamera};
use ackee_upscale::frame_generation::{FrameGenerator, InterpolationInputs, TransferFunction};
use wgpu::util::DeviceExt;

/// NGX is process-wide state; the GPU tests take turns.
static GPU: Mutex<()> = Mutex::new(());

const NEAR: f32 = 0.1;
const FAR: f32 = 100.0;
const VERTICAL_FOV: f32 = 1.0;
const DISK_RADIUS: f32 = 0.3;

fn required() -> bool {
    std::env::var("ACKEE_REQUIRE_DLSS").is_ok_and(|value| value == "1")
}

/// Skips (returns `None` with a message) or, when DLSS is required, fails.
fn skip<T>(why: impl std::fmt::Display) -> Option<T> {
    assert!(!required(), "ACKEE_REQUIRE_DLSS=1: {why}");
    eprintln!("skipping: {why}");
    None
}

// ---------------------------------------------------------------------------------------------
// Unavailable.

fn fake_adapter(vendor: u32, backend: wgpu::Backend) -> wgpu::AdapterInfo {
    let mut info = wgpu::AdapterInfo::new(wgpu::DeviceType::DiscreteGpu, backend);
    info.name = "test adapter".into();
    info.vendor = vendor;
    info
}

#[test]
fn frame_generation_says_why_it_is_unavailable() {
    match DlssFrameGeneration::available(&fake_adapter(0x1002, wgpu::Backend::Dx12)) {
        Err(UpscaleError::Unavailable(why)) => assert!(why.contains("NVIDIA"), "{why}"),
        other => panic!("an AMD adapter should be unavailable, got {other:?}"),
    }
    match DlssFrameGeneration::available(&fake_adapter(dlss::NVIDIA_VENDOR, wgpu::Backend::Gl)) {
        Err(UpscaleError::Unavailable(why)) => assert!(why.contains("D3D12"), "{why}"),
        other => panic!("a GL adapter should be unavailable, got {other:?}"),
    }

    // A device on whatever adapter there is, and a shim directory with nothing in it.
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("no adapter: only the probe was checked");
        return;
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        eprintln!("no device: only the probe was checked");
        return;
    };
    let empty = std::env::temp_dir().join(format!("ackee-dlssg-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let result = DlssFrameGeneration::new_with_shim_dir(&device, &queue, &empty);
    let _ = std::fs::remove_dir_all(&empty);
    match result {
        Err(UpscaleError::Unavailable(why)) => {
            eprintln!("as expected: {why}");
            assert!(
                why.contains("ackee_ngx.dll") || why.contains("Windows"),
                "the reason should name the missing shim: {why}"
            );
        }
        Err(other) => panic!("expected Unavailable, got {other:?}"),
        Ok(_) => panic!("Frame Generation loaded a shim from an empty directory"),
    }
}

// ---------------------------------------------------------------------------------------------
// Devices.

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    timestamps: bool,
}

/// Makes sure the shim loads and NVIDIA's DLLs are beside it, copying them from `DLSS_SDK`.
fn shim_ready() -> Result<(), String> {
    if !cfg!(windows) {
        return Err("DLSS is Windows-only".into());
    }
    let shim = dlss::library().map_err(|error| error.to_string())?;
    let dir = shim.parent().expect("the shim is in a directory");
    for name in ["nvngx_dlss.dll", "nvngx_dlssg.dll"] {
        let dll = dir.join(name);
        if dll.is_file() {
            continue;
        }
        let sdk = std::env::var_os("DLSS_SDK")
            .ok_or_else(|| format!("no {name} in {} and DLSS_SDK is not set", dir.display()))?;
        let source = std::path::Path::new(&sdk)
            .join("lib/Windows_x86_64/rel")
            .join(name);
        std::fs::copy(&source, &dll)
            .map_err(|error| format!("copying {} failed: {error}", source.display()))?;
        eprintln!("copied {} -> {}", source.display(), dll.display());
    }
    Ok(())
}

fn nvidia_adapter(instance: &wgpu::Instance, backends: wgpu::Backends) -> Option<wgpu::Adapter> {
    pollster::block_on(instance.enumerate_adapters(backends))
        .into_iter()
        .find(|adapter| adapter.get_info().vendor == dlss::NVIDIA_VENDOR)
}

fn device_descriptor(adapter: &wgpu::Adapter) -> (wgpu::DeviceDescriptor<'static>, bool) {
    let wanted = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    let features = adapter.features() & wanted;
    (
        wgpu::DeviceDescriptor {
            label: Some("dlss frame generation test"),
            required_features: features,
            ..Default::default()
        },
        features == wanted,
    )
}

fn d3d12_gpu() -> Option<Gpu> {
    if let Err(why) = shim_ready() {
        return skip(why);
    }
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Some(adapter) = nvidia_adapter(&instance, wgpu::Backends::DX12) else {
        return skip("no NVIDIA adapter on D3D12");
    };
    if let Err(why) = DlssFrameGeneration::available(&adapter.get_info()) {
        return skip(why);
    }
    let (desc, timestamps) = device_descriptor(&adapter);
    let (device, queue) = pollster::block_on(adapter.request_device(&desc))
        .expect("a D3D12 device on the NVIDIA adapter");
    Some(Gpu {
        device,
        queue,
        timestamps,
    })
}

fn vulkan_gpu() -> Option<Gpu> {
    if let Err(why) = shim_ready() {
        return skip(why);
    }
    let instance = match dlss::create_vulkan_instance(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    }) {
        Ok(instance) => instance,
        Err(why) => return skip(why),
    };
    let Some(adapter) = nvidia_adapter(&instance, wgpu::Backends::VULKAN) else {
        return skip("no NVIDIA adapter on Vulkan");
    };
    eprintln!(
        "NGX asks for instance extensions {:?} and device extensions {:?}",
        dlss::vulkan_instance_extensions(),
        dlss::vulkan_device_extensions(&adapter)
    );
    let (desc, timestamps) = device_descriptor(&adapter);
    let (device, queue) = dlss::request_vulkan_device(&adapter, &desc)
        .expect("a Vulkan device with NGX's extensions");
    Some(Gpu {
        device,
        queue,
        timestamps,
    })
}

/// A generator on `gpu`, or a skip with the reason it cannot run.
fn generator(gpu: &Gpu) -> Option<DlssFrameGeneration> {
    match DlssFrameGeneration::new(&gpu.device, &gpu.queue) {
        Ok(fg) => Some(fg),
        Err(why) => skip(why),
    }
}

// ---------------------------------------------------------------------------------------------
// The scene (the FSR 3 generator's test scene).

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
    motion_scale: f32,
}

@group(0) @binding(0) var<uniform> scene: Scene;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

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
    }
}

/// The background pans about five pixels right and two down a frame, with the disk held still
/// in front of it.
fn panning(time: f32) -> SceneState {
    let velocity = [0.02, -0.013];
    SceneState {
        disk_center: [0.35, -0.2],
        disk_velocity: [0.0; 2],
        pan: [velocity[0] * time, velocity[1] * time],
        pan_velocity: velocity,
    }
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
            motion_scale: 1.0,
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
    fg: &'a mut DlssFrameGeneration,
    output: &'a wgpu::Texture,
    ui: Option<&'a wgpu::Texture>,
}

fn inputs<'a>(
    frame: &'a Frame,
    output: &'a wgpu::Texture,
    ui: Option<&'a wgpu::Texture>,
    reset: bool,
) -> InterpolationInputs<'a> {
    InterpolationInputs {
        current: &frame.current,
        depth: &frame.depth,
        motion: &frame.motion,
        ui,
        output,
        render_size: frame.render_size,
        output_size: frame.display_size,
        jitter: [0.0; 2],
        near: NEAR,
        far: FAR,
        vertical_fov: VERTICAL_FOV,
        reset,
        delta_seconds: 1.0 / 60.0,
        transfer_function: TransferFunction::Srgb,
    }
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
        let inputs = inputs(frame, generator.output, generator.ui, reset);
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

// ---------------------------------------------------------------------------------------------
// Measures.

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
/// Enough frames after the first (which only fills NGX's history) for it to settle.
const FRAMES: u32 = 14;

/// Runs a sequence and returns the last generated frame and the two frames it sits between.
fn generate(
    gpu: &Gpu,
    renderer: &SceneRenderer,
    display_size: [u32; 2],
    render_size: [u32; 2],
    scene: fn(f32) -> SceneState,
    camera: Option<fn(f32) -> FrameGenerationCamera>,
) -> Option<(Image, Image, Image)> {
    let frame = Frame::new(&gpu.device, display_size, render_size);
    let output = output_texture(&gpu.device, display_size, wgpu::TextureFormat::Rgba8Unorm);
    let mut fg = generator(gpu)?;
    let mut previous = None;
    for index in 0..FRAMES {
        if index == FRAMES - 1 {
            previous = Some(read(gpu, &frame.current, display_size));
        }
        if let Some(camera) = camera {
            fg.set_camera(Some(camera(index as f32)));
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
                ui: None,
            }],
        );
    }
    let generated = read(gpu, &output, display_size);
    let current = read(gpu, &frame.current, display_size);
    Some((generated, previous.expect("previous frame"), current))
}

// ---------------------------------------------------------------------------------------------
// The checks, run on each backend.

fn moving_object(gpu: &Gpu, renderer: &SceneRenderer, backend: &str) -> Option<()> {
    let (generated, previous, current) =
        generate(gpu, renderer, DISPLAY, DISPLAY, moving_disk, None)?;
    let time = (FRAMES - 1) as f32 - 0.5;
    let truth = renderer.truth(gpu, DISPLAY, time, moving_disk);
    let comparison = Comparison::new(&generated, &previous, &current, &truth);
    let name = format!("{backend}: moving disk");
    comparison.report(&name);
    comparison.assert_better(&name);

    // Disocclusion: what the previous frame's disk covered and the truth shows uncovered.
    let revealed = |x, y| {
        in_disk(DISPLAY, moving_disk(time - 0.5), x, y)
            && !in_disk(DISPLAY, moving_disk(time), x, y)
    };
    let (generated_error, pixels) = mean_error(&generated, &truth, revealed);
    let (blend_error, _) = mean_error(&previous.average(&current), &truth, revealed);
    println!(
        "{backend}: disocclusion: {pixels} revealed pixels, mean error generated \
         {generated_error:.5}, 50/50 blend {blend_error:.5}"
    );
    assert!(pixels > 100, "only {pixels} revealed pixels");
    assert!(
        generated_error < blend_error,
        "{backend}: the revealed background ({generated_error:.5}) is no better than a blend \
         ({blend_error:.5})"
    );
    Some(())
}

/// How far the scene's background is from the camera (its depth is drawn for this distance).
const BACKGROUND_DISTANCE: f32 = 50.0;

/// The camera that draws the panning scene: it slides parallel to the background, which is a
/// plane at [`BACKGROUND_DISTANCE`], so the background moves across the screen by exactly the
/// pan, and the disk moves with the camera. The projection is the scene's.
fn panning_camera(time: f32) -> FrameGenerationCamera {
    let aspect = DISPLAY[0] as f32 / DISPLAY[1] as f32;
    let focal = 1.0 / (VERTICAL_FOV * 0.5).tan();
    let projection = {
        let range = FAR / (NEAR - FAR);
        [
            focal / aspect,
            0.0,
            0.0,
            0.0,
            0.0,
            focal,
            0.0,
            0.0,
            0.0,
            0.0,
            range,
            -1.0,
            0.0,
            0.0,
            range * NEAR,
            0.0,
        ]
    };
    let view = |time: f32| {
        let pan = panning(time).pan;
        // A background point shows at NDC x = focal / aspect * (point.x - camera.x) / distance
        // (and y likewise without the aspect), so for the background to move by the pan, the
        // camera moves the other way by pan * distance * aspect / focal.
        let x = -pan[0] * BACKGROUND_DISTANCE * aspect / focal;
        let y = -pan[1] * BACKGROUND_DISTANCE / focal;
        let mut m = [0.0f32; 16];
        m[0] = 1.0;
        m[5] = 1.0;
        m[10] = 1.0;
        m[15] = 1.0;
        m[12] = -x;
        m[13] = -y;
        m
    };
    FrameGenerationCamera {
        world_to_view: view(time),
        view_to_clip: projection,
        previous_world_to_view: view(time - 1.0),
        previous_view_to_clip: projection,
    }
}

fn panning_camera_check(gpu: &Gpu, renderer: &SceneRenderer, backend: &str) -> Option<()> {
    // Rendered at two thirds of the output, as with the upscaler's Quality mode.
    let render = [DISPLAY[0] * 2 / 3, DISPLAY[1] * 2 / 3];
    let truth = renderer.truth(gpu, DISPLAY, (FRAMES - 1) as f32 - 0.5, panning);
    for (label, camera) in [
        ("panning, still camera", None),
        (
            "panning, sliding camera",
            Some(panning_camera as fn(f32) -> FrameGenerationCamera),
        ),
    ] {
        let (generated, previous, current) =
            generate(gpu, renderer, DISPLAY, render, panning, camera)?;
        let comparison = Comparison::new(&generated, &previous, &current, &truth);
        let name = format!("{backend}: {label}");
        comparison.report(&name);
        comparison.assert_better(&name);
    }
    Some(())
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

fn ui_check(gpu: &Gpu, renderer: &SceneRenderer, backend: &str) -> Option<()> {
    let (ui, ui_pixels) = ui_texture(gpu, DISPLAY);
    let frame = Frame::new(&gpu.device, DISPLAY, DISPLAY);
    let plain = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm);
    let with_ui = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm);
    let mut fg_plain = generator(gpu)?;
    let mut fg_ui = generator(gpu)?;
    for index in 0..FRAMES {
        step(
            gpu,
            renderer,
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
    let plain = read(gpu, &plain, DISPLAY);
    let with_ui = read(gpu, &with_ui, DISPLAY);
    let (mut opaque, mut translucent, mut clear) = (0, 0, 0);
    let (mut worst_translucent, mut worst_clear) = (0i32, 0i32);
    for (i, ui) in ui_pixels.iter().enumerate() {
        let got = &with_ui.raw[4 * i..4 * i + 3];
        let under = &plain.raw[4 * i..4 * i + 3];
        match ui[3] {
            // The UI's own pixels, exactly: nothing of the frame under them shows.
            255 => {
                assert_eq!(
                    got,
                    &ui[..3],
                    "{backend}: an opaque UI pixel at {i} was not the UI"
                );
                opaque += 1;
            }
            // Nothing over the generated frame: the frame, as the generator without a UI made
            // it (two NGX features on the same inputs; any difference is NGX's own).
            0 => {
                for c in 0..3 {
                    worst_clear = worst_clear.max((i32::from(got[c]) - i32::from(under[c])).abs());
                }
                clear += 1;
            }
            // (1 - a) * colour + ui.
            alpha => {
                let a = f32::from(alpha) / 255.0;
                for c in 0..3 {
                    let expected = (1.0 - a) * f32::from(under[c]) + f32::from(ui[c]);
                    let difference = (f32::from(got[c]) - expected).abs();
                    worst_translucent = worst_translucent.max(difference.ceil() as i32);
                }
                translucent += 1;
            }
        }
    }
    println!(
        "{backend}: ui: {opaque} opaque pixels exact, {clear} clear pixels within {worst_clear} \
         step(s) of the UI-less generator, {translucent} translucent within \
         {worst_translucent} step(s) of (1 - a) * colour + ui"
    );
    assert!(opaque > 1000 && translucent > 1000);
    assert!(
        worst_clear <= 1,
        "{backend}: pixels without UI differ by {worst_clear} steps between two generators"
    );
    assert!(
        worst_translucent <= 2,
        "{backend}: translucent UI pixels are {worst_translucent} steps from the composite"
    );
    Some(())
}

fn reset_check(gpu: &Gpu, renderer: &SceneRenderer, backend: &str) -> Option<()> {
    let frame = Frame::new(
        &gpu.device,
        DISPLAY,
        [DISPLAY[0] * 2 / 3, DISPLAY[1] * 2 / 3],
    );
    let output = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm);
    let float = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba16Float);
    let mut fg = generator(gpu)?;
    let mut fg_float = generator(gpu)?;
    let reset_frames = [0, 9];
    for index in 0..FRAMES {
        let reset = reset_frames.contains(&index);
        step(
            gpu,
            renderer,
            &frame,
            panning,
            index as f32,
            reset,
            &mut [
                Generator {
                    fg: &mut fg,
                    output: &output,
                    ui: None,
                },
                Generator {
                    fg: &mut fg_float,
                    output: &float,
                    ui: None,
                },
            ],
        );
        let generated = read(gpu, &output, DISPLAY);
        let generated_float = read(gpu, &float, DISPLAY);
        assert!(
            generated_float
                .pixels
                .iter()
                .flatten()
                .all(|v| v.is_finite()),
            "{backend}: frame {index}: the Rgba16Float output has a NaN or infinity"
        );
        if reset {
            let current = read(gpu, &frame.current, DISPLAY);
            let (error, _) = mean_error(&generated, &current, |_, _| true);
            let (float_error, _) = mean_error(&generated_float, &current, |_, _| true);
            println!(
                "{backend}: reset at frame {index}: the generated frame is off the current one by \
                 {error:.6} (Rgba8Unorm) and {float_error:.6} (Rgba16Float)"
            );
            assert!(
                error < 1e-3 && float_error < 1e-3,
                "{backend}: frame {index}: a reset did not give the current frame"
            );
        }
    }
    Some(())
}

fn formats_check(gpu: &Gpu, renderer: &SceneRenderer, backend: &str) -> Option<()> {
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
    for (display, render) in [(DISPLAY, DISPLAY), ([320, 200], [240, 150])] {
        let frame = Frame::new(&gpu.device, display, render);
        let drawn = output_texture(&gpu.device, display, wgpu::TextureFormat::Bgra8Unorm);
        let stored = output_texture(&gpu.device, display, wgpu::TextureFormat::Rgba8Unorm);
        let mut fg_drawn = generator(gpu)?;
        let mut fg_stored = generator(gpu)?;
        for index in 0..8 {
            step(
                gpu,
                renderer,
                &frame,
                moving_disk,
                index as f32,
                index == 0,
                &mut [
                    Generator {
                        fg: &mut fg_drawn,
                        output: &drawn,
                        ui: None,
                    },
                    Generator {
                        fg: &mut fg_stored,
                        output: &stored,
                        ui: None,
                    },
                ],
            );
        }
        let drawn = read(gpu, &drawn, display);
        let stored = read(gpu, &stored, display);
        let (difference, _) = mean_error(&drawn, &stored, |_, _| true);
        let truth = renderer.truth(gpu, display, 6.5, moving_disk);
        let similarity = ssim(&stored, &truth);
        println!(
            "{backend}: {display:?} from {render:?}: Bgra8Unorm (drawn) against Rgba8Unorm \
             (stored) mean difference {difference:.6}; SSIM {similarity:.4} against the truth"
        );
        assert!(
            difference < 2e-3,
            "{backend}: the drawn output differs from the stored one"
        );
        assert!(similarity > 0.9, "{backend}: SSIM {similarity:.4}");
    }

    // Dynamic resolution: the render size changes every frame inside a pool the size of the
    // output, with no reset, as the engine's controller would change it.
    let mut frame = Frame::pooled(&gpu.device, DISPLAY, DISPLAY, DISPLAY);
    let output = output_texture(&gpu.device, DISPLAY, wgpu::TextureFormat::Rgba8Unorm);
    let mut dynamic = generator(gpu)?;
    let render_sizes = [[384, 216], [448, 252], [512, 288], [400, 225]];
    for index in 0..FRAMES {
        frame.render_size = render_sizes[index as usize % render_sizes.len()];
        step(
            gpu,
            renderer,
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
    let generated = read(gpu, &output, DISPLAY);
    let truth = renderer.truth(gpu, DISPLAY, (FRAMES - 1) as f32 - 0.5, moving_disk);
    let similarity = ssim(&generated, &truth);
    println!(
        "{backend}: dynamic render size inside a pool: SSIM {similarity:.4} against the truth"
    );
    assert!(
        similarity > 0.95,
        "{backend}: dynamic resolution: SSIM {similarity:.4}"
    );

    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{backend}: validation error: {error:?}");
    Some(())
}

/// One of the checks: `None` when it skipped.
type Check = fn(&Gpu, &SceneRenderer, &str) -> Option<()>;

fn run_all(gpu: &Gpu, backend: &str) {
    let renderer = SceneRenderer::new(&gpu.device);
    let checks: [(&str, Check); 5] = [
        ("moving object", moving_object),
        ("panning", panning_camera_check),
        ("ui", ui_check),
        ("reset", reset_check),
        ("formats", formats_check),
    ];
    for (name, check) in checks {
        if check(gpu, &renderer, backend).is_none() {
            eprintln!("{backend}: {name} skipped");
            return;
        }
    }
}

#[test]
fn d3d12_generates_frames_between_rendered_ones() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = d3d12_gpu() else { return };
    run_all(&gpu, "D3D12");
}

#[test]
fn vulkan_generates_frames_between_rendered_ones() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = vulkan_gpu() else { return };
    run_all(&gpu, "Vulkan");
}

// ---------------------------------------------------------------------------------------------
// Cost.

/// The GPU cost at the sizes the engine runs, on each backend: the timestamps bracket the
/// copy into NGX's backbuffer, NGX's own work (on the same queue) and the composite. Run with
/// `--ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn cost() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for (backend, gpu) in [("D3D12", d3d12_gpu()), ("Vulkan", vulkan_gpu())] {
        let Some(gpu) = gpu else { continue };
        measure(&gpu, backend);
    }
}

fn measure(gpu: &Gpu, backend: &str) {
    let renderer = SceneRenderer::new(&gpu.device);
    for (render_size, display_size) in [([1280, 720], [1920, 1080]), ([2560, 1440], [3840, 2160])] {
        let frame = Frame::new(&gpu.device, display_size, render_size);
        let output = output_texture(&gpu.device, display_size, wgpu::TextureFormat::Rgba8Unorm);
        let Some(mut fg) = generator(gpu) else { return };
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
            fg.record(
                &gpu.device,
                &gpu.queue,
                &mut encoder,
                &inputs(&frame, &output, None, index == 0),
            )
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
            if index < 10 {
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
            "{backend}: {}x{} output from {}x{}: GPU {:.3} ms (timestamps; median of {}), \
             submit to idle {:.3} ms",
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

//! DLSS through `ackee_ngx` (Phase 22, milestone 22e).
//!
//! - Without the shim, or on the wrong GPU, DLSS says it is unavailable and why (always runs).
//! - With the shim built against the DLSS SDK and `nvngx_dlss.dll` beside it, on an NVIDIA GPU:
//!   a synthetic jittered scene -- a rotated checkerboard with a ringed disk moving across it --
//!   upscaled from 1280×720 to 1920×1080 over 32 frames comes out finite, not black, and closer
//!   to a 4×4-supersampled ground truth than a bilinear stretch by SSIM; the same holds for DLAA
//!   at 1920×1080. This runs on D3D12, then on Vulkan with the instance and device made through
//!   `ackee_upscale::dlss`.
//!
//! The GPU tests skip (pass with a message) when the machine cannot run DLSS -- not Windows, no
//! NVIDIA adapter, or no shim built with the SDK -- unless `ACKEE_REQUIRE_DLSS=1`. When
//! `DLSS_SDK` is set and `nvngx_dlss.dll` is missing beside the shim, it is copied there from
//! the SDK's `lib/Windows_x86_64/rel` (inside `target/`, never the repository).
//!
//! The conventions are checked too: handing DLSS the jitter with either axis flipped, or the
//! motion reversed, scores worse than the conversion `dlss.rs` documents.
//!
//! `ACKEE_DLSS_RUNTIME=streamline` runs the same tests with the instance and device made through
//! NVIDIA Streamline (Phase 117a) in place of the NGX shim. Streamline is started once in a
//! process, for one graphics API, so that run needs a process a test (cargo-nextest).
//!
//! 28e: DLSS spliced into the caller's commands ([`Upscaler::record_into`], NGX's evaluation in
//! an encoder of its own between the frame's) draws byte for byte what the older submitting
//! path draws (`ACKEE_DLSS_SPLICE=off`), and submits nothing of the frame early.
//! `ACKEE_DLSS_SIGN_SWEEP=1` adds both jitter axes flipped and no motion at all to the printout.

use std::sync::Mutex;

use ackee_upscale::bilinear::Bilinear;
use ackee_upscale::dlss::{self, Dlss};
use ackee_upscale::{
    CommandSequence, Quality, UpscaleError, UpscaleInputs, Upscaler, jitter_phases,
};

/// NGX is process-wide state; the GPU tests take turns.
static GPU: Mutex<()> = Mutex::new(());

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
fn dlss_says_why_it_is_unavailable() {
    let amd = dlss::probe(&fake_adapter(0x1002, wgpu::Backend::Dx12));
    match amd {
        Err(UpscaleError::Unavailable(why)) => assert!(why.contains("NVIDIA"), "{why}"),
        other => panic!("an AMD adapter should be unavailable, got {other:?}"),
    }
    let gl = dlss::probe(&fake_adapter(dlss::NVIDIA_VENDOR, wgpu::Backend::Gl));
    match gl {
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
    let empty = std::env::temp_dir().join(format!("ackee-dlss-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let result = Dlss::new_with_shim_dir(&device, &queue, &empty);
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
        Ok(_) => panic!("DLSS loaded a shim from an empty directory"),
    }
}

// ---------------------------------------------------------------------------------------------
// Devices.

/// Whether this run is of DLSS on Streamline rather than on the NGX shim.
fn on_streamline() -> bool {
    std::env::var("ACKEE_DLSS_RUNTIME").is_ok_and(|value| value == "streamline")
}

/// A device of `backends` that Streamline serves.
#[cfg(windows)]
fn streamline_gpu(backends: wgpu::Backends) -> Option<Gpu> {
    use ackee_streamline::Feature;
    use ackee_upscale::dlss::streamline;
    let instance = match streamline::create_instance(
        &wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        },
        &[Feature::SuperResolution],
    ) {
        Ok(instance) => instance,
        Err(why) => return skip(why),
    };
    let Some(adapter) = nvidia_adapter(&instance, backends) else {
        return skip("no NVIDIA adapter through Streamline");
    };
    if let Err(why) = streamline::supported(&adapter, Feature::SuperResolution) {
        return skip(why);
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor()))
        .expect("a device through Streamline");
    let session = streamline::adopt(&device);
    assert!(session.is_some(), "Streamline takes the device");
    let dlss = Dlss::new(&device, &queue).expect("DLSS on Streamline");
    assert_eq!(dlss.runtime(), "streamline");
    Some(Gpu {
        _streamline: session,
        device,
        queue,
        info: adapter.get_info(),
    })
}

#[cfg(not(windows))]
fn streamline_gpu(_: wgpu::Backends) -> Option<Gpu> {
    skip("Streamline is for Windows only")
}

struct Gpu {
    /// Streamline stops before the device goes.
    #[cfg(windows)]
    _streamline: Option<dlss::streamline::Session>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
}

/// Makes sure the shim loads and `nvngx_dlss.dll` is beside it, copying it from `DLSS_SDK`.
fn shim_ready() -> Result<(), String> {
    if !cfg!(windows) {
        return Err("DLSS is Windows-only".into());
    }
    let shim = dlss::library().map_err(|error| error.to_string())?;
    let dir = shim.parent().expect("the shim is in a directory");
    let dll = dir.join("nvngx_dlss.dll");
    if !dll.is_file() {
        let sdk = std::env::var_os("DLSS_SDK").ok_or_else(|| {
            format!(
                "no nvngx_dlss.dll in {} and DLSS_SDK is not set",
                dir.display()
            )
        })?;
        let source = std::path::Path::new(&sdk).join("lib/Windows_x86_64/rel/nvngx_dlss.dll");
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

fn device_descriptor() -> wgpu::DeviceDescriptor<'static> {
    wgpu::DeviceDescriptor {
        label: Some("dlss test"),
        ..Default::default()
    }
}

fn d3d12_gpu() -> Option<Gpu> {
    if on_streamline() {
        return streamline_gpu(wgpu::Backends::DX12);
    }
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
    let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor()))
        .expect("a D3D12 device on the NVIDIA adapter");
    Some(Gpu {
        #[cfg(windows)]
        _streamline: None,
        device,
        queue,
        info: adapter.get_info(),
    })
}

fn vulkan_gpu() -> Option<Gpu> {
    if on_streamline() {
        return streamline_gpu(wgpu::Backends::VULKAN);
    }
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
    let (device, queue) = dlss::request_vulkan_device(&adapter, &device_descriptor())
        .expect("a Vulkan device with NGX's extensions");
    Some(Gpu {
        #[cfg(windows)]
        _streamline: None,
        device,
        queue,
        info: adapter.get_info(),
    })
}

// ---------------------------------------------------------------------------------------------
// The scene.

const SCENE: &str = r#"
struct Params {
    size: vec2<f32>,
    jitter: vec2<f32>,
    disk: vec2<f32>,
    velocity: vec2<f32>,
    motion_sign: f32,
    samples: f32,
    aspect: f32,
    _pad: f32,
}

@group(0) @binding(0) var<uniform> params: Params;

@vertex
fn vs_full(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Linear HDR colour at a point in [0, 1]^2 (y down); w is 1 on the disk.
fn scene(uv: vec2<f32>) -> vec4<f32> {
    let p = vec2<f32>(uv.x * params.aspect, uv.y);
    let d = p - vec2<f32>(params.disk.x * params.aspect, params.disk.y);
    let r = length(d);
    if r < 0.16 {
        let ring = step(0.5, fract(r * 36.0));
        return vec4<f32>(mix(vec3<f32>(0.9, 0.35, 0.1), vec3<f32>(2.0, 1.6, 0.6), ring), 1.0);
    }
    let c = cos(0.35);
    let s = sin(0.35);
    let q = vec2<f32>(c * p.x - s * p.y, s * p.x + c * p.y) * 42.0;
    let cell = (i32(floor(q.x)) + i32(floor(q.y))) & 1;
    let line = step(0.97, fract(p.x * 9.0));
    let base = select(vec3<f32>(0.04, 0.05, 0.07), vec3<f32>(0.75, 0.8, 0.85), cell == 1);
    return vec4<f32>(mix(base, vec3<f32>(1.5, 0.2, 0.2), line), 0.0);
}

struct Frame {
    @location(0) colour: vec4<f32>,
    @location(1) depth: f32,
    @location(2) motion: vec2<f32>,
}

@fragment
fn fs_scene(@builtin(position) position: vec4<f32>) -> Frame {
    // The projection moved by `jitter` render pixels (+y up), so this pixel centre sees the
    // scene at centre - jitter (x) and centre + jitter (y, which is down in pixels).
    let at = position.xy + vec2<f32>(-params.jitter.x, params.jitter.y);
    let sample = scene(at / params.size);
    var frame: Frame;
    frame.colour = vec4<f32>(sample.xyz, 1.0);
    frame.depth = select(0.9, 0.3, sample.w > 0.5);
    let velocity = select(vec2<f32>(0.0), params.velocity, sample.w > 0.5);
    // NDC, current minus previous, +y up.
    frame.motion = vec2<f32>(2.0 * velocity.x, -2.0 * velocity.y) * params.motion_sign;
    return frame;
}

@fragment
fn fs_truth(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let n = i32(params.samples);
    var sum = vec3<f32>(0.0);
    for (var j = 0; j < n; j++) {
        for (var i = 0; i < n; i++) {
            let offset = (vec2<f32>(f32(i), f32(j)) + 0.5) / f32(n);
            sum += scene((floor(position.xy) + offset) / params.size).xyz;
        }
    }
    return vec4<f32>(sum / f32(n * n), 1.0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    size: [f32; 2],
    jitter: [f32; 2],
    disk: [f32; 2],
    velocity: [f32; 2],
    motion_sign: f32,
    samples: f32,
    aspect: f32,
    _pad: f32,
}

const OUTPUT: [u32; 2] = [1920, 1080];
const FRAMES: u32 = 32;
/// Disk speed in uv per frame: about 15 × 4 output pixels, fast enough that motion vectors
/// with the wrong sign cost DLSS visibly.
const VELOCITY: [f32; 2] = [0.008, 0.004];
const DISK_START: [f32; 2] = [0.32, 0.4];

fn disk_at(frame: u32) -> [f32; 2] {
    [
        DISK_START[0] + VELOCITY[0] * frame as f32,
        DISK_START[1] + VELOCITY[1] * frame as f32,
    ]
}

fn halton(mut index: u32, base: u32) -> f32 {
    let mut fraction = 1.0;
    let mut result = 0.0;
    while index > 0 {
        fraction /= base as f32;
        result += fraction * (index % base) as f32;
        index /= base;
    }
    result
}

/// How a run bends the conventions, to check they are the right ones.
#[derive(Clone, Copy, Debug)]
struct Variant {
    /// Multiplies the jitter handed to the upscaler (not the one drawn with).
    jitter_sign: [f32; 2],
    /// Multiplies the motion written.
    motion_sign: f32,
}

const AS_DOCUMENTED: Variant = Variant {
    jitter_sign: [1.0, 1.0],
    motion_sign: 1.0,
};

struct Scene {
    layout: wgpu::BindGroupLayout,
    frame: wgpu::RenderPipeline,
    truth: wgpu::RenderPipeline,
}

struct Targets {
    colour: wgpu::Texture,
    depth: wgpu::Texture,
    motion: wgpu::Texture,
}

fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("dlss test"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

impl Scene {
    fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("dlss test scene"),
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
            label: Some("dlss test scene"),
            source: wgpu::ShaderSource::Wgsl(SCENE.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("dlss test scene"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str, targets: &[Option<wgpu::ColorTargetState>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("dlss test scene"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_full"),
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
        let target = |format| Some(wgpu::ColorTargetState::from(format));
        let frame = pipeline(
            "fs_scene",
            &[
                target(wgpu::TextureFormat::Rgba16Float),
                target(wgpu::TextureFormat::R32Float),
                target(wgpu::TextureFormat::Rg16Float),
            ],
        );
        let truth = pipeline("fs_truth", &[target(wgpu::TextureFormat::Rgba16Float)]);
        Self {
            layout,
            frame,
            truth,
        }
    }

    fn bind(&self, device: &wgpu::Device, params: &Params) -> wgpu::BindGroup {
        use wgpu::util::DeviceExt as _;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("dlss test scene"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("dlss test scene"),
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
        bind_group: &wgpu::BindGroup,
        targets: &[&wgpu::Texture],
    ) {
        let views: Vec<wgpu::TextureView> = targets
            .iter()
            .map(|texture| texture.create_view(&Default::default()))
            .collect();
        let attachments: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = views
            .iter()
            .map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dlss test scene"),
            color_attachments: &attachments,
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn read_rgba16f(gpu: &Gpu, texture: &wgpu::Texture) -> Vec<[f32; 3]> {
    let size = texture.size();
    let bytes_per_row = (size.width * 8).next_multiple_of(256);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("dlss test readback"),
        size: u64::from(bytes_per_row * size.height),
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
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: None,
            },
        },
        size,
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let data = buffer.get_mapped_range(..).unwrap();
    let mut pixels = Vec::with_capacity((size.width * size.height) as usize);
    for row in 0..size.height {
        let start = (row * bytes_per_row) as usize;
        let halves: &[u16] = bytemuck::cast_slice(&data[start..start + size.width as usize * 8]);
        for texel in halves.as_chunks::<4>().0 {
            pixels.push([half(texel[0]), half(texel[1]), half(texel[2])]);
        }
    }
    pixels
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 if mantissa == 0.0 => f32::INFINITY,
        31 => f32::NAN,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// Tonemapped luminance, so SSIM sees the image as it would be shown.
fn luma(pixels: &[[f32; 3]]) -> Vec<f32> {
    pixels
        .iter()
        .map(|[r, g, b]| {
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            y / (1.0 + y)
        })
        .collect()
}

/// Mean SSIM over 8×8 windows (stride 4) inside `rect` (x0, y0, x1, y1).
fn ssim(a: &[f32], b: &[f32], width: usize, rect: [usize; 4]) -> f32 {
    const C1: f32 = 0.01 * 0.01;
    const C2: f32 = 0.03 * 0.03;
    let [x0, y0, x1, y1] = rect;
    let (mut total, mut count) = (0.0f64, 0usize);
    for wy in (y0..y1.saturating_sub(8)).step_by(4) {
        for wx in (x0..x1.saturating_sub(8)).step_by(4) {
            let (mut ma, mut mb) = (0.0f32, 0.0f32);
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    ma += a[y * width + x];
                    mb += b[y * width + x];
                }
            }
            ma /= 64.0;
            mb /= 64.0;
            let (mut va, mut vb, mut cov) = (0.0f32, 0.0f32, 0.0f32);
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    let da = a[y * width + x] - ma;
                    let db = b[y * width + x] - mb;
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            va /= 63.0;
            vb /= 63.0;
            cov /= 63.0;
            let s = ((2.0 * ma * mb + C1) * (2.0 * cov + C2))
                / ((ma * ma + mb * mb + C1) * (va + vb + C2));
            total += f64::from(s);
            count += 1;
        }
    }
    (total / count.max(1) as f64) as f32
}

struct Scores {
    whole: f32,
    disk: f32,
}

fn score(image: &[f32], truth: &[f32]) -> Scores {
    let [w, h] = OUTPUT.map(|v| v as usize);
    let disk = disk_at(FRAMES - 1);
    let (cx, cy) = (disk[0] * w as f32, disk[1] * h as f32);
    let radius = 0.2 * h as f32;
    let rect = [
        (cx - radius).max(0.0) as usize,
        (cy - radius).max(0.0) as usize,
        ((cx + radius) as usize).min(w),
        ((cy + radius) as usize).min(h),
    ];
    Scores {
        whole: ssim(image, truth, w, [0, 0, w, h]),
        disk: ssim(image, truth, w, rect),
    }
}

/// Draws the jittered frames `frames` at `render`, upscales each with `upscaler`, and returns
/// the last output's linear colour.
fn run(
    gpu: &Gpu,
    scene: &Scene,
    upscaler: &mut dyn Upscaler,
    render: [u32; 2],
    variant: Variant,
    frames: std::ops::Range<u32>,
) -> Vec<[f32; 3]> {
    run_with(gpu, scene, upscaler, render, variant, frames, false).0
}

/// [`run`], recording each frame with [`Upscaler::record_into`] into a [`CommandSequence`]
/// submitted once when `into` is set; also how many command buffers were spliced in, in all.
fn run_with(
    gpu: &Gpu,
    scene: &Scene,
    upscaler: &mut dyn Upscaler,
    render: [u32; 2],
    variant: Variant,
    frames: std::ops::Range<u32>,
    into: bool,
) -> (Vec<[f32; 3]>, usize) {
    let mut spliced = 0;
    let device = &gpu.device;
    let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let targets = Targets {
        colour: texture(device, render, wgpu::TextureFormat::Rgba16Float, attachment),
        depth: texture(device, render, wgpu::TextureFormat::R32Float, attachment),
        motion: texture(device, render, wgpu::TextureFormat::Rg16Float, attachment),
    };
    let output = texture(
        device,
        OUTPUT,
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
    );
    let phases = jitter_phases(render[0], OUTPUT[0]);
    let first = frames.start;
    for frame in frames {
        let phase = frame % phases + 1;
        let jitter = [halton(phase, 2) - 0.5, halton(phase, 3) - 0.5];
        let params = Params {
            size: render.map(|v| v as f32),
            jitter,
            disk: disk_at(frame),
            velocity: VELOCITY,
            motion_sign: variant.motion_sign,
            samples: 1.0,
            aspect: OUTPUT[0] as f32 / OUTPUT[1] as f32,
            _pad: 0.0,
        };
        let bind_group = scene.bind(device, &params);
        let mut encoder = device.create_command_encoder(&Default::default());
        scene.draw(
            &mut encoder,
            &scene.frame,
            &bind_group,
            &[&targets.colour, &targets.depth, &targets.motion],
        );
        let inputs = UpscaleInputs {
            colour: &targets.colour,
            depth: &targets.depth,
            motion: &targets.motion,
            reactive: None,
            transparency: None,
            output: &output,
            render_size: render,
            output_size: OUTPUT,
            jitter: [
                jitter[0] * variant.jitter_sign[0],
                jitter[1] * variant.jitter_sign[1],
            ],
            jitter_phases: phases,
            reset: frame == first,
            sharpness: 0.0,
            delta_seconds: 1.0 / 60.0,
            near: 0.1,
            far: 100.0,
            vertical_fov: 1.0,
            exposure: 1.0,
        };
        if into {
            // The scene's commands go first, as a frame's do, then the upscale in a sequence.
            gpu.queue.submit([encoder.finish()]);
            let mut sequence = CommandSequence::new(device, "dlss test frame");
            upscaler
                .record_into(device, &gpu.queue, &mut sequence, &inputs)
                .unwrap_or_else(|error| {
                    panic!("{} failed on frame {frame}: {error}", upscaler.name())
                });
            spliced += sequence.spliced();
            gpu.queue.submit(sequence.finish());
        } else {
            upscaler
                .record(device, &gpu.queue, &mut encoder, &inputs)
                .unwrap_or_else(|error| {
                    panic!("{} failed on frame {frame}: {error}", upscaler.name())
                });
            gpu.queue.submit([encoder.finish()]);
        }
    }
    (read_rgba16f(gpu, &output), spliced)
}

fn truth(gpu: &Gpu, scene: &Scene) -> Vec<[f32; 3]> {
    let target = texture(
        &gpu.device,
        OUTPUT,
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let params = Params {
        size: OUTPUT.map(|v| v as f32),
        jitter: [0.0; 2],
        disk: disk_at(FRAMES - 1),
        velocity: VELOCITY,
        motion_sign: 1.0,
        samples: 4.0,
        aspect: OUTPUT[0] as f32 / OUTPUT[1] as f32,
        _pad: 0.0,
    };
    let bind_group = scene.bind(&gpu.device, &params);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    scene.draw(&mut encoder, &scene.truth, &bind_group, &[&target]);
    gpu.queue.submit([encoder.finish()]);
    read_rgba16f(gpu, &target)
}

/// DLSS at `render` → 1080p against bilinear, on `gpu`.
fn compare(gpu: &Gpu, quality: Quality, render: [u32; 2]) {
    let scene = Scene::new(&gpu.device);
    let truth = luma(&truth(gpu, &scene));

    let mut dlss = Dlss::new(&gpu.device, &gpu.queue).unwrap_or_else(|error| {
        panic!(
            "DLSS on {} ({:?}): {error}",
            gpu.info.name, gpu.info.backend
        )
    });
    assert_eq!(
        dlss.backend(),
        gpu.info.backend,
        "NGX runs on the device's own API"
    );
    dlss.set_quality(quality);
    if quality != Quality::Native {
        let optimal = dlss.optimal_render_size(OUTPUT, quality);
        eprintln!(
            "NGX's optimal render size for {} at {OUTPUT:?}: {optimal:?}",
            quality.label()
        );
    }
    let colour = run(gpu, &scene, &mut dlss, render, AS_DOCUMENTED, 0..FRAMES);
    assert!(
        colour.iter().flatten().all(|v| v.is_finite()),
        "DLSS wrote non-finite values"
    );
    let dlss_luma = luma(&colour);
    let mean = dlss_luma.iter().sum::<f32>() / dlss_luma.len() as f32;
    assert!(
        mean > 0.05,
        "DLSS output is black (mean tonemapped luma {mean})"
    );

    let mut bilinear = Bilinear::new(&gpu.device);
    let bilinear_luma = luma(&run(
        gpu,
        &scene,
        &mut bilinear,
        render,
        AS_DOCUMENTED,
        FRAMES - 1..FRAMES,
    ));

    let ours = score(&dlss_luma, &truth);
    let reference = score(&bilinear_luma, &truth);
    eprintln!(
        "{:?} {} {render:?} -> {OUTPUT:?}: SSIM DLSS {:.4} (disk {:.4}), bilinear {:.4} (disk {:.4})",
        gpu.info.backend,
        quality.label(),
        ours.whole,
        ours.disk,
        reference.whole,
        reference.disk
    );
    assert!(
        ours.whole > reference.whole,
        "DLSS ({:.4}) should be closer to the supersampled truth than bilinear ({:.4})",
        ours.whole,
        reference.whole
    );

    // The conventions: handing DLSS the jitter with either axis flipped, or the motion reversed,
    // must do worse than the conversion `dlss.rs` documents. The jitter is judged on the whole
    // image (it is what makes the static checkerboard converge), the motion on the moving disk.
    let mut variants = vec![
        ("jitter y flipped", [1.0, -1.0], 1.0, false),
        ("jitter x flipped", [-1.0, 1.0], 1.0, false),
        ("motion reversed", [1.0, 1.0], -1.0, true),
    ];
    if std::env::var("ACKEE_DLSS_SIGN_SWEEP").is_ok_and(|v| v == "1") {
        variants.push(("jitter both flipped", [-1.0, -1.0], 1.0, false));
        variants.push(("no motion", [1.0, 1.0], 0.0, true));
    }
    for (name, jitter_sign, motion_sign, on_disk) in variants {
        let variant = Variant {
            jitter_sign,
            motion_sign,
        };
        let mut dlss = Dlss::new(&gpu.device, &gpu.queue).unwrap();
        dlss.set_quality(quality);
        let colour = run(gpu, &scene, &mut dlss, render, variant, 0..FRAMES);
        let scores = score(&luma(&colour), &truth);
        eprintln!(
            "  {name}: SSIM {:.4} (disk {:.4}) against {:.4} (disk {:.4})",
            scores.whole, scores.disk, ours.whole, ours.disk
        );
        let (theirs, documented) = if on_disk {
            (scores.disk, ours.disk)
        } else {
            (scores.whole, ours.whole)
        };
        assert!(
            documented > theirs,
            "with the {name}, DLSS scored {theirs:.4} against {documented:.4} as documented: the \
             documented convention should be the better one"
        );
    }
}

/// One `Dlss` through every mode NGX offers at 1080p, at each mode's optimal render size, and
/// back: the feature is recreated at each change and every output is finite.
fn every_mode(gpu: &Gpu) {
    let scene = Scene::new(&gpu.device);
    let mut dlss = Dlss::new(&gpu.device, &gpu.queue).unwrap();
    for quality in Quality::ALL.into_iter().chain([Quality::Quality]) {
        let Some(render) = dlss.optimal_render_size(OUTPUT, quality) else {
            eprintln!("NGX does not offer {} at {OUTPUT:?}", quality.label());
            continue;
        };
        dlss.set_quality(quality);
        let colour = run(gpu, &scene, &mut dlss, render, AS_DOCUMENTED, 0..4);
        assert!(
            colour.iter().flatten().all(|v| v.is_finite()),
            "{} at {render:?} wrote non-finite values",
            quality.label()
        );
        eprintln!("{} at {render:?}: ok", quality.label());
    }
}

#[test]
fn dlss_and_dlaa_beat_bilinear_on_d3d12() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = d3d12_gpu() else { return };
    eprintln!("D3D12 on {}", gpu.info.name);
    compare(&gpu, Quality::Quality, [1280, 720]);
    compare(&gpu, Quality::Native, OUTPUT);
    every_mode(&gpu);
}

/// A device wgpu made on its own lacks NGX's extensions, and DLSS says so.
fn a_plain_vulkan_device_says_what_it_lacks() {
    let plain = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = nvidia_adapter(&plain, wgpu::Backends::VULKAN).expect("the same adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor())).unwrap();
    match Dlss::new(&device, &queue) {
        Err(UpscaleError::Unavailable(why)) => {
            eprintln!("a plain Vulkan device: {why}");
            assert!(why.contains("request_vulkan_device"), "{why}");
        }
        Err(other) => panic!("a plain Vulkan device should be Unavailable, got {other:?}"),
        Ok(_) => eprintln!("wgpu already enables every extension NGX asks for"),
    }
    drop((device, queue));
}

#[test]
fn dlss_and_dlaa_beat_bilinear_on_vulkan() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = vulkan_gpu() else { return };
    eprintln!("Vulkan on {}", gpu.info.name);

    if !on_streamline() {
        a_plain_vulkan_device_says_what_it_lacks();
    }

    compare(&gpu, Quality::Quality, [1280, 720]);
    compare(&gpu, Quality::Native, OUTPUT);
    every_mode(&gpu);
}

/// 28e: the spliced path (NGX's evaluation recorded into an encoder of its own and put between
/// the frame's command buffers) against the older one that submits the frame first and NGX's
/// work after it (`ACKEE_DLSS_SPLICE=off`): the same output byte for byte, at Quality and as
/// DLAA, and the spliced one splices once a frame and submits nothing early. Two runs of the
/// same path are compared first, so a difference is the path's and not DLSS's own.
#[cfg_attr(
    not(windows),
    expect(
        clippy::drop_non_drop,
        reason = "off Windows DLSS is a stub with nothing to release; on Windows the drop ends its session"
    )
)]
fn splicing_matches_submitting(gpu: &Gpu) {
    let scene = Scene::new(&gpu.device);
    for (quality, render) in [(Quality::Quality, [1280, 720]), (Quality::Native, OUTPUT)] {
        let make = |splice: bool| {
            dlss::set_splicing(Some(splice));
            let made = Dlss::new(&gpu.device, &gpu.queue);
            dlss::set_splicing(None);
            let mut dlss = made.expect("DLSS on this device");
            dlss.set_quality(quality);
            dlss
        };
        let frames = 0..12;
        let mut submitting = make(false);
        // Streamline has only the one way of recording; what submits there is a caller with
        // only an encoder to give (`Upscaler::record`).
        assert_eq!(
            submitting.submits(),
            !on_streamline(),
            "ACKEE_DLSS_SPLICE=off submits"
        );
        let (before, _) = run_with(
            gpu,
            &scene,
            &mut submitting,
            render,
            AS_DOCUMENTED,
            frames.clone(),
            !on_streamline(),
        );
        drop(submitting);
        let mut again = make(false);
        let (again_pixels, _) = run_with(
            gpu,
            &scene,
            &mut again,
            render,
            AS_DOCUMENTED,
            frames.clone(),
            false,
        );
        drop(again);
        let deterministic = before == again_pixels;
        eprintln!(
            "{} at {render:?}: two submitting runs are {}",
            quality.label(),
            if deterministic {
                "byte-identical"
            } else {
                "NOT byte-identical"
            }
        );

        let mut spliced = make(true);
        if spliced.submits() {
            // Only D3D12 with an interface-5 or older shim lands here.
            eprintln!(
                "{:?}: this ackee_ngx.dll records no D3D12 evaluation into a list; the spliced path is the submitting one",
                gpu.info.backend
            );
            assert_ne!(gpu.info.backend, wgpu::Backend::Vulkan);
            return;
        }
        let frame_count = frames.len();
        let (after, splices) = run_with(
            gpu,
            &scene,
            &mut spliced,
            render,
            AS_DOCUMENTED,
            frames,
            true,
        );
        assert_eq!(
            splices, frame_count,
            "one splice a frame, no early submission"
        );
        assert!(after.iter().flatten().all(|v| v.is_finite()));
        let same = after == before;
        let differing = after.iter().zip(&before).filter(|(a, b)| a != b).count();
        eprintln!(
            "{} at {render:?}: spliced against submitting: {differing} of {} pixels differ",
            quality.label(),
            after.len()
        );
        if deterministic {
            assert!(
                same,
                "the spliced path draws what the submitting path draws"
            );
        }
    }
}

#[test]
fn spliced_dlss_draws_what_submitting_dlss_draws_on_d3d12() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = d3d12_gpu() else { return };
    splicing_matches_submitting(&gpu);
}

#[test]
fn spliced_dlss_draws_what_submitting_dlss_draws_on_vulkan() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = vulkan_gpu() else { return };
    splicing_matches_submitting(&gpu);
}

/// A game names its own NGX project id: a GUID-like one is taken (in any case), anything else
/// is refused and changes nothing, and NGX initialises with the game's id on a new device.
#[test]
#[cfg_attr(
    not(windows),
    expect(
        clippy::drop_non_drop,
        reason = "off Windows DLSS is a stub with nothing to release; on Windows the drop ends its session"
    )
)]
fn a_game_names_its_own_project_id() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for bad in [
        "",
        "not-a-guid",
        "a0f57b54-1daf-4934-90ae-c4035c19df0",
        "a0f57b54x1daf-4934-90ae-c4035c19df04",
    ] {
        assert!(dlss::set_project_id(bad).is_err(), "`{bad}` was taken");
    }
    dlss::set_project_id("A0F57B54-1DAF-4934-90AE-C4035C19DF04").unwrap();
    assert_eq!(
        dlss::project_id().as_deref(),
        Some("a0f57b54-1daf-4934-90ae-c4035c19df04")
    );
    assert!(dlss::set_project_id("nope").is_err());
    assert_eq!(
        dlss::project_id().as_deref(),
        Some("a0f57b54-1daf-4934-90ae-c4035c19df04"),
        "a refused id leaves the last one"
    );

    let Some(gpu) = d3d12_gpu() else { return };
    let dlss = Dlss::new(&gpu.device, &gpu.queue).expect("DLSS under the game's project id");
    drop(dlss);
    eprintln!(
        "NGX initialised on {} with the game's project id",
        gpu.info.name
    );
}

// ---------------------------------------------------------------------------------------------
// The model: Transformer or CNN.

/// Every model in every mode NGX offers at 1080p. Each creation carries its mode's preset
/// (`active_preset`), which only shows in what NGX then allocates: the Transformer model asks
/// for NGX's own default presets, so it allocates exactly what Auto does, and a CNN preset NGX
/// took allocates about two thirds of that -- in the mode's own hint, or it would have fallen
/// back to the default and matched. A CNN request NGX did not take is reported as the
/// Transformer model, with the Transformer's allocation.
fn models_in_every_mode(gpu: &Gpu) {
    use dlss::DlssModel;
    let scene = Scene::new(&gpu.device);
    let mut dlss = Dlss::new(&gpu.device, &gpu.queue).unwrap();
    for quality in Quality::ALL {
        let Some(render) = dlss.optimal_render_size(OUTPUT, quality) else {
            eprintln!("NGX does not offer {} at {OUTPUT:?}", quality.label());
            continue;
        };
        dlss.set_quality(quality);
        let mut bytes = [0u64; 3];
        let mut active = [DlssModel::Auto; 3];
        for model in DlssModel::ALL {
            dlss.set_model(model);
            let colour = run(gpu, &scene, &mut dlss, render, AS_DOCUMENTED, 0..2);
            assert!(
                colour.iter().flatten().all(|v| v.is_finite()),
                "{} with the {model:?} model wrote non-finite values",
                quality.label()
            );
            assert_eq!(
                dlss.active_preset(),
                Some(model.super_resolution_preset(quality)),
                "the feature carries the model's preset for {}",
                quality.label()
            );
            let Some(allocated) = dlss.vram_bytes() else {
                eprintln!("NGX reports no DLSS memory here: the presets cannot be told apart");
                return;
            };
            let index = model.index() as usize;
            bytes[index] = allocated;
            active[index] = dlss.active_model().expect("a feature after a frame");
            eprintln!(
                "{:?} {} at {render:?}, {model:?} (preset {}): runs {:?}, {:.1} MB",
                gpu.info.backend,
                quality.label(),
                dlss::model::preset::letter(model.super_resolution_preset(quality))
                    .map_or_else(|| "default".to_owned(), String::from),
                active[index],
                allocated as f64 / 1e6
            );
        }
        let [auto, transformer, cnn] = bytes;
        assert_eq!(
            active[0],
            DlssModel::Transformer,
            "Auto reads as Transformer"
        );
        assert_eq!(active[1], DlssModel::Transformer);
        assert_eq!(
            auto,
            transformer,
            "{}: the Transformer model's preset should be NGX's default, and allocate as much",
            quality.label()
        );
        match active[2] {
            DlssModel::Cnn => assert!(
                cnn * 10 < transformer * 9,
                "{}: a CNN feature allocated {cnn} bytes against the Transformer's {transformer}",
                quality.label()
            ),
            DlssModel::Transformer => {
                // Whether NGX takes CNN is the driver's setting (the NVIDIA app's DLSS model
                // override replaces every preset, and nothing says so but NGX's log), so only a
                // machine that declares it has no override holds NGX to it.
                assert!(
                    std::env::var_os("ACKEE_DLSS_EXPECT_CNN").is_none(),
                    "NGX did not take the CNN preset in {}, and ACKEE_DLSS_EXPECT_CNN says this \
                     machine's driver overrides no DLSS model",
                    quality.label()
                );
                assert_eq!(
                    cnn, transformer,
                    "an untaken preset falls back to the default"
                );
            }
            DlssModel::Auto => unreachable!("the model in use is never Auto"),
        }
    }
}

/// Switching the model while frames are drawn: each switch recreates the feature in the next
/// frame (one frame, its history reset), the model in use follows, and every model's output is
/// closer to the supersampled truth than a bilinear stretch.
fn models_switch_while_drawing(gpu: &Gpu) {
    use dlss::DlssModel;
    let scene = Scene::new(&gpu.device);
    let truth = luma(&truth(gpu, &scene));
    let render = [1280, 720];
    let mut bilinear = Bilinear::new(&gpu.device);
    let reference = score(
        &luma(&run(
            gpu,
            &scene,
            &mut bilinear,
            render,
            AS_DOCUMENTED,
            FRAMES - 1..FRAMES,
        )),
        &truth,
    );
    let mut dlss = Dlss::new(&gpu.device, &gpu.queue).unwrap();
    dlss.set_quality(Quality::Quality);
    assert_eq!(
        dlss.model(),
        DlssModel::Auto,
        "NGX's default until one is chosen"
    );
    assert_eq!(dlss.active_model(), None, "no feature before a frame");
    for model in [
        DlssModel::Transformer,
        DlssModel::Cnn,
        DlssModel::Transformer,
        DlssModel::Cnn,
        DlssModel::Auto,
    ] {
        dlss.set_model(model);
        let started = std::time::Instant::now();
        run(gpu, &scene, &mut dlss, render, AS_DOCUMENTED, 0..1);
        let switched = started.elapsed();
        let started = std::time::Instant::now();
        run(gpu, &scene, &mut dlss, render, AS_DOCUMENTED, 0..1);
        let steady = started.elapsed();
        let colour = run(gpu, &scene, &mut dlss, render, AS_DOCUMENTED, 0..FRAMES);
        let ours = score(&luma(&colour), &truth);
        let active = dlss.active_model().expect("a feature after a frame");
        eprintln!(
            "{:?} switched to {model:?}, runs {active:?}: the switching frame took {:.1} ms \
             against {:.1} ms (both with a readback), SSIM {:.4} against bilinear {:.4}",
            gpu.info.backend,
            switched.as_secs_f64() * 1e3,
            steady.as_secs_f64() * 1e3,
            ours.whole,
            reference.whole
        );
        match model {
            // The driver's call, as in `models_in_every_mode`.
            DlssModel::Cnn => assert!(
                active == DlssModel::Cnn || std::env::var_os("ACKEE_DLSS_EXPECT_CNN").is_none(),
                "NGX did not take the CNN preset, and ACKEE_DLSS_EXPECT_CNN says this machine's \
                 driver overrides no DLSS model"
            ),
            _ => assert_eq!(active, DlssModel::Transformer),
        }
        assert!(
            ours.whole > reference.whole,
            "the {model:?} model ({:.4}) should beat bilinear ({:.4})",
            ours.whole,
            reference.whole
        );
    }
}

#[test]
fn dlss_models_on_d3d12() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = d3d12_gpu() else { return };
    models_in_every_mode(&gpu);
    models_switch_while_drawing(&gpu);
}

#[test]
fn dlss_models_on_vulkan() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = vulkan_gpu() else { return };
    models_in_every_mode(&gpu);
    models_switch_while_drawing(&gpu);
}

/// Streamline serves one device at a time: after it has shut down with one, it starts again for
/// another, on either API, and DLSS draws the same frames there.
#[test]
fn streamline_starts_again_after_it_shut_down() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if !on_streamline() {
        return;
    }
    let mut first: Option<Vec<[f32; 3]>> = None;
    for turn in 0..4 {
        let gpu = if turn % 2 == 0 {
            vulkan_gpu()
        } else {
            d3d12_gpu()
        };
        let Some(gpu) = gpu else { return };
        let scene = Scene::new(&gpu.device);
        let mut dlss = Dlss::new(&gpu.device, &gpu.queue).unwrap();
        assert_eq!(dlss.runtime(), "streamline");
        let pixels = run(&gpu, &scene, &mut dlss, [1280, 720], AS_DOCUMENTED, 0..8);
        if turn % 2 == 0 {
            let same = first.get_or_insert_with(|| pixels.clone()) == &pixels;
            assert!(same, "the frames differ after a restart");
        }
        eprintln!("start {}: DLSS on {:?}", turn + 1, gpu.info.backend);
    }
}

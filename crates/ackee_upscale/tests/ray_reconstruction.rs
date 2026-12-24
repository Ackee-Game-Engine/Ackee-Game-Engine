//! DLSS Ray Reconstruction through `ackee_ngx` (Phase 22, milestone 22f).
//!
//! - Without the shim, on the wrong GPU, or on a Vulkan device made without NGX's extensions,
//!   Ray Reconstruction says it is unavailable and why (always runs).
//! - With the shim built against the DLSS SDK and `nvngx_dlss.dll` and `nvngx_dlssd.dll` beside
//!   it, on an NVIDIA RTX GPU: a synthetic scene drawn by a compute shader -- a rough metal plate,
//!   a two-paint checkerboard and a copper dome, lit by a clean diffuse term plus a "ray-traced"
//!   specular term multiplied by per-pixel, per-frame exponential noise of mean 1 -- with exact
//!   guides, over 32 jittered frames. Ray Reconstruction's output must be finite, much less
//!   noisy than its input over the flat plate (spatially and from frame to frame), and closer
//!   to the noise-free supersampled truth than DLSS Super Resolution fed the same noisy colour
//!   (SSIM). Ray Reconstruction at 1:1 (DLAA) must beat the noisy input itself. Both guide
//!   layouts run on both backends: D3D12 first, then Vulkan with the instance and device made
//!   through `ackee_upscale::dlss`.
//!
//! The GPU tests skip (pass with a message) when the machine cannot run Ray Reconstruction,
//! unless `ACKEE_REQUIRE_DLSS=1`. When `DLSS_SDK` is set and NVIDIA's feature DLLs are missing
//! beside the shim, they are copied there from the SDK's `lib/Windows_x86_64/rel` (inside
//! `target/`, never the repository).

use std::sync::Mutex;

use ackee_upscale::dlss::{
    self, Dlss, DlssRayReconstruction, NormalRoughness, RayReconstructionGuides,
    RayReconstructionMatrices, SPECULAR_ALBEDO_WGSL,
};
use ackee_upscale::{Quality, UpscaleError, UpscaleInputs, Upscaler, jitter_phases};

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
fn ray_reconstruction_says_why_it_is_unavailable() {
    match DlssRayReconstruction::available(&fake_adapter(0x1002, wgpu::Backend::Dx12)) {
        Err(UpscaleError::Unavailable(why)) => assert!(why.contains("NVIDIA"), "{why}"),
        other => panic!("an AMD adapter should be unavailable, got {other:?}"),
    }
    match DlssRayReconstruction::available(&fake_adapter(dlss::NVIDIA_VENDOR, wgpu::Backend::Gl)) {
        Err(UpscaleError::Unavailable(why)) => assert!(why.contains("D3D12"), "{why}"),
        other => panic!("a GL adapter should be unavailable, got {other:?}"),
    }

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
    let empty = std::env::temp_dir().join(format!("ackee-rr-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let result = DlssRayReconstruction::new_with_shim_dir(&device, &queue, &empty);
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
        Ok(_) => panic!("Ray Reconstruction loaded a shim from an empty directory"),
    }
}

// ---------------------------------------------------------------------------------------------
// Devices.

struct Gpu {
    /// Streamline stops before the device goes.
    #[cfg(windows)]
    _streamline: Option<dlss::streamline::Session>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
}

/// Makes sure the shim loads and NVIDIA's feature DLLs are beside it, copying them from
/// `DLSS_SDK`.
fn shim_ready() -> Result<(), String> {
    if !cfg!(windows) {
        return Err("DLSS is Windows-only".into());
    }
    let shim = dlss::library().map_err(|error| error.to_string())?;
    let dir = shim.parent().expect("the shim is in a directory");
    for name in ["nvngx_dlss.dll", "nvngx_dlssd.dll"] {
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

fn device_descriptor() -> wgpu::DeviceDescriptor<'static> {
    wgpu::DeviceDescriptor {
        label: Some("ray reconstruction test"),
        // The scene writes the colour, depth and every guide from one dispatch.
        required_limits: wgpu::Limits {
            max_storage_textures_per_shader_stage: 8,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Whether this run is of DLSS on Streamline (`tests/dlss.rs` says how).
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
        &[Feature::SuperResolution, Feature::RayReconstruction],
    ) {
        Ok(instance) => instance,
        Err(why) => return skip(why),
    };
    let Some(adapter) = nvidia_adapter(&instance, backends) else {
        return skip("no NVIDIA adapter through Streamline");
    };
    if let Err(why) = streamline::supported(&adapter, Feature::RayReconstruction) {
        return skip(why);
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor()))
        .expect("a device through Streamline");
    let session = streamline::adopt(&device);
    assert!(session.is_some(), "Streamline takes the device");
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
    if let Err(why) = DlssRayReconstruction::available(&adapter.get_info()) {
        return skip(why);
    }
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

/// Shared by the noisy frame and the truth: the surfaces, their guides and their shading.
const SCENE_COMMON: &str = r#"
struct Params {
    size: vec2<f32>,
    jitter: vec2<f32>,
    frame: u32,
    samples: u32,
    aspect: f32,
    noisy: f32,
}

@group(0) @binding(0) var<uniform> params: Params;

struct Surface {
    sky: bool,
    base: vec3<f32>,
    metallic: f32,
    roughness: f32,
    // World space, y up, facing the camera along +z.
    normal: vec3<f32>,
    depth: f32,
}

// The surface at a point in [0, 1]^2 (y down).
fn surface(uv: vec2<f32>) -> Surface {
    var s: Surface;
    s.sky = false;
    s.depth = 0.5;
    s.normal = vec3<f32>(0.0, 0.0, 1.0);
    if uv.y < 0.1 {
        s.sky = true;
        s.depth = 1.0;
        s.normal = vec3<f32>(0.0);
        s.base = vec3<f32>(0.0);
        s.metallic = 0.0;
        s.roughness = 0.0;
        return s;
    }
    if uv.x < 0.45 {
        // A rough metal plate: all specular, so all noise.
        s.base = vec3<f32>(0.92, 0.88, 0.82);
        s.metallic = 1.0;
        s.roughness = 0.35;
        return s;
    }
    let p = vec2<f32>(uv.x * params.aspect, uv.y);
    let c = cos(0.35);
    let r = sin(0.35);
    let q = vec2<f32>(c * p.x - r * p.y, r * p.x + c * p.y) * 14.0;
    let cell = (i32(floor(q.x)) + i32(floor(q.y))) & 1;
    s.base = select(vec3<f32>(0.12, 0.18, 0.35), vec3<f32>(0.75, 0.7, 0.6), cell == 1);
    s.metallic = 0.0;
    s.roughness = select(0.2, 0.6, cell == 1);
    // A copper dome.
    let d = (p - vec2<f32>(0.72 * params.aspect, 0.55)) / 0.16;
    let rr = dot(d, d);
    if rr < 1.0 {
        s.base = vec3<f32>(0.95, 0.64, 0.54);
        s.metallic = 1.0;
        s.roughness = 0.25;
        s.normal = normalize(vec3<f32>(d.x, -d.y, sqrt(1.0 - rr)));
        s.depth = 0.45;
    }
    return s;
}

fn environment(direction: vec3<f32>) -> vec3<f32> {
    let t = clamp(direction.y * 0.5 + 0.5, 0.0, 1.0);
    return mix(vec3<f32>(0.5, 0.42, 0.35), vec3<f32>(1.3, 1.5, 1.9), t);
}

struct Lit {
    diffuse: vec3<f32>,
    specular: vec3<f32>,
    diffuse_albedo: vec3<f32>,
    specular_albedo: vec3<f32>,
}

fn shade(s: Surface) -> Lit {
    var lit: Lit;
    if s.sky {
        lit.diffuse = vec3<f32>(0.55, 0.7, 1.0);
        lit.specular = vec3<f32>(0.0);
        lit.diffuse_albedo = vec3<f32>(0.5);
        lit.specular_albedo = vec3<f32>(0.0);
        return lit;
    }
    let f0 = mix(vec3<f32>(0.04), s.base, s.metallic);
    lit.diffuse_albedo = s.base * (1.0 - s.metallic);
    lit.specular_albedo = rr_specular_albedo(f0, s.roughness, s.normal.z);
    lit.diffuse = lit.diffuse_albedo * vec3<f32>(0.9, 0.95, 1.0) * (0.75 + 0.25 * s.normal.y);
    let reflected = reflect(vec3<f32>(0.0, 0.0, -1.0), s.normal);
    lit.specular = lit.specular_albedo * environment(reflected);
    return lit;
}
"#;

const SCENE_FRAME: &str = r#"
@group(0) @binding(1) var colour_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var depth_out: texture_storage_2d<r32float, write>;
@group(0) @binding(3) var diffuse_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(4) var specular_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(5) var octahedral_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(6) var world_normal_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var hit_out: texture_storage_2d<r32float, write>;

// The renderer's octahedral encoding (common/octahedral.wgsl).
fn octahedral_encode(direction: vec3<f32>) -> vec2<f32> {
    let n = direction / max(abs(direction.x) + abs(direction.y) + abs(direction.z), 1e-8);
    var folded = n.xy;
    if n.z < 0.0 {
        folded = (vec2<f32>(1.0) - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
    }
    return folded * 0.5 + vec2<f32>(0.5);
}

fn pcg3d(input: vec3<u32>) -> vec3<u32> {
    var v = input * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

@compute @workgroup_size(8, 8)
fn cs_frame(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(params.size);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    // The projection moved by `jitter` render pixels (+y up), so this pixel centre sees the
    // scene at centre - jitter (x) and centre + jitter (y, which is down in pixels).
    let at = vec2<f32>(id.xy) + 0.5 + vec2<f32>(-params.jitter.x, params.jitter.y);
    let s = surface(at / params.size);
    let lit = shade(s);
    // Exponential noise with mean 1, independent per pixel and per frame: a stand-in for one
    // ray-traced sample of the specular lobe.
    let h = pcg3d(vec3<u32>(id.xy, params.frame * 7919u + 17u));
    let u = (f32(h.x >> 8u) + 0.5) / 16777216.0;
    let noise = select(1.0, -log(u), params.noisy > 0.5);
    textureStore(colour_out, texel, vec4<f32>(lit.diffuse + lit.specular * noise, 1.0));
    textureStore(depth_out, texel, vec4<f32>(s.depth, 0.0, 0.0, 0.0));
    textureStore(diffuse_out, texel, vec4<f32>(lit.diffuse_albedo, 1.0));
    textureStore(specular_out, texel, vec4<f32>(lit.specular_albedo, 1.0));
    textureStore(octahedral_out, texel, vec4<f32>(octahedral_encode(s.normal), s.roughness, 0.0));
    textureStore(world_normal_out, texel, vec4<f32>(s.normal, s.roughness));
    // The environment is at infinity: every reflection ray misses.
    textureStore(hit_out, texel, vec4<f32>(65504.0, 0.0, 0.0, 0.0));
}
"#;

const SCENE_TRUTH: &str = r#"
@group(0) @binding(1) var truth_out: texture_storage_2d<rgba16float, write>;

// The noise-free image: the noise's mean (1), supersampled.
@compute @workgroup_size(8, 8)
fn cs_truth(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(params.size);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let n = params.samples;
    var sum = vec3<f32>(0.0);
    for (var j = 0u; j < n; j++) {
        for (var i = 0u; i < n; i++) {
            let offset = (vec2<f32>(f32(i), f32(j)) + 0.5) / f32(n);
            let lit = shade(surface((vec2<f32>(id.xy) + offset) / params.size));
            sum += lit.diffuse + lit.specular;
        }
    }
    textureStore(truth_out, vec2<i32>(id.xy), vec4<f32>(sum / f32(n * n), 1.0));
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    size: [f32; 2],
    jitter: [f32; 2],
    frame: u32,
    samples: u32,
    aspect: f32,
    noisy: f32,
}

const OUTPUT: [u32; 2] = [1920, 1080];
const FRAMES: u32 = 32;
/// The flat stretch of the metal plate the noise is measured over, in uv.
const FLAT: [f32; 4] = [0.08, 0.25, 0.38, 0.85];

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

fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ray reconstruction test"),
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

struct Scene {
    frame: wgpu::ComputePipeline,
    truth: wgpu::ComputePipeline,
}

/// The render-size targets the scene writes.
struct Targets {
    colour: wgpu::Texture,
    depth: wgpu::Texture,
    motion: wgpu::Texture,
    diffuse: wgpu::Texture,
    specular: wgpu::Texture,
    octahedral: wgpu::Texture,
    world_normal: wgpu::Texture,
    hit: wgpu::Texture,
}

impl Targets {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let written = wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC;
        use wgpu::TextureFormat as F;
        Self {
            colour: texture(device, size, F::Rgba16Float, written),
            depth: texture(device, size, F::R32Float, written),
            // A still camera and a still scene: zero motion, which a new texture holds.
            motion: texture(
                device,
                size,
                F::Rg16Float,
                wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            diffuse: texture(device, size, F::Rgba8Unorm, written),
            specular: texture(device, size, F::Rgba8Unorm, written),
            octahedral: texture(device, size, F::Rgba8Unorm, written),
            world_normal: texture(device, size, F::Rgba16Float, written),
            hit: texture(device, size, F::R32Float, written),
        }
    }
}

impl Scene {
    fn new(device: &wgpu::Device) -> Self {
        let pipeline = |body: &str, entry: &str| {
            let source = format!("{SPECULAR_ALBEDO_WGSL}\n{SCENE_COMMON}\n{body}");
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ray reconstruction test scene"),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("ray reconstruction test scene"),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            frame: pipeline(SCENE_FRAME, "cs_frame"),
            truth: pipeline(SCENE_TRUTH, "cs_truth"),
        }
    }

    fn dispatch(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        params: &Params,
        outputs: &[&wgpu::Texture],
    ) {
        use wgpu::util::DeviceExt as _;
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ray reconstruction test scene"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let views: Vec<wgpu::TextureView> = outputs
            .iter()
            .map(|texture| texture.create_view(&Default::default()))
            .collect();
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }];
        entries.extend(
            views
                .iter()
                .enumerate()
                .map(|(index, view)| wgpu::BindGroupEntry {
                    binding: index as u32 + 1,
                    resource: wgpu::BindingResource::TextureView(view),
                }),
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ray reconstruction test scene"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(
            (params.size[0] as u32).div_ceil(8),
            (params.size[1] as u32).div_ceil(8),
            1,
        );
    }
}

fn read_rgba16f(gpu: &Gpu, texture: &wgpu::Texture) -> Vec<[f32; 3]> {
    let size = texture.size();
    let bytes_per_row = (size.width * 8).next_multiple_of(256);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ray reconstruction test readback"),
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

/// An image read back, with its width.
struct Image {
    pixels: Vec<[f32; 3]>,
    width: usize,
}

impl Image {
    fn read(gpu: &Gpu, texture: &wgpu::Texture) -> Self {
        Self {
            pixels: read_rgba16f(gpu, texture),
            width: texture.width() as usize,
        }
    }

    fn height(&self) -> usize {
        self.pixels.len() / self.width
    }

    fn finite(&self) -> bool {
        self.pixels.iter().flatten().all(|v| v.is_finite())
    }

    /// Linear luminance.
    fn luma(&self) -> Vec<f32> {
        self.pixels
            .iter()
            .map(|[r, g, b]| 0.2126 * r + 0.7152 * g + 0.0722 * b)
            .collect()
    }

    /// Tonemapped luminance, so SSIM sees the image as it would be shown.
    fn display_luma(&self) -> Vec<f32> {
        self.luma().into_iter().map(|y| y / (1.0 + y)).collect()
    }

    /// The pixel rectangle of [`FLAT`].
    fn flat(&self) -> [usize; 4] {
        let (w, h) = (self.width as f32, self.height() as f32);
        [
            (FLAT[0] * w) as usize,
            (FLAT[1] * h) as usize,
            (FLAT[2] * w) as usize,
            (FLAT[3] * h) as usize,
        ]
    }

    /// The standard deviation of the linear luminance over [`FLAT`]: the spatial noise.
    fn spatial_noise(&self) -> f32 {
        let luma = self.luma();
        let [x0, y0, x1, y1] = self.flat();
        let values: Vec<f32> = (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .map(|(x, y)| luma[y * self.width + x])
            .collect();
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        (values.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / values.len() as f32).sqrt()
    }

    /// The mean linear luminance over [`FLAT`].
    fn flat_mean(&self) -> f32 {
        let luma = self.luma();
        let [x0, y0, x1, y1] = self.flat();
        let (mut sum, mut count) = (0.0f64, 0usize);
        for y in y0..y1 {
            for x in x0..x1 {
                sum += f64::from(luma[y * self.width + x]);
                count += 1;
            }
        }
        (sum / count as f64) as f32
    }

    /// The root-mean-square change of linear luminance over [`FLAT`] from `previous` to this
    /// frame: the temporal noise.
    fn temporal_noise(&self, previous: &Image) -> f32 {
        let (a, b) = (self.luma(), previous.luma());
        let [x0, y0, x1, y1] = self.flat();
        let (mut sum, mut count) = (0.0f64, 0usize);
        for y in y0..y1 {
            for x in x0..x1 {
                let d = f64::from(a[y * self.width + x] - b[y * self.width + x]);
                sum += d * d;
                count += 1;
            }
        }
        (sum / count as f64).sqrt() as f32
    }
}

/// Mean SSIM over 8×8 windows (stride 4) of two images of the same size.
fn ssim(a: &[f32], b: &[f32], width: usize) -> f32 {
    const C1: f32 = 0.01 * 0.01;
    const C2: f32 = 0.03 * 0.03;
    let height = a.len() / width;
    let (mut total, mut count) = (0.0f64, 0usize);
    for wy in (0..height.saturating_sub(8)).step_by(4) {
        for wx in (0..width.saturating_sub(8)).step_by(4) {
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

/// Which normal-and-roughness layout a run hands Ray Reconstruction.
#[derive(Clone, Copy, Debug)]
enum Layout {
    Octahedral,
    WorldSpace,
}

/// What reconstructs the frames.
enum Method<'a> {
    Rr(&'a mut DlssRayReconstruction, Layout),
    Sr(&'a mut Dlss),
}

/// The last two outputs of a run and the last two noisy inputs.
struct Run {
    output: Image,
    previous_output: Image,
    input: Image,
    previous_input: Image,
}

/// A still camera looking down -z at the scene: identity world-to-view and wgpu's
/// right-handed, zero-to-one perspective, column-major.
fn matrices() -> RayReconstructionMatrices {
    let (fov, aspect, near, far) = (1.0f32, OUTPUT[0] as f32 / OUTPUT[1] as f32, 0.1, 100.0);
    let f = 1.0 / (fov * 0.5).tan();
    let mut world_to_view = [0.0; 16];
    for i in 0..4 {
        world_to_view[i * 5] = 1.0;
    }
    let mut view_to_clip = [0.0; 16];
    view_to_clip[0] = f / aspect;
    view_to_clip[5] = f;
    view_to_clip[10] = far / (near - far);
    view_to_clip[11] = -1.0;
    view_to_clip[14] = near * far / (near - far);
    RayReconstructionMatrices {
        world_to_view,
        view_to_clip,
    }
}

/// Draws `FRAMES` noisy jittered frames at `render`, reconstructs each at [`OUTPUT`] and
/// returns the last two outputs and inputs.
fn run(gpu: &Gpu, scene: &Scene, mut method: Method<'_>, render: [u32; 2]) -> Run {
    let device = &gpu.device;
    let targets = Targets::new(device, render);
    let output = texture(
        device,
        OUTPUT,
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
    );
    // NVIDIA asks for at least 32 phases with Ray Reconstruction.
    let phases = jitter_phases(render[0], OUTPUT[0]).max(32);
    let mut previous = None;
    for frame in 0..FRAMES {
        let phase = frame % phases + 1;
        let jitter = [halton(phase, 2) - 0.5, halton(phase, 3) - 0.5];
        let params = Params {
            size: render.map(|v| v as f32),
            jitter,
            frame,
            samples: 1,
            aspect: OUTPUT[0] as f32 / OUTPUT[1] as f32,
            noisy: 1.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        scene.dispatch(
            device,
            &mut encoder,
            &scene.frame,
            &params,
            &[
                &targets.colour,
                &targets.depth,
                &targets.diffuse,
                &targets.specular,
                &targets.octahedral,
                &targets.world_normal,
                &targets.hit,
            ],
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
            jitter,
            jitter_phases: phases,
            reset: frame == 0,
            sharpness: 0.0,
            delta_seconds: 1.0 / 60.0,
            near: 0.1,
            far: 100.0,
            vertical_fov: 1.0,
            exposure: 1.0,
        };
        let result = match &mut method {
            Method::Rr(rr, layout) => {
                let guides = RayReconstructionGuides {
                    diffuse_albedo: &targets.diffuse,
                    specular_albedo: &targets.specular,
                    normal_roughness: match layout {
                        Layout::Octahedral => NormalRoughness::Octahedral(&targets.octahedral),
                        Layout::WorldSpace => NormalRoughness::WorldSpace(&targets.world_normal),
                    },
                    specular_hit_distance: Some(&targets.hit),
                    specular_motion: None,
                    matrices: Some(matrices()),
                };
                rr.record(device, &gpu.queue, &mut encoder, &inputs, &guides)
            }
            Method::Sr(dlss) => dlss.record(device, &gpu.queue, &mut encoder, &inputs),
        };
        result.unwrap_or_else(|error| panic!("frame {frame} failed: {error}"));
        gpu.queue.submit([encoder.finish()]);
        if frame == FRAMES - 2 {
            previous = Some((Image::read(gpu, &output), Image::read(gpu, &targets.colour)));
        }
    }
    let (previous_output, previous_input) = previous.expect("at least two frames");
    Run {
        output: Image::read(gpu, &output),
        previous_output,
        input: Image::read(gpu, &targets.colour),
        previous_input,
    }
}

fn truth(gpu: &Gpu, scene: &Scene) -> Image {
    let target = texture(
        &gpu.device,
        OUTPUT,
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
    );
    let params = Params {
        size: OUTPUT.map(|v| v as f32),
        jitter: [0.0; 2],
        frame: 0,
        samples: 4,
        aspect: OUTPUT[0] as f32 / OUTPUT[1] as f32,
        noisy: 0.0,
    };
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    scene.dispatch(&gpu.device, &mut encoder, &scene.truth, &params, &[&target]);
    gpu.queue.submit([encoder.finish()]);
    Image::read(gpu, &target)
}

/// The noise measures of a run: spatial and temporal, of its output and of its input.
struct Noise {
    output_spatial: f32,
    output_temporal: f32,
    input_spatial: f32,
    input_temporal: f32,
}

fn noise(run: &Run) -> Noise {
    Noise {
        output_spatial: run.output.spatial_noise(),
        output_temporal: run.output.temporal_noise(&run.previous_output),
        input_spatial: run.input.spatial_noise(),
        input_temporal: run.input.temporal_noise(&run.previous_input),
    }
}

/// Ray Reconstruction at `quality` against Super Resolution fed the same noisy colour, and
/// Ray Reconstruction at 1:1 against its own input, on `gpu`.
fn exercise(gpu: &Gpu, upscaled: Layout, native: Layout) {
    let scene = Scene::new(&gpu.device);
    let truth = truth(gpu, &scene);
    let truth_luma = truth.display_luma();
    let width = OUTPUT[0] as usize;

    let mut rr = DlssRayReconstruction::new(&gpu.device, &gpu.queue).unwrap_or_else(|error| {
        panic!(
            "Ray Reconstruction on {} ({:?}): {error}",
            gpu.info.name, gpu.info.backend
        )
    });
    assert_eq!(
        rr.backend(),
        gpu.info.backend,
        "NGX runs on the device's own API"
    );
    for quality in Quality::ALL {
        eprintln!(
            "Ray Reconstruction's render size for {} at {OUTPUT:?}: {:?}",
            quality.label(),
            rr.optimal_render_size(OUTPUT, quality)
        );
    }
    let render = rr
        .optimal_render_size(OUTPUT, Quality::Quality)
        .expect("Ray Reconstruction offers Quality at 1080p");
    rr.set_quality(Quality::Quality);
    let started = std::time::Instant::now();
    let reconstructed = run(gpu, &scene, Method::Rr(&mut rr, upscaled), render);
    eprintln!(
        "{FRAMES} Ray Reconstruction frames took {:?}",
        started.elapsed()
    );
    assert!(
        reconstructed.output.finite(),
        "Ray Reconstruction wrote non-finite values"
    );

    let mut dlss = Dlss::new(&gpu.device, &gpu.queue).expect("Super Resolution beside it");
    dlss.set_quality(Quality::Quality);
    let super_resolved = run(gpu, &scene, Method::Sr(&mut dlss), render);
    assert!(super_resolved.output.finite());

    let rr_noise = noise(&reconstructed);
    let sr_noise = noise(&super_resolved);
    let rr_ssim = ssim(&reconstructed.output.display_luma(), &truth_luma, width);
    let sr_ssim = ssim(&super_resolved.output.display_luma(), &truth_luma, width);
    eprintln!(
        "{:?} Quality {render:?} -> {OUTPUT:?} ({upscaled:?} normals):\n  \
         flat-plate noise, spatial: input {:.4}, Ray Reconstruction {:.4}, Super Resolution {:.4}\n  \
         flat-plate noise, frame to frame: input {:.4}, Ray Reconstruction {:.4}, Super Resolution {:.4}\n  \
         SSIM against the noise-free truth: Ray Reconstruction {rr_ssim:.4}, Super Resolution {sr_ssim:.4}",
        gpu.info.backend,
        rr_noise.input_spatial,
        rr_noise.output_spatial,
        sr_noise.output_spatial,
        rr_noise.input_temporal,
        rr_noise.output_temporal,
        sr_noise.output_temporal,
    );
    assert!(
        rr_noise.output_spatial < 0.25 * rr_noise.input_spatial,
        "Ray Reconstruction should remove most of the plate's spatial noise ({:.4} from {:.4})",
        rr_noise.output_spatial,
        rr_noise.input_spatial
    );
    assert!(
        rr_noise.output_temporal < 0.25 * rr_noise.input_temporal,
        "Ray Reconstruction should remove most of the plate's flicker ({:.4} from {:.4})",
        rr_noise.output_temporal,
        rr_noise.input_temporal
    );
    // The noise has mean 1, so a denoiser that keeps the energy lands on the truth's mean.
    let (rr_mean, truth_mean) = (reconstructed.output.flat_mean(), truth.flat_mean());
    eprintln!("  flat-plate mean: truth {truth_mean:.4}, Ray Reconstruction {rr_mean:.4}");
    assert!(
        (rr_mean - truth_mean).abs() < 0.05 * truth_mean,
        "Ray Reconstruction should keep the plate's brightness ({rr_mean:.4} against the truth's {truth_mean:.4})"
    );
    assert!(
        rr_ssim > sr_ssim,
        "Ray Reconstruction ({rr_ssim:.4}) should be closer to the truth than Super Resolution \
         fed the same noisy colour ({sr_ssim:.4})"
    );

    // DLAA: the same feature recreated at 1:1, where the noisy input itself is comparable.
    rr.set_quality(Quality::Native);
    assert_eq!(
        rr.optimal_render_size(OUTPUT, Quality::Native),
        Some(OUTPUT)
    );
    let dlaa = run(gpu, &scene, Method::Rr(&mut rr, native), OUTPUT);
    assert!(
        dlaa.output.finite(),
        "Ray Reconstruction at 1:1 wrote non-finite values"
    );
    let dlaa_noise = noise(&dlaa);
    let dlaa_ssim = ssim(&dlaa.output.display_luma(), &truth_luma, width);
    let input_ssim = ssim(&dlaa.input.display_luma(), &truth_luma, width);
    eprintln!(
        "{:?} DLAA {OUTPUT:?} ({native:?} normals): noise spatial {:.4} -> {:.4}, frame to frame \
         {:.4} -> {:.4}; SSIM input {input_ssim:.4}, Ray Reconstruction {dlaa_ssim:.4}",
        gpu.info.backend,
        dlaa_noise.input_spatial,
        dlaa_noise.output_spatial,
        dlaa_noise.input_temporal,
        dlaa_noise.output_temporal,
    );
    let dlaa_mean = dlaa.output.flat_mean();
    eprintln!(
        "  flat-plate mean: truth {:.4}, Ray Reconstruction {dlaa_mean:.4}",
        truth.flat_mean()
    );
    assert!((dlaa_mean - truth.flat_mean()).abs() < 0.05 * truth.flat_mean());
    assert!(dlaa_noise.output_spatial < 0.25 * dlaa_noise.input_spatial);
    assert!(dlaa_noise.output_temporal < 0.25 * dlaa_noise.input_temporal);
    assert!(
        dlaa_ssim > input_ssim,
        "Ray Reconstruction at 1:1 ({dlaa_ssim:.4}) should beat its noisy input ({input_ssim:.4})"
    );
}

#[test]
fn ray_reconstruction_denoises_on_d3d12() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = d3d12_gpu() else { return };
    eprintln!("D3D12 on {}", gpu.info.name);
    exercise(&gpu, Layout::Octahedral, Layout::WorldSpace);
}

/// A device wgpu made on its own lacks NGX's extensions, and Ray Reconstruction says so.
fn a_plain_vulkan_device_says_what_it_lacks() {
    let plain = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = nvidia_adapter(&plain, wgpu::Backends::VULKAN).expect("the same adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&device_descriptor())).unwrap();
    match DlssRayReconstruction::new(&device, &queue) {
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
fn ray_reconstruction_denoises_on_vulkan() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = vulkan_gpu() else { return };
    eprintln!("Vulkan on {}", gpu.info.name);

    if !on_streamline() {
        a_plain_vulkan_device_says_what_it_lacks();
    }
    exercise(&gpu, Layout::WorldSpace, Layout::Octahedral);
}

/// The guides are checked before NGX sees them, with reasons a renderer can act on.
#[test]
fn ray_reconstruction_rejects_bad_guides() {
    let _turn = GPU.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(gpu) = d3d12_gpu() else { return };
    let mut rr = DlssRayReconstruction::new(&gpu.device, &gpu.queue).unwrap();
    let render = [640, 360];
    let targets = Targets::new(&gpu.device, render);
    let output = texture(
        &gpu.device,
        OUTPUT,
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let srgb = texture(
        &gpu.device,
        render,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureUsages::TEXTURE_BINDING,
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
        jitter: [0.0; 2],
        jitter_phases: 32,
        reset: true,
        sharpness: 0.0,
        delta_seconds: 1.0 / 60.0,
        near: 0.1,
        far: 100.0,
        vertical_fov: 1.0,
        exposure: 1.0,
    };
    let good = RayReconstructionGuides {
        diffuse_albedo: &targets.diffuse,
        specular_albedo: &targets.specular,
        normal_roughness: NormalRoughness::Octahedral(&targets.octahedral),
        specular_hit_distance: None,
        specular_motion: None,
        matrices: None,
    };
    let cases = [
        (
            "hit distance without matrices",
            RayReconstructionGuides {
                specular_hit_distance: Some(&targets.hit),
                ..good
            },
            "matrices",
        ),
        (
            "an sRGB albedo",
            RayReconstructionGuides {
                diffuse_albedo: &srgb,
                ..good
            },
            "sRGB",
        ),
        (
            "a float octahedral normal",
            RayReconstructionGuides {
                normal_roughness: NormalRoughness::Octahedral(&targets.world_normal),
                ..good
            },
            "Rgba8Unorm",
        ),
    ];
    for (name, guides, expected) in cases {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        match rr.record(&gpu.device, &gpu.queue, &mut encoder, &inputs, &guides) {
            Err(UpscaleError::Failed(why)) => {
                eprintln!("{name}: {why}");
                assert!(why.contains(expected), "{name}: {why}");
            }
            other => panic!("{name} should fail, got {other:?}"),
        }
    }
}

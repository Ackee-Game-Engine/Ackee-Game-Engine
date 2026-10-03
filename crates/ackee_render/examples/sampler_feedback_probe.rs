//! Phase 28i, part 2: is D3D12 sampler feedback a cheaper way to learn which mip levels the
//! frames sample than the portable feedback the material shaders write? (ADR 0068.)
//!
//! The portable pass (`common/material.wgsl`, `texture_feedback_map`) works the sampled level
//! out from the UV gradients and the texture's size, and keeps the finest per texture with an
//! `atomicMax` into a storage buffer, one pixel in sixteen a frame. Sampler feedback asks the
//! sampler itself: `WriteSamplerFeedbackGrad` into a `MIN_MIP` feedback map paired with each
//! texture, decoded with `ResolveSubresourceRegion` and read back. Phase 28i keeps it only if it
//! measures at least 0.15 ms, or 30%, cheaper on the GPU than the portable pass, costs the CPU at
//! most 0.1 ms more a frame, and asks for the same level as the portable pass for at least 99% of
//! what it sees.
//!
//! wgpu has no feedback textures, and its D3D12 back end no way to bind one, so this is the
//! measurement on raw D3D12 alone: one device, a floor of `--textures` textures seen in
//! perspective at `--width` × `--height` (every level from the finest to the coarsest is sampled
//! somewhere), drawn in four modes -- plain, the portable pass, sampler feedback, both -- with
//! GPU timestamps around the draw and around what each mode's feedback costs after it (the
//! clears, the resolves, the copies out), and the CPU's time to record and read those back.
//! Both feedback modes write the same pixels: one in sixteen, turned per 4×4 block and per
//! frame, as the engine's does (`--every-pixel` writes every pixel instead).
//!
//! ```text
//! cargo run -p ackee_render --example sampler_feedback_probe --release -- --frames 300
//! ```
//!
//! DXC compiles the shaders (Shader Model 6.5): `dxcompiler.dll` and `dxil.dll` on the `PATH`.
//! Windows only; elsewhere it says so and stops.

#![cfg_attr(
    windows,
    expect(
        unsafe_code,
        reason = "raw D3D12: sampler feedback has no wgpu API to go through"
    )
)]

#[cfg(not(windows))]
fn main() {
    eprintln!("sampler feedback is a Direct3D 12 feature; this probe runs on Windows");
}

#[cfg(windows)]
fn main() {
    if let Err(error) = probe::run() {
        eprintln!("sampler feedback probe: {error}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod probe {
    use std::mem::ManuallyDrop;
    use std::time::Instant;

    use windows::Win32::Foundation::{HANDLE, RECT};
    use windows::Win32::Graphics::Direct3D::Dxc::{
        CLSID_DxcCompiler, DXC_CP_UTF8, DXC_OUT_ERRORS, DXC_OUT_OBJECT, DxcBuffer,
        DxcCreateInstance, IDxcBlob, IDxcBlobUtf8, IDxcCompiler3, IDxcResult,
    };
    use windows::Win32::Graphics::Direct3D::{
        D3D_FEATURE_LEVEL_12_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
    };
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        IDXGIAdapter1, IDXGIFactory6,
    };
    use windows::core::{Interface, PCWSTR, w};

    type Result<T> = std::result::Result<T, String>;

    fn hr(what: &str) -> impl FnOnce(windows::core::Error) -> String + '_ {
        move |error| format!("{what}: {error}")
    }

    /// The debug layer's messages, where `ACKEE_D3D12_DEBUG` turned it on.
    fn debug_messages(device: &ID3D12Device8) -> String {
        let Ok(queue) = device.cast::<ID3D12InfoQueue>() else {
            return String::new();
        };
        let mut out = String::new();
        // SAFETY: each message is read into a buffer of the length the queue reports.
        unsafe {
            for index in 0..queue.GetNumStoredMessages() {
                let mut length = 0usize;
                if queue.GetMessage(index, None, &mut length).is_err() {
                    continue;
                }
                let mut buffer = vec![0u64; length.div_ceil(8)];
                let message = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if queue.GetMessage(index, Some(message), &mut length).is_ok() {
                    let text = std::ffi::CStr::from_ptr((*message).pDescription.cast());
                    out.push_str(&text.to_string_lossy());
                    out.push(char::from(10));
                }
            }
        }
        out
    }

    /// Whether the device is still there, naming the step that lost it.
    fn check(device: &ID3D12Device8, step: &str) -> Result<()> {
        // SAFETY: a query of the device's state.
        unsafe { device.GetDeviceRemovedReason() }
            .map_err(|error| format!("{step}: {error} {}", debug_messages(device)))
    }

    /// What one run measures.
    #[derive(Debug, Clone, Copy)]
    struct Options {
        width: u32,
        height: u32,
        frames: u32,
        textures: u32,
        size: u32,
        region: u32,
        every_pixel: bool,
    }

    impl Options {
        fn parse() -> Result<Self> {
            let mut options = Self {
                width: 1920,
                height: 1080,
                frames: 240,
                textures: 16,
                size: 1024,
                region: 32,
                every_pixel: false,
            };
            let mut args = std::env::args().skip(1);
            while let Some(arg) = args.next() {
                let mut value = |name: &str| -> Result<u32> {
                    args.next()
                        .and_then(|v| v.parse().ok())
                        .ok_or_else(|| format!("{name} takes a number"))
                };
                match arg.as_str() {
                    "--width" => options.width = value("--width")?,
                    "--height" => options.height = value("--height")?,
                    "--frames" => options.frames = value("--frames")?.max(8),
                    "--textures" => options.textures = value("--textures")?.clamp(1, 16),
                    "--size" => options.size = value("--size")?.next_power_of_two().max(64),
                    "--region" => options.region = value("--region")?.next_power_of_two().max(4),
                    "--every-pixel" => options.every_pixel = true,
                    other => return Err(format!("unknown argument `{other}`")),
                }
            }
            Ok(options)
        }

        fn levels(&self) -> u32 {
            self.size.ilog2() + 1
        }

        /// The decoded min-mip map's size: one texel per mip region of the top level.
        fn decoded(&self) -> u32 {
            self.size.div_ceil(self.region)
        }
    }

    const SHADER: &str = r#"
#define TEXTURES 16
Texture2D<float4> textures[TEXTURES] : register(t0);
FeedbackTexture2D<SAMPLER_FEEDBACK_MIN_MIP> feedback[TEXTURES] : register(u0);
RWByteAddressBuffer words : register(u0, space1);
SamplerState material_sampler : register(s0);

struct Constants {
    uint frame;
    uint mode;
    uint every_pixel;
    uint size;
    float width;
    float height;
    uint textures;
    float scale;
};
ConstantBuffer<Constants> c : register(b0);

struct VsOut { float4 position : SV_Position; };

VsOut vs_main(uint id : SV_VertexID) {
    float2 p = float2((id << 1) & 2, id & 2);
    VsOut o;
    o.position = float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
    return o;
}

float4 ps_main(VsOut input) : SV_Target {
    float2 screen = input.position.xy / float2(c.width, c.height);
    // A floor seen in perspective, the horizon near the top: from the bottom of the screen to
    // the top it goes from the finest level to the coarsest, and leans from straight on to
    // grazing, which is where 16x anisotropy decides the level.
    float distance = 1.0 / max(screen.y * 0.98 + 0.02, 0.02);
    float2 uv = float2((screen.x - 0.5) * distance, 8.0 / distance) * c.scale;
    uint tile = min(uint(screen.x * 4.0), 3u) + min(uint(screen.y * 4.0), 3u) * 4u;
    uint t = tile % c.textures;
    float2 dx = ddx(uv);
    float2 dy = ddy(uv);
    float4 colour = textures[NonUniformResourceIndex(t)].SampleGrad(material_sampler, uv, dx, dy);
    uint2 pixel = uint2(input.position.xy);
    uint block = (pixel.x >> 2) * 5u + (pixel.y >> 2) * 3u;
    bool pick = c.every_pixel != 0
        || ((pixel.x & 3u) | ((pixel.y & 3u) << 2)) == ((c.frame + block) & 15u);
    if ((c.mode & 1u) != 0u && pick) {
        // The portable pass, as common/material.wgsl's texture_feedback_map works it out --
        // without its quarter-level margin, which the engine adds after, so the two are
        // compared on the level itself.
        float2 size = float2(c.size, c.size);
        float lx = length(dx * size);
        float ly = length(dy * size);
        // The sampler takes as many anisotropic taps as the footprint's two axes differ by,
        // rounded up to a whole number and at most 16, and picks the level that the longer
        // axis over that many taps covers -- finer than the shorter axis alone wherever the
        // ratio is not a whole number.
        float major = max(lx, ly);
        float minor = max(min(lx, ly), 1e-8);
        float taps = min(max(ceil(major / minor - 0.05), 1.0), 16.0);
        float footprint = major / taps;
        float lod = log2(max(footprint, 1e-8));
        int level = clamp(int(floor(lod)), 0, 31);
        uint word = 32u - uint(level);
        if (words.Load(t * 4u) < word) {
            uint previous;
            words.InterlockedMax(t * 4u, word, previous);
        }
        // And with the engine's quarter-level margin, in the second half of the words.
        uint margined = 32u - uint(clamp(int(floor(lod - 0.25)), 0, 31));
        if (words.Load((t + TEXTURES) * 4u) < margined) {
            uint previous;
            words.InterlockedMax((t + TEXTURES) * 4u, margined, previous);
        }
    }
    if ((c.mode & 2u) != 0u && pick) {
        feedback[NonUniformResourceIndex(t)].WriteSamplerFeedbackGrad(
            textures[NonUniformResourceIndex(t)], material_sampler, uv, dx, dy);
    }
    return colour;
}
"#;

    /// Compiles one entry point with DXC.
    fn compile(entry: &str, profile: &str) -> Result<Vec<u8>> {
        // SAFETY: DXC's COM objects, used as its documentation describes.
        unsafe {
            let compiler: IDxcCompiler3 = DxcCreateInstance(&CLSID_DxcCompiler)
                .map_err(hr("DXC (dxcompiler.dll on the PATH?)"))?;
            let source = DxcBuffer {
                Ptr: SHADER.as_ptr().cast(),
                Size: SHADER.len(),
                Encoding: DXC_CP_UTF8.0,
            };
            let entry: Vec<u16> = entry.encode_utf16().chain([0]).collect();
            let profile: Vec<u16> = profile.encode_utf16().chain([0]).collect();
            let args = [
                w!("-E"),
                PCWSTR(entry.as_ptr()),
                w!("-T"),
                PCWSTR(profile.as_ptr()),
                w!("-O3"),
            ];
            let result: IDxcResult = compiler
                .Compile(&source, Some(&args), None)
                .map_err(hr("DXC compile"))?;
            let mut errors: Option<IDxcBlobUtf8> = None;
            let _ = result.GetOutput(DXC_OUT_ERRORS, std::ptr::null_mut(), &mut errors);
            let status = result.GetStatus().map_err(hr("DXC status"))?;
            if status.is_err() {
                let text = errors
                    .map(|blob| {
                        let bytes = std::slice::from_raw_parts(
                            blob.GetBufferPointer().cast::<u8>(),
                            blob.GetBufferSize(),
                        );
                        String::from_utf8_lossy(bytes).into_owned()
                    })
                    .unwrap_or_default();
                return Err(format!("the probe's shader does not compile: {text}"));
            }
            let mut object: Option<IDxcBlob> = None;
            result
                .GetOutput(DXC_OUT_OBJECT, std::ptr::null_mut(), &mut object)
                .map_err(hr("DXC object"))?;
            let object = object.ok_or("DXC gave no object")?;
            Ok(std::slice::from_raw_parts(
                object.GetBufferPointer().cast::<u8>(),
                object.GetBufferSize(),
            )
            .to_vec())
        }
    }

    fn heap(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
        D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        }
    }

    fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        }
    }

    fn texture_desc(
        size: (u32, u32),
        levels: u16,
        format: DXGI_FORMAT,
        flags: D3D12_RESOURCE_FLAGS,
    ) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size.0),
            Height: size.1,
            DepthOrArraySize: 1,
            MipLevels: levels,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
            ..Default::default()
        }
    }

    fn committed(
        device: &ID3D12Device8,
        kind: D3D12_HEAP_TYPE,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
    ) -> Result<ID3D12Resource> {
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: the descriptions are complete; the resource is returned through `resource`.
        unsafe {
            device
                .CreateCommittedResource(
                    &heap(kind),
                    D3D12_HEAP_FLAG_NONE,
                    desc,
                    state,
                    None,
                    &mut resource,
                )
                .map_err(hr("CreateCommittedResource"))?;
        }
        resource.ok_or_else(|| "no resource".into())
    }

    fn transition(
        resource: &ID3D12Resource,
        before: D3D12_RESOURCE_STATES,
        after: D3D12_RESOURCE_STATES,
    ) -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: ManuallyDrop::new(Some(resource.clone())),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: before,
                    StateAfter: after,
                }),
            },
        }
    }

    fn uav_barrier(resource: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: ManuallyDrop::new(Some(resource.clone())),
                }),
            },
        }
    }

    /// Lets go of the references a list of barriers holds.
    fn release(barriers: Vec<D3D12_RESOURCE_BARRIER>) {
        for barrier in barriers {
            // SAFETY: each barrier was made by `transition` or `uav_barrier`, which set the
            // union member its type names.
            unsafe {
                match barrier.Type {
                    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION => {
                        let transition = ManuallyDrop::into_inner(barrier.Anonymous.Transition);
                        drop(ManuallyDrop::into_inner(transition.pResource));
                    }
                    D3D12_RESOURCE_BARRIER_TYPE_UAV => {
                        let uav = ManuallyDrop::into_inner(barrier.Anonymous.UAV);
                        drop(ManuallyDrop::into_inner(uav.pResource));
                    }
                    _ => {}
                }
            }
        }
    }

    fn barrier(list: &ID3D12GraphicsCommandList1, barriers: Vec<D3D12_RESOURCE_BARRIER>) {
        // SAFETY: the barriers name live resources in the states they are in.
        unsafe { list.ResourceBarrier(&barriers) };
        release(barriers);
    }

    fn copy_location_footprint(
        resource: &ID3D12Resource,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    ) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(resource.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        }
    }

    fn copy_location_subresource(
        resource: &ID3D12Resource,
        index: u32,
    ) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(resource.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: index,
            },
        }
    }

    fn copy_region(
        list: &ID3D12GraphicsCommandList1,
        dst: D3D12_TEXTURE_COPY_LOCATION,
        src: D3D12_TEXTURE_COPY_LOCATION,
    ) {
        // SAFETY: both locations name live resources in copy states.
        unsafe {
            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            drop(ManuallyDrop::into_inner(dst.pResource));
            drop(ManuallyDrop::into_inner(src.pResource));
        }
    }

    /// The GPU, its queue and one command list, with a fence to wait on.
    struct Gpu {
        device: ID3D12Device8,
        queue: ID3D12CommandQueue,
        allocator: ID3D12CommandAllocator,
        list: ID3D12GraphicsCommandList1,
        fence: ID3D12Fence,
        fence_value: u64,
        adapter: String,
    }

    impl Gpu {
        fn new() -> Result<Self> {
            // SAFETY: plain D3D12 and DXGI object creation.
            unsafe {
                if std::env::var_os("ACKEE_D3D12_DEBUG").is_some() {
                    let mut debug: Option<ID3D12Debug> = None;
                    if D3D12GetDebugInterface(&mut debug).is_ok()
                        && let Some(debug) = debug
                    {
                        debug.EnableDebugLayer();
                        eprintln!("the D3D12 debug layer is on");
                    }
                }
                let factory: IDXGIFactory6 =
                    CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(hr("DXGI"))?;
                let adapter: IDXGIAdapter1 = factory
                    .EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                    .map_err(hr("no adapter"))?;
                let desc = adapter.GetDesc1().map_err(hr("adapter description"))?;
                let name = String::from_utf16_lossy(&desc.Description)
                    .trim_end_matches('\0')
                    .to_owned();
                let mut device: Option<ID3D12Device> = None;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)
                    .map_err(hr("D3D12CreateDevice"))?;
                let device: ID3D12Device8 = device
                    .ok_or("no device")?
                    .cast()
                    .map_err(hr("ID3D12Device8 (a Windows 10 2004 runtime or later)"))?;
                let mut options7 = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
                device
                    .CheckFeatureSupport(
                        D3D12_FEATURE_D3D12_OPTIONS7,
                        (&raw mut options7).cast(),
                        size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS7>() as u32,
                    )
                    .map_err(hr("feature support"))?;
                if options7.SamplerFeedbackTier.0 < D3D12_SAMPLER_FEEDBACK_TIER_0_9.0 {
                    return Err(format!("{name} has no sampler feedback"));
                }
                let queue: ID3D12CommandQueue = device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                        ..Default::default()
                    })
                    .map_err(hr("queue"))?;
                let allocator: ID3D12CommandAllocator = device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                    .map_err(hr("allocator"))?;
                let list: ID3D12GraphicsCommandList1 = device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                    .map_err(hr("command list"))?;
                list.Close().map_err(hr("close"))?;
                let fence: ID3D12Fence = device
                    .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                    .map_err(hr("fence"))?;
                let tier = match options7.SamplerFeedbackTier {
                    D3D12_SAMPLER_FEEDBACK_TIER_1_0 => "1.0",
                    _ => "0.9",
                };
                Ok(Self {
                    device,
                    queue,
                    allocator,
                    list,
                    fence,
                    fence_value: 0,
                    adapter: format!("{name} (sampler feedback tier {tier})"),
                })
            }
        }

        fn begin(&self) -> Result<()> {
            // SAFETY: the previous list finished (`finish` waits), so its allocator is free.
            unsafe {
                self.allocator.Reset().map_err(hr("allocator reset"))?;
                self.list
                    .Reset(&self.allocator, None)
                    .map_err(hr("list reset"))
            }
        }

        /// Submits the list and waits for the GPU to finish it.
        fn finish(&mut self) -> Result<()> {
            // SAFETY: the list was recorded by `begin` and is closed here.
            unsafe {
                self.list.Close().map_err(hr("close"))?;
                let list: ID3D12CommandList = self.list.cast().map_err(hr("cast"))?;
                self.queue.ExecuteCommandLists(&[Some(list)]);
                self.fence_value += 1;
                self.queue
                    .Signal(&self.fence, self.fence_value)
                    .map_err(hr("signal"))?;
                // A null event: the call blocks until the fence gets there.
                self.fence
                    .SetEventOnCompletion(self.fence_value, HANDLE::default())
                    .map_err(hr("wait"))?;
                check(&self.device, "a submission")
            }
        }
    }

    /// A descriptor heap and how far apart its descriptors are.
    struct Descriptors {
        heap: ID3D12DescriptorHeap,
        step: usize,
    }

    impl Descriptors {
        fn new(
            device: &ID3D12Device8,
            kind: D3D12_DESCRIPTOR_HEAP_TYPE,
            count: u32,
            visible: bool,
        ) -> Result<Self> {
            // SAFETY: plain heap creation.
            unsafe {
                let heap: ID3D12DescriptorHeap = device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: kind,
                        NumDescriptors: count,
                        Flags: match visible {
                            true => D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                            false => D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                        },
                        NodeMask: 0,
                    })
                    .map_err(|e| {
                        format!("descriptor heap {kind:?} ({count}, visible {visible}): {e}")
                    })?;
                let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
                Ok(Self { heap, step })
            }
        }

        fn cpu(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
            // SAFETY: the heap is alive.
            let start = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
            D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start.ptr + self.step * index as usize,
            }
        }

        fn gpu(&self, index: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
            // SAFETY: the heap is alive and shader visible.
            let start = unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() };
            D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: start.ptr + (self.step * index as usize) as u64,
            }
        }
    }

    /// Everything the four modes draw with.
    struct Scene {
        textures: Vec<ID3D12Resource>,
        feedback: Vec<ID3D12Resource>,
        decoded: Vec<ID3D12Resource>,
        decoded_readback: ID3D12Resource,
        decoded_footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
        decoded_stride: u64,
        words: ID3D12Resource,
        words_readback: ID3D12Resource,
        target: ID3D12Resource,
        views: Descriptors,
        cpu_views: Descriptors,
        samplers: Descriptors,
        targets: Descriptors,
        root: ID3D12RootSignature,
        pipeline: ID3D12PipelineState,
        queries: ID3D12QueryHeap,
        query_readback: ID3D12Resource,
    }

    /// Descriptor layout in the shader-visible heap: the textures, their feedback maps, the
    /// words buffer.
    fn feedback_slot(options: &Options, texture: u32) -> u32 {
        options.textures + texture
    }

    fn words_slot(options: &Options) -> u32 {
        options.textures * 2
    }

    fn build(gpu: &mut Gpu, options: &Options) -> Result<Scene> {
        let device = gpu.device.clone();
        let n = options.textures;
        let levels = options.levels();
        // SAFETY: resource and view creation with complete descriptions; uploads are waited
        // for before the upload buffers go.
        unsafe {
            // The textures, each level a colour of its own over a checker, uploaded once.
            let mut textures = Vec::new();
            let chain_desc = texture_desc(
                (options.size, options.size),
                levels as u16,
                DXGI_FORMAT_R8G8B8A8_UNORM,
                D3D12_RESOURCE_FLAG_NONE,
            );
            let mut footprints =
                vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); levels as usize];
            let mut rows = vec![0u32; levels as usize];
            let mut total = 0u64;
            device.GetCopyableFootprints(
                &chain_desc,
                0,
                levels,
                0,
                Some(footprints.as_mut_ptr()),
                Some(rows.as_mut_ptr()),
                None,
                Some(&mut total),
            );
            for index in 0..n {
                let texture = committed(
                    &device,
                    D3D12_HEAP_TYPE_DEFAULT,
                    &chain_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )?;
                let upload = committed(
                    &device,
                    D3D12_HEAP_TYPE_UPLOAD,
                    &buffer_desc(total, D3D12_RESOURCE_FLAG_NONE),
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                )?;
                let mut mapped = std::ptr::null_mut();
                upload.Map(0, None, Some(&mut mapped)).map_err(hr("map"))?;
                for (level, footprint) in footprints.iter().enumerate() {
                    let side = (options.size >> level).max(1);
                    for y in 0..side {
                        let row = mapped.cast::<u8>().add(
                            footprint.Offset as usize + (y * footprint.Footprint.RowPitch) as usize,
                        );
                        for x in 0..side {
                            let check = ((x / 8 + y / 8) & 1) as u8 * 40;
                            let texel = [
                                (index * 37 + level as u32 * 61) as u8 ^ check,
                                (index * 91 + level as u32 * 17) as u8,
                                (level as u32 * 29) as u8 ^ check,
                                255,
                            ];
                            std::ptr::copy_nonoverlapping(
                                texel.as_ptr(),
                                row.add(x as usize * 4),
                                4,
                            );
                        }
                    }
                }
                upload.Unmap(0, None);
                gpu.begin()?;
                for (level, footprint) in footprints.iter().enumerate() {
                    copy_region(
                        &gpu.list,
                        copy_location_subresource(&texture, level as u32),
                        copy_location_footprint(&upload, *footprint),
                    );
                }
                barrier(
                    &gpu.list,
                    vec![transition(
                        &texture,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                    )],
                );
                gpu.finish()?;
                textures.push(texture);
                check(&device, "a texture's upload")?;
            }
            let _ = rows;

            // A MIN_MIP feedback map per texture, one mip region per `region`² texels.
            let mut feedback = Vec::new();
            for _ in 0..n {
                let desc = D3D12_RESOURCE_DESC1 {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Alignment: 0,
                    Width: u64::from(options.size),
                    Height: options.size,
                    DepthOrArraySize: 1,
                    // As many as the paired texture: a map of fewer is an invalid call that
                    // removes the device.
                    MipLevels: levels as u16,
                    Format: DXGI_FORMAT_SAMPLER_FEEDBACK_MIN_MIP_OPAQUE,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    SamplerFeedbackMipRegion: D3D12_MIP_REGION {
                        Width: options.region,
                        Height: options.region,
                        Depth: 1,
                    },
                };
                let mut resource: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource2(
                        &heap(D3D12_HEAP_TYPE_DEFAULT),
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        None,
                        None,
                        &mut resource,
                    )
                    .map_err(hr("feedback map"))?;
                feedback.push(resource.ok_or("no feedback map")?);
            }
            check(&device, "the feedback maps")?;

            // What each map decodes into, and one readback buffer for all of them.
            let side = options.decoded();
            let decoded_desc = texture_desc(
                (side, side),
                1,
                DXGI_FORMAT_R8_UINT,
                D3D12_RESOURCE_FLAG_NONE,
            );
            let mut decoded_footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut decoded_bytes = 0u64;
            device.GetCopyableFootprints(
                &decoded_desc,
                0,
                1,
                0,
                Some(&mut decoded_footprint),
                None,
                None,
                Some(&mut decoded_bytes),
            );
            let decoded_stride = decoded_bytes.next_multiple_of(512);
            let decoded = (0..n)
                .map(|_| {
                    committed(
                        &device,
                        D3D12_HEAP_TYPE_DEFAULT,
                        &decoded_desc,
                        D3D12_RESOURCE_STATE_RESOLVE_DEST,
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            check(&device, "the decoded maps")?;
            let decoded_readback = committed(
                &device,
                D3D12_HEAP_TYPE_READBACK,
                &buffer_desc(decoded_stride * u64::from(n), D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_COPY_DEST,
            )?;

            // The portable pass's words.
            // Without the margin, then with it: 16 words each.
            let word_bytes = 32 * 4;
            let words = committed(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                &buffer_desc(word_bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS),
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )?;
            let words_readback = committed(
                &device,
                D3D12_HEAP_TYPE_READBACK,
                &buffer_desc(word_bytes, D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_COPY_DEST,
            )?;

            let target = committed(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                &texture_desc(
                    (options.width, options.height),
                    1,
                    DXGI_FORMAT_R8G8B8A8_UNORM,
                    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ),
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )?;

            check(&device, "the render target")?;
            // Views: the shader-visible heap the draw binds, and a CPU heap for the clears.
            let views = Descriptors::new(
                &device,
                D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                n * 2 + 1,
                true,
            )
            .map_err(|e| format!("{e} {}", debug_messages(&device)))?;
            let cpu_views = Descriptors::new(
                &device,
                D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                n * 2 + 1,
                false,
            )?;
            for (i, texture) in textures.iter().enumerate() {
                device.CreateShaderResourceView(texture, None, views.cpu(i as u32));
            }
            check(&device, "the texture views")?;
            for (i, (texture, map)) in textures.iter().zip(&feedback).enumerate() {
                for heap in [&views, &cpu_views] {
                    device.CreateSamplerFeedbackUnorderedAccessView(
                        texture,
                        map,
                        heap.cpu(feedback_slot(options, i as u32)),
                    );
                    check(&device, "a feedback map's view")?;
                }
            }
            let words_view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: (word_bytes / 4) as u32,
                        StructureByteStride: 0,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    },
                },
            };
            for heap in [&views, &cpu_views] {
                device.CreateUnorderedAccessView(
                    &words,
                    None,
                    Some(&words_view),
                    heap.cpu(words_slot(options)),
                );
            }
            check(&device, "the words' view")?;
            let samplers = Descriptors::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 1, true)?;
            device.CreateSampler(
                &D3D12_SAMPLER_DESC {
                    Filter: D3D12_FILTER_ANISOTROPIC,
                    AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
                    AddressV: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
                    AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
                    MaxAnisotropy: 16,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                samplers.cpu(0),
            );
            let targets = Descriptors::new(&device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1, false)?;
            device.CreateRenderTargetView(&target, None, targets.cpu(0));

            // The root signature: the constants, the views, the sampler.
            let ranges = [
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                    NumDescriptors: 16,
                    BaseShaderRegister: 0,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: 0,
                },
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                    NumDescriptors: 16,
                    BaseShaderRegister: 0,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: n,
                },
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                    NumDescriptors: 1,
                    BaseShaderRegister: 0,
                    RegisterSpace: 1,
                    OffsetInDescriptorsFromTableStart: n * 2,
                },
            ];
            let sampler_range = [D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER,
                NumDescriptors: 1,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            }];
            let parameters = [
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: 0,
                            Num32BitValues: 8,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                            NumDescriptorRanges: ranges.len() as u32,
                            pDescriptorRanges: ranges.as_ptr(),
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                            NumDescriptorRanges: 1,
                            pDescriptorRanges: sampler_range.as_ptr(),
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
            ];
            let root_desc = D3D12_ROOT_SIGNATURE_DESC {
                NumParameters: parameters.len() as u32,
                pParameters: parameters.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
            };
            let mut blob: Option<ID3DBlob> = None;
            let mut error: Option<ID3DBlob> = None;
            if let Err(e) = D3D12SerializeRootSignature(
                &root_desc,
                D3D_ROOT_SIGNATURE_VERSION_1,
                &mut blob,
                Some(&mut error),
            ) {
                let text = error
                    .map(|blob| {
                        String::from_utf8_lossy(std::slice::from_raw_parts(
                            blob.GetBufferPointer().cast::<u8>(),
                            blob.GetBufferSize(),
                        ))
                        .into_owned()
                    })
                    .unwrap_or_default();
                return Err(format!("root signature: {e} {text}"));
            }
            let blob = blob.ok_or("no root signature")?;
            let root: ID3D12RootSignature = device
                .CreateRootSignature(
                    0,
                    std::slice::from_raw_parts(
                        blob.GetBufferPointer().cast::<u8>(),
                        blob.GetBufferSize(),
                    ),
                )
                .map_err(hr("root signature"))?;

            let vs = compile("vs_main", "vs_6_5")?;
            let ps = compile("ps_main", "ps_6_5")?;
            let mut pso = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: ManuallyDrop::new(Some(root.clone())),
                VS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: vs.as_ptr().cast(),
                    BytecodeLength: vs.len(),
                },
                PS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: ps.as_ptr().cast(),
                    BytecodeLength: ps.len(),
                },
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            pso.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
            pso.BlendState.RenderTarget[0].RenderTargetWriteMask =
                D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let pipeline: std::result::Result<ID3D12PipelineState, _> =
                device.CreateGraphicsPipelineState(&pso);
            drop(ManuallyDrop::into_inner(pso.pRootSignature));
            let pipeline = pipeline.map_err(hr("pipeline"))?;

            let mut queries: Option<ID3D12QueryHeap> = None;
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 4,
                        NodeMask: 0,
                    },
                    &mut queries,
                )
                .map_err(hr("query heap"))?;
            let query_readback = committed(
                &device,
                D3D12_HEAP_TYPE_READBACK,
                &buffer_desc(32, D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_COPY_DEST,
            )?;
            Ok(Scene {
                textures,
                feedback,
                decoded,
                decoded_readback,
                decoded_footprint,
                decoded_stride,
                words,
                words_readback,
                target,
                views,
                cpu_views,
                samplers,
                targets,
                root,
                pipeline,
                queries: queries.ok_or("no query heap")?,
                query_readback,
            })
        }
    }

    const PORTABLE: u32 = 1;
    const SAMPLER_FEEDBACK: u32 = 2;

    /// What one frame took and found.
    struct Frame {
        /// GPU milliseconds: the draw, and the feedback's work after it.
        draw_ms: f64,
        after_ms: f64,
        /// CPU milliseconds recording the feedback's commands and reading its results.
        cpu_ms: f64,
        /// Per texture, the finest level each feedback asked for (`None`: not seen).
        portable: Vec<Option<u32>>,
        /// The portable pass with the engine's margin.
        margined: Vec<Option<u32>>,
        sampler: Vec<Option<u32>>,
    }

    fn frame(
        gpu: &mut Gpu,
        scene: &Scene,
        options: &Options,
        mode: u32,
        index: u32,
        scale: f32,
    ) -> Result<Frame> {
        let n = options.textures as usize;
        gpu.begin()?;
        let list = gpu.list.clone();
        let mut cpu = 0.0;
        // SAFETY: recording into the list `begin` reset, against live resources in the states
        // the barriers say.
        unsafe {
            list.SetDescriptorHeaps(&[
                Some(scene.views.heap.clone()),
                Some(scene.samplers.heap.clone()),
            ]);
            let recording = Instant::now();
            // Clear what this mode's feedback writes.
            if mode & PORTABLE != 0 {
                list.ClearUnorderedAccessViewUint(
                    scene.views.gpu(words_slot(options)),
                    scene.cpu_views.cpu(words_slot(options)),
                    &scene.words,
                    &[0; 4],
                    &[],
                );
            }
            if mode & SAMPLER_FEEDBACK != 0 {
                for i in 0..n as u32 {
                    list.ClearUnorderedAccessViewUint(
                        scene.views.gpu(feedback_slot(options, i)),
                        scene.cpu_views.cpu(feedback_slot(options, i)),
                        &scene.feedback[i as usize],
                        &[u32::MAX; 4],
                        &[],
                    );
                }
            }
            let mut uavs = vec![uav_barrier(&scene.words)];
            uavs.extend(scene.feedback.iter().map(uav_barrier));
            barrier(&list, uavs);
            cpu += recording.elapsed().as_secs_f64() * 1000.0;

            list.EndQuery(&scene.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            list.SetGraphicsRootSignature(&scene.root);
            list.SetPipelineState(&scene.pipeline);
            let constants: [u32; 8] = [
                index,
                mode,
                u32::from(options.every_pixel),
                options.size,
                (options.width as f32).to_bits(),
                (options.height as f32).to_bits(),
                options.textures,
                scale.to_bits(),
            ];
            list.SetGraphicsRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
            list.SetGraphicsRootDescriptorTable(1, scene.views.gpu(0));
            list.SetGraphicsRootDescriptorTable(2, scene.samplers.gpu(0));
            let rtv = scene.targets.cpu(0);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                Width: options.width as f32,
                Height: options.height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]);
            list.RSSetScissorRects(&[RECT {
                left: 0,
                top: 0,
                right: options.width as i32,
                bottom: options.height as i32,
            }]);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            list.DrawInstanced(3, 1, 0, 0);
            list.EndQuery(&scene.queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);

            // What each mode does after the draw to get its answer out.
            let recording = Instant::now();
            if mode & PORTABLE != 0 {
                barrier(
                    &list,
                    vec![transition(
                        &scene.words,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    )],
                );
                list.CopyBufferRegion(&scene.words_readback, 0, &scene.words, 0, 32 * 4);
                barrier(
                    &list,
                    vec![transition(
                        &scene.words,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    )],
                );
            }
            if mode & SAMPLER_FEEDBACK != 0 {
                barrier(
                    &list,
                    scene
                        .feedback
                        .iter()
                        .map(|map| {
                            transition(
                                map,
                                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                                D3D12_RESOURCE_STATE_RESOLVE_SOURCE,
                            )
                        })
                        .collect(),
                );
                for (map, decoded) in scene.feedback.iter().zip(&scene.decoded) {
                    list.ResolveSubresourceRegion(
                        decoded,
                        0,
                        0,
                        0,
                        map,
                        0,
                        None,
                        DXGI_FORMAT_R8_UINT,
                        D3D12_RESOLVE_MODE_DECODE_SAMPLER_FEEDBACK,
                    );
                }
                let mut back = Vec::new();
                for map in &scene.feedback {
                    back.push(transition(
                        map,
                        D3D12_RESOURCE_STATE_RESOLVE_SOURCE,
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    ));
                }
                for decoded in &scene.decoded {
                    back.push(transition(
                        decoded,
                        D3D12_RESOURCE_STATE_RESOLVE_DEST,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    ));
                }
                barrier(&list, back);
                for (i, decoded) in scene.decoded.iter().enumerate() {
                    let mut footprint = scene.decoded_footprint;
                    footprint.Offset = scene.decoded_stride * i as u64;
                    copy_region(
                        &list,
                        copy_location_footprint(&scene.decoded_readback, footprint),
                        copy_location_subresource(decoded, 0),
                    );
                }
                barrier(
                    &list,
                    scene
                        .decoded
                        .iter()
                        .map(|decoded| {
                            transition(
                                decoded,
                                D3D12_RESOURCE_STATE_COPY_SOURCE,
                                D3D12_RESOURCE_STATE_RESOLVE_DEST,
                            )
                        })
                        .collect(),
                );
            }
            cpu += recording.elapsed().as_secs_f64() * 1000.0;
            list.EndQuery(&scene.queries, D3D12_QUERY_TYPE_TIMESTAMP, 2);
            list.ResolveQueryData(
                &scene.queries,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                3,
                &scene.query_readback,
                0,
            );
        }
        gpu.finish()?;
        // SAFETY: a query of a live queue.
        let frequency =
            unsafe { gpu.queue.GetTimestampFrequency() }.map_err(hr("frequency"))? as f64;
        // SAFETY: the GPU finished the frame, so the readback buffers hold what it copied.
        unsafe {
            let mut mapped = std::ptr::null_mut();
            scene
                .query_readback
                .Map(0, None, Some(&mut mapped))
                .map_err(hr("map"))?;
            let stamps = std::slice::from_raw_parts(mapped.cast::<u64>(), 3).to_vec();
            scene.query_readback.Unmap(0, None);
            let draw_ms = (stamps[1].saturating_sub(stamps[0])) as f64 / frequency * 1000.0;
            let after_ms = (stamps[2].saturating_sub(stamps[1])) as f64 / frequency * 1000.0;

            let reading = Instant::now();
            let mut portable = vec![None; n];
            let mut margined = vec![None; n];
            if mode & PORTABLE != 0 {
                scene
                    .words_readback
                    .Map(0, None, Some(&mut mapped))
                    .map_err(hr("map"))?;
                let words = std::slice::from_raw_parts(mapped.cast::<u32>(), 32);
                for (slot, word) in portable.iter_mut().zip(&words[..n]) {
                    *slot = (*word != 0).then(|| 32 - word);
                }
                for (slot, word) in margined.iter_mut().zip(&words[16..16 + n]) {
                    *slot = (*word != 0).then(|| 32 - word);
                }
                scene.words_readback.Unmap(0, None);
            }
            let mut sampler = vec![None; n];
            if mode & SAMPLER_FEEDBACK != 0 {
                scene
                    .decoded_readback
                    .Map(0, None, Some(&mut mapped))
                    .map_err(hr("map"))?;
                let side = options.decoded() as usize;
                let pitch = scene.decoded_footprint.Footprint.RowPitch as usize;
                for (i, slot) in sampler.iter_mut().enumerate() {
                    let base = mapped.cast::<u8>().add(scene.decoded_stride as usize * i);
                    let mut finest = u8::MAX;
                    for y in 0..side {
                        let row = std::slice::from_raw_parts(base.add(y * pitch), side);
                        finest = row.iter().copied().fold(finest, u8::min);
                    }
                    *slot = (finest != u8::MAX).then_some(u32::from(finest));
                }
                scene.decoded_readback.Unmap(0, None);
            }
            cpu += reading.elapsed().as_secs_f64() * 1000.0;
            Ok(Frame {
                draw_ms,
                after_ms,
                cpu_ms: cpu,
                portable,
                margined,
                sampler,
            })
        }
    }

    /// The middle half of a sorted list's mean: steadier than a mean on a busy machine.
    fn trimmed_mean(values: &mut [f64]) -> f64 {
        values.sort_by(f64::total_cmp);
        let quarter = values.len() / 4;
        let middle = &values[quarter..values.len() - quarter];
        middle.iter().sum::<f64>() / middle.len().max(1) as f64
    }

    fn fps(ms: f64) -> f64 {
        if ms > 0.0 { 1000.0 / ms } else { f64::INFINITY }
    }

    pub fn run() -> Result<()> {
        let options = Options::parse()?;
        let mut gpu = Gpu::new()?;
        let scene = build(&mut gpu, &options)?;
        println!("sampler feedback probe on {}", gpu.adapter);
        println!(
            "{} textures of {}² RGBA8 ({} levels), {}×{}, mip regions of {}², {} frames a mode, {}",
            options.textures,
            options.size,
            options.levels(),
            options.width,
            options.height,
            options.region,
            options.frames,
            match options.every_pixel {
                true => "every pixel writing feedback",
                false => "one pixel in sixteen writing feedback",
            },
        );
        // Warm up, then each mode in turn, interleaved frame by frame so a busy machine slows
        // all of them alike.
        for i in 0..16 {
            frame(&mut gpu, &scene, &options, 3, i, 1.0)?;
        }
        let modes = [0u32, PORTABLE, SAMPLER_FEEDBACK];
        let mut draw = [Vec::new(), Vec::new(), Vec::new()];
        let mut after = [Vec::new(), Vec::new(), Vec::new()];
        let mut cpu = [Vec::new(), Vec::new(), Vec::new()];
        for i in 0..options.frames {
            for (m, &mode) in modes.iter().enumerate() {
                let f = frame(&mut gpu, &scene, &options, mode, i, 1.0)?;
                draw[m].push(f.draw_ms);
                after[m].push(f.after_ms);
                cpu[m].push(f.cpu_ms);
            }
        }
        let draw: Vec<f64> = draw.iter_mut().map(|v| trimmed_mean(v)).collect();
        let after: Vec<f64> = after.iter_mut().map(|v| trimmed_mean(v)).collect();
        let cpu: Vec<f64> = cpu.iter_mut().map(|v| trimmed_mean(v)).collect();
        let portable = draw[1] - draw[0] + after[1];
        let sampler = draw[2] - draw[0] + after[2];
        println!();
        println!("GPU, the draw:");
        for (m, name) in ["plain", "portable", "sampler feedback"].iter().enumerate() {
            println!(
                "  {name:<17} {:.3} ms ({:.0} fps), then {:.3} ms of feedback work after it",
                draw[m],
                fps(draw[m]),
                after[m]
            );
        }
        println!(
            "GPU, feedback's cost over the plain draw: portable {portable:.3} ms, sampler \
             feedback {sampler:.3} ms (at 60 fps, {:.2}% and {:.2}% of a 16.67 ms frame)",
            portable / 16.667 * 100.0,
            sampler / 16.667 * 100.0
        );
        println!(
            "CPU, recording the feedback's commands and reading its answer: portable {:.3} ms, \
             sampler feedback {:.3} ms",
            cpu[1], cpu[2]
        );

        // Agreement: both in one pass, every pixel, swept over scales so every level of every
        // texture is the finest one asked for on some frame.
        let mut agree = 0u64;
        let mut compared = 0u64;
        let mut finer = 0u64;
        let mut coarser = 0u64;
        let mut margined_coarser = 0u64;
        let sweep = options.frames.max(64);
        let both = Options {
            every_pixel: true,
            ..options
        };
        for i in 0..sweep {
            let scale = 2f32.powf(-4.0 + 8.0 * i as f32 / (sweep - 1) as f32);
            let f = frame(
                &mut gpu,
                &scene,
                &both,
                PORTABLE | SAMPLER_FEEDBACK,
                i,
                scale,
            )?;
            for ((p, s), m) in f.portable.iter().zip(&f.sampler).zip(&f.margined) {
                if let (Some(m), Some(s)) = (m, s)
                    && m > s
                {
                    margined_coarser += 1;
                }
                if let (Some(p), Some(s)) = (p, s) {
                    compared += 1;
                    match p.cmp(s) {
                        std::cmp::Ordering::Equal => agree += 1,
                        std::cmp::Ordering::Less => finer += 1,
                        std::cmp::Ordering::Greater => coarser += 1,
                    }
                }
            }
        }
        let agreement = agree as f64 / compared.max(1) as f64 * 100.0;
        println!(
            "Agreement over {compared} texture-frames: the same level {agreement:.2}%, the \
             portable pass finer {finer}, coarser {coarser}; with the engine's quarter-level \
             margin, coarser than the sampler in {margined_coarser}"
        );

        let saving = portable - sampler;
        let gpu_ok = saving >= 0.15 || (portable > 0.0 && saving / portable >= 0.30);
        let cpu_ok = cpu[2] - cpu[1] <= 0.1;
        let mips_ok = agreement >= 99.0;
        println!();
        println!(
            "The bar (ADR 0068): GPU at least 0.15 ms or 30% cheaper -- {}; CPU at most 0.1 ms \
             more -- {}; the same mip for at least 99% -- {}.",
            match gpu_ok {
                true => format!("met ({saving:.3} ms saved)"),
                false => format!("not met ({saving:.3} ms saved)"),
            },
            match cpu_ok {
                true => format!("met (+{:.3} ms)", cpu[2] - cpu[1]),
                false => format!("not met (+{:.3} ms)", cpu[2] - cpu[1]),
            },
            match mips_ok {
                true => "met",
                false => "not met",
            },
        );
        println!(
            "Decision: {}",
            match gpu_ok && cpu_ok && mips_ok {
                true => "keep sampler feedback as the D3D12 accelerator",
                false => "drop sampler feedback; the portable pass stays on every backend",
            }
        );
        let _ = (&scene.textures, &scene.target);
        Ok(())
    }
}

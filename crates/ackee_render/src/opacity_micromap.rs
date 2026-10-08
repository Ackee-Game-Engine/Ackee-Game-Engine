//! Opacity micromaps in the ray scene (Phase 28h, [ADR 0033](../../../docs/adr/0033-ray-scene.md),
//! *Amendment: opacity micromaps*).
//!
//! A masked mesh's BLAS is built with the micromap its material's alpha was baked into
//! ([`ackee_geometry::micromap`]): the traversal commits a hit on an opaque micro-triangle and
//! passes through a transparent one by itself, and only the unknown ones reach the alpha test
//! in `common/ray_scene.wgsl` as candidates. The reflections, the dynamic probes' rays and the
//! shadow rays at their hits all trace through it, with no change to the shaders on Vulkan.
//!
//! What is here:
//!
//! - **Asking for it** ([`allow_opacity_micromaps`], `ACKEE_OPACITY_MICROMAPS=on|off`), as RTX
//!   Mega Geometry and DLSS are asked for: on Vulkan the device is made with
//!   `VK_EXT_opacity_micromap` (through `vulkan_device.rs`), so a renderer that did not
//!   ask — a test, a screenshot, a parity run — is made exactly as before. The windowed player
//!   asks.
//! - **The binding** ([`OpacityMicromapBinding`]): a mesh's micromap and the material it was
//!   baked for. The ray scene uses it only for an instance whose material is still that one —
//!   the same base colour map at the same size, cutoff, alpha and UV set — and builds the
//!   ordinary masked BLAS for every other.
//! - **The builds** (`Micromaps`): on Vulkan a `VkMicromapEXT` per mesh, built once, and the
//!   mesh's BLAS built over it with raw Vulkan into a `wgpu::Blas` made large enough for it,
//!   then marked built so the TLAS wgpu builds can name it; on D3D12 the same through the raw
//!   command list (28e) and DXR 1.2's micromap geometry.
//!
//! Where none of that is possible — another GPU, the Downlevel tier, a device that was not
//! asked, the setting off — the masked BLAS and the shader's alpha test do it all, which is
//! also the reference the tests hold the micromaps to.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ackee_core::Handle;
use ackee_geometry::micromap::{MaterialKey, OpacityMicromap};

use crate::renderer::{GpuMesh, GpuTexture, Material};
use crate::shared_pool::PoolSnapshot;

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets renderers created from now on build opacity micromaps where the device has them
/// (`true`), or makes them as if it had not (`false`, the default). Read when a renderer's
/// device is made. `ACKEE_OPACITY_MICROMAPS=on` asks for any process and
/// `ACKEE_OPACITY_MICROMAPS=off` refuses whatever was asked.
///
/// Off by default for the reason RTX Mega Geometry is: on Vulkan the device is made differently
/// when it is on, and a renderer that did not ask must be made the same way on every machine.
pub fn allow_opacity_micromaps(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Relaxed);
}

/// Whether a renderer made now should use opacity micromaps where it can.
pub(crate) fn asked_for() -> bool {
    match std::env::var("ACKEE_OPACITY_MICROMAPS")
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
    {
        Ok("off" | "0" | "false") => false,
        Ok("on" | "1" | "true") => true,
        _ => ALLOWED.load(Ordering::Relaxed),
    }
}

/// Whether `ACKEE_OPACITY_MICROMAPS` refuses them outright.
pub(crate) fn forced_off() -> bool {
    std::env::var("ACKEE_OPACITY_MICROMAPS")
        .is_ok_and(|value| matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "false"))
}

/// Whether `device` builds opacity micromaps: on Vulkan, made with `VK_EXT_opacity_micromap`
/// ([`crate::vulkan_device`]); on D3D12, raytracing tier 1.2 and ray queries compiled for
/// Shader Model 6.9.
pub(crate) fn device_supports(device: &wgpu::Device) -> Result<(), String> {
    #[cfg(windows)]
    {
        match device.adapter_info().backend {
            wgpu::Backend::Vulkan => match crate::vulkan_device::has_micromaps(device) {
                true => Ok(()),
                false => Err(
                    "the Vulkan device was made without VK_EXT_opacity_micromap (the driver does \
                     not offer it)"
                        .into(),
                ),
            },
            wgpu::Backend::Dx12 => dx12::supports(device),
            other => Err(format!("the {other:?} backend has no opacity micromaps")),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = device;
        Err("opacity micromaps are only reached on Windows for now".into())
    }
}

/// A masked mesh's opacity micromap and the material it was baked for
/// ([`crate::Renderer::set_opacity_micromap`]).
#[derive(Debug, Clone)]
pub struct OpacityMicromapBinding {
    pub micromap: Arc<OpacityMicromap>,
    /// The base colour map the bake read, as uploaded; `None` where the material has no map.
    pub texture: Option<Handle<GpuTexture>>,
    /// The alpha test's inputs as the bake read them.
    pub key: MaterialKey,
}

impl OpacityMicromapBinding {
    /// Whether an instance drawn with `material` may trace through the micromap: the material
    /// is masked with the cutoff, alpha and UV set the bake used, and its base colour map is
    /// the texture the bake read, uploaded at the size and with the levels it read it at — so
    /// the shader samples the very level the bake did. Anything else traces the masked BLAS.
    pub(crate) fn matches(&self, material: &Material, textures: &PoolSnapshot<GpuTexture>) -> bool {
        let desc = material.desc();
        if desc.template != crate::MaterialTemplate::Masked
            || desc.alpha_cutoff.to_bits() != self.key.cutoff.to_bits()
            || desc.base_color[3].to_bits() != self.key.base_alpha.to_bits()
        {
            return false;
        }
        match (desc.maps()[0], self.texture) {
            (None, None) => true,
            (Some(map), Some(texture)) => {
                map.texture == texture
                    && map.uv_set == self.key.uv_set
                    && textures.get(texture).is_some_and(|gpu| {
                        gpu.extent() == (self.key.width, self.key.height, self.key.levels)
                    })
            }
            _ => false,
        }
    }
}

/// What the frame's micromap builds came to ([`crate::RenderStats::opacity_micromaps`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MicromapStats {
    /// Masked meshes traced through a micromap this frame.
    pub meshes: u32,
    /// Micromaps and BLAS over them built this frame.
    pub micromaps_built: u32,
    pub blas_built: u32,
    /// Bytes held on the GPU for micromaps and their inputs.
    pub bytes: u64,
}

/// What a micromap BLAS is built from: the mesh's positions and triangles, copied when the
/// micromap is attached rather than read from the geometry arena. The triangles are the arena's
/// in the arena's order (a mesh goes into the arena as it was uploaded), so a hit's primitive
/// index names the same triangle in both; and a raw build that reads buffers of its own needs
/// nothing of wgpu's state tracking for the arena's buffers, which on D3D12 it could not have.
#[derive(Debug)]
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "read only by the Windows micromap builds")
)]
pub(crate) struct MicromapInputs {
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
}

/// A mesh's micromap as the frame holds it.
#[derive(Debug, Clone)]
pub(crate) struct AttachedMicromap {
    pub binding: OpacityMicromapBinding,
    #[cfg_attr(
        not(windows),
        expect(dead_code, reason = "read only by the Windows micromap builds")
    )]
    pub inputs: Arc<MicromapInputs>,
}

/// One BLAS a frame builds over a micromap.
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "read only by the Windows micromap builds")
)]
pub(crate) struct MicromapBlas {
    pub mesh: Handle<GpuMesh>,
    pub blas: wgpu::Blas,
    pub range: crate::geometry::ArenaRange,
}

#[cfg(windows)]
pub(crate) use backend::Micromaps;

#[cfg(not(windows))]
#[derive(Debug)]
pub(crate) enum Micromaps {}

#[cfg(not(windows))]
#[allow(dead_code)]
impl Micromaps {
    pub fn new(_: &wgpu::Device) -> Result<Self, String> {
        Err("opacity micromaps are only reached on Windows for now".into())
    }
    pub fn max_level(&self) -> u32 {
        match *self {}
    }
    pub fn prepare_mesh(
        &mut self,
        _: &wgpu::Device,
        _: Handle<GpuMesh>,
        _: &AttachedMicromap,
        _: &crate::geometry::ArenaRange,
    ) -> Result<wgpu::BlasTriangleGeometrySizeDescriptor, String> {
        match *self {}
    }
    pub fn plan(&mut self, _: Vec<MicromapBlas>) {
        match *self {}
    }
    pub fn record(&self, _: &wgpu::Device) -> Result<Option<wgpu::CommandBuffer>, String> {
        match *self {}
    }
    pub fn forget(&mut self, _: Handle<GpuMesh>) {
        match *self {}
    }
    pub fn submitted(&mut self, _: &wgpu::Queue) {
        match *self {}
    }
    pub fn stats(&self) -> MicromapStats {
        match *self {}
    }
}

#[cfg(windows)]
mod backend {
    use super::{AttachedMicromap, MicromapBlas, MicromapStats};
    use crate::geometry::ArenaRange;
    use crate::renderer::GpuMesh;
    use ackee_core::Handle;

    /// The micromaps of one device, on its backend.
    #[derive(Debug)]
    pub(crate) enum Micromaps {
        Vulkan(Box<super::vulkan::Builder>),
        Dx12(super::dx12::Builder),
    }

    impl Micromaps {
        /// The builder for `device`, where it can build micromaps: a Vulkan device made with
        /// `VK_EXT_opacity_micromap`, or a D3D12 device of raytracing tier 1.2 compiling Shader
        /// Model 6.9.
        pub fn new(device: &wgpu::Device) -> Result<Self, String> {
            match device.adapter_info().backend {
                wgpu::Backend::Vulkan => super::vulkan::Builder::new(device)
                    .map(|builder| Self::Vulkan(Box::new(builder))),
                wgpu::Backend::Dx12 => super::dx12::Builder::new(device).map(Self::Dx12),
                other => Err(format!("the {other:?} backend has no opacity micromaps")),
            }
        }

        /// The finest subdivision the device builds.
        pub fn max_level(&self) -> u32 {
            match self {
                Self::Vulkan(builder) => builder.max_level(),
                Self::Dx12(builder) => builder.max_level(),
            }
        }

        /// Makes the mesh's micromap on the device (built by the next [`Self::record`]) and
        /// returns what its BLAS is to be made with: large enough for the build with the
        /// micromap, which wgpu does not know to allow for.
        pub fn prepare_mesh(
            &mut self,
            device: &wgpu::Device,
            mesh: Handle<GpuMesh>,
            attached: &AttachedMicromap,
            range: &ArenaRange,
        ) -> Result<wgpu::BlasTriangleGeometrySizeDescriptor, String> {
            match self {
                Self::Vulkan(builder) => builder.prepare_mesh(device, mesh, attached, range),
                Self::Dx12(builder) => builder.prepare_mesh(device, mesh, attached, range),
            }
        }

        /// The BLAS this frame builds over micromaps.
        pub fn plan(&mut self, builds: Vec<MicromapBlas>) {
            match self {
                Self::Vulkan(builder) => builder.plan(builds),
                Self::Dx12(builder) => builder.plan(builds),
            }
        }

        /// This frame's micromap and BLAS builds, in a raw encoder of their own; `None` when
        /// there are none.
        pub fn record(&self, device: &wgpu::Device) -> Result<Option<wgpu::CommandBuffer>, String> {
            match self {
                Self::Vulkan(builder) => builder.record(device),
                Self::Dx12(builder) => builder.record(device),
            }
        }

        /// Lets go of the mesh's micromap once the frames using it are done.
        pub fn forget(&mut self, mesh: Handle<GpuMesh>) {
            match self {
                Self::Vulkan(builder) => builder.forget(mesh),
                Self::Dx12(builder) => builder.forget(mesh),
            }
        }

        /// After the frame's submission.
        pub fn submitted(&mut self, queue: &wgpu::Queue) {
            match self {
                Self::Vulkan(builder) => builder.submitted(queue),
                Self::Dx12(builder) => builder.submitted(queue),
            }
        }

        pub fn stats(&self) -> MicromapStats {
            match self {
                Self::Vulkan(builder) => builder.stats(),
                Self::Dx12(builder) => builder.stats(),
            }
        }
    }
}

/// The size wgpu-hal gives a BLAS made from `desc` on `device`'s backend, which is the size
/// wgpu allocates for it.
#[cfg(windows)]
fn hal_blas_size<A: wgpu::hal::Api>(
    device: &wgpu::Device,
    desc: &wgpu::BlasTriangleGeometrySizeDescriptor,
) -> Option<u64> {
    use wgpu::hal::Device as _;
    // SAFETY: the device is only asked for a size, within this call.
    let hal = unsafe { device.as_hal::<A>() }?;
    let entries = wgpu::hal::AccelerationStructureEntries::Triangles(vec![
        wgpu::hal::AccelerationStructureTriangles::<A::Buffer> {
            vertex_buffer: None,
            vertex_format: desc.vertex_format,
            first_vertex: 0,
            vertex_count: desc.vertex_count,
            vertex_stride: 0,
            indices: desc
                .index_format
                .zip(desc.index_count)
                .map(
                    |(format, count)| wgpu::hal::AccelerationStructureTriangleIndices {
                        format,
                        buffer: None,
                        offset: 0,
                        count,
                    },
                ),
            transform: None,
            flags: desc.flags,
        },
    ]);
    // SAFETY: a size query; the entries name no buffer.
    let sizes = unsafe {
        hal.get_acceleration_structure_build_sizes(
            &wgpu::hal::GetAccelerationStructureBuildSizesDescriptor {
                entries: &entries,
                flags: crate::ray_scene::BLAS_FLAGS,
            },
        )
    };
    Some(sizes.acceleration_structure_size)
}

/// A size descriptor for `range` whose BLAS wgpu makes at least `needed` bytes: the mesh's own,
/// with its index count doubled until the structure wgpu would make is large enough. Only the
/// allocation is affected; the build that goes into it is the mesh's own.
#[cfg(windows)]
fn oversized<A: wgpu::hal::Api>(
    device: &wgpu::Device,
    range: &crate::geometry::ArenaRange,
    needed: u64,
) -> Result<wgpu::BlasTriangleGeometrySizeDescriptor, String> {
    let mut desc = crate::ray_scene::blas_size(range, false);
    for _ in 0..16 {
        let size = hal_blas_size::<A>(device, &desc)
            .ok_or_else(|| "the device is not of the backend it says".to_owned())?;
        if size >= needed {
            return Ok(desc);
        }
        let count = desc.index_count.unwrap_or(0).max(3);
        desc.index_count = Some(
            count
                .checked_mul(2)
                .ok_or_else(|| "a BLAS too large to make room for its micromap".to_owned())?,
        );
    }
    Err(format!(
        "no BLAS size reaches the {needed} bytes the micromap build needs"
    ))
}

#[cfg(windows)]
mod vulkan {
    //! `VK_EXT_opacity_micromap` through raw Vulkan under wgpu-hal.

    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use ackee_core::Handle;
    use ackee_geometry::micromap::{FORMAT_4_STATE, OpacityMicromap};
    use ash::vk;

    use super::{AttachedMicromap, MicromapBlas, MicromapStats};
    use crate::geometry::ArenaRange;
    use crate::renderer::GpuMesh;
    use crate::vulkan_raw::{RawBuffer, RawContext, barrier, create_buffer, destroy_buffer};

    type Vulkan = wgpu::hal::api::Vulkan;

    /// Where micromap inputs and the build's data must start.
    const MICROMAP_ALIGNMENT: u64 = 256;

    struct Context {
        device: ash::Device,
        memory: vk::PhysicalDeviceMemoryProperties,
        address: ash::khr::buffer_device_address::Device,
        accel: ash::khr::acceleration_structure::Device,
        micromap: ash::ext::opacity_micromap::Device,
        scratch_alignment: u64,
        max_level: u32,
    }

    impl RawContext for Context {
        fn device(&self) -> &ash::Device {
            &self.device
        }
        fn memory_properties(&self) -> &vk::PhysicalDeviceMemoryProperties {
            &self.memory
        }
        fn buffer_address(&self) -> &ash::khr::buffer_device_address::Device {
            &self.address
        }
    }

    /// A mesh's micromap on the device: the micromap and the buffers it and its BLAS are
    /// built from.
    struct GpuMicromap {
        /// The bake it was made from, which a new binding is compared with.
        source: Arc<OpacityMicromap>,
        micromap: vk::MicromapEXT,
        storage: RawBuffer,
        /// Host-visible inputs: the states, the descriptors and each triangle's micromap index;
        /// and the BLAS's own, the mesh's positions and triangles.
        data: RawBuffer,
        descs: RawBuffer,
        indices: RawBuffer,
        positions: RawBuffer,
        triangles: RawBuffer,
        vertex_count: u32,
        index_count: u32,
        /// What the micromap array is built from, and what a BLAS over it is.
        histogram: Vec<vk::MicromapUsageEXT>,
        usage: Vec<vk::MicromapUsageEXT>,
        build_scratch: u64,
        /// What the BLAS build needs, from the size query with the micromap.
        blas_scratch: u64,
        built: bool,
    }

    enum Garbage {
        Micromap(vk::MicromapEXT),
        Buffer(RawBuffer),
    }

    /// This frame's builds.
    #[derive(Default)]
    struct Plan {
        micromaps: Vec<Handle<GpuMesh>>,
        blas: Vec<MicromapBlas>,
    }

    pub(crate) struct Builder {
        ctx: Context,
        device: wgpu::Device,
        meshes: HashMap<Handle<GpuMesh>, GpuMicromap>,
        scratch: Option<RawBuffer>,
        plan: Plan,
        frame: u64,
        completed: Arc<AtomicU64>,
        graveyard: Vec<(u64, Garbage)>,
        stats: MicromapStats,
    }

    // SAFETY: the raw pointers inside are the mapped host-visible input buffers, written only
    // through `&mut self` (`prepare_mesh`) before the frame that reads them is recorded;
    // `record` takes `&self` and touches no mapped memory. The frame half that owns this moves
    // between threads whole.
    unsafe impl Send for Builder {}
    // SAFETY: as above.
    unsafe impl Sync for Builder {}

    impl std::fmt::Debug for Builder {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("vulkan::Builder")
                .field("meshes", &self.meshes.len())
                .field("stats", &self.stats)
                .finish_non_exhaustive()
        }
    }

    impl Builder {
        pub fn new(device: &wgpu::Device) -> Result<Self, String> {
            // SAFETY: the handles are cloned out and used only while the builder holds the
            // device, which keeps the Vulkan device alive.
            let hal = unsafe { device.as_hal::<Vulkan>() }
                .ok_or_else(|| "the device is not a Vulkan device".to_owned())?;
            if !hal
                .enabled_device_extensions()
                .contains(&crate::vulkan_device::MICROMAP_EXTENSION)
            {
                return Err("the Vulkan device was made without VK_EXT_opacity_micromap".into());
            }
            let instance = hal.shared_instance().raw_instance().clone();
            let physical = hal.raw_physical_device();
            let raw = hal.raw_device().clone();
            // SAFETY: the physical device belongs to the instance.
            let memory = unsafe { instance.get_physical_device_memory_properties(physical) };
            let mut accel_properties =
                vk::PhysicalDeviceAccelerationStructurePropertiesKHR::default();
            let mut micromap_properties = vk::PhysicalDeviceOpacityMicromapPropertiesEXT::default();
            let mut properties = vk::PhysicalDeviceProperties2::default()
                .push_next(&mut accel_properties)
                .push_next(&mut micromap_properties);
            // SAFETY: the chain holds live structures of enabled extensions.
            unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
            let ctx = Context {
                memory,
                address: ash::khr::buffer_device_address::Device::new(&instance, &raw),
                accel: ash::khr::acceleration_structure::Device::new(&instance, &raw),
                micromap: ash::ext::opacity_micromap::Device::new(&instance, &raw),
                device: raw,
                scratch_alignment: u64::from(
                    accel_properties
                        .min_acceleration_structure_scratch_offset_alignment
                        .max(1),
                ),
                max_level: micromap_properties.max_opacity4_state_subdivision_level,
            };
            drop(hal);
            if ctx.max_level == 0 {
                return Err("the device reports no four-state micromap levels".into());
            }
            Ok(Self {
                ctx,
                device: device.clone(),
                meshes: HashMap::new(),
                scratch: None,
                plan: Plan::default(),
                frame: 1,
                completed: Arc::new(AtomicU64::new(0)),
                graveyard: Vec::new(),
                stats: MicromapStats::default(),
            })
        }

        pub fn max_level(&self) -> u32 {
            self.ctx.max_level
        }

        pub fn stats(&self) -> MicromapStats {
            self.stats
        }

        /// The mesh's micromap, made (not built) if it has none or a different one.
        fn ensure(
            &mut self,
            mesh: Handle<GpuMesh>,
            attached: &AttachedMicromap,
        ) -> Result<(), String> {
            if self
                .meshes
                .get(&mesh)
                .is_some_and(|gpu| Arc::ptr_eq(&gpu.source, &attached.binding.micromap))
            {
                return Ok(());
            }
            self.forget(mesh);
            let source = &attached.binding.micromap;
            let inputs = &attached.inputs;
            // A micromap array may not be empty; a mesh whose triangles all took special
            // indices gets one unused level-0 micromap.
            let mut descs: Vec<vk::MicromapTriangleEXT> = source
                .descs
                .iter()
                .map(|desc| vk::MicromapTriangleEXT {
                    data_offset: desc.offset,
                    subdivision_level: desc.level,
                    format: desc.format,
                })
                .collect();
            let mut data = source.data.clone();
            if descs.is_empty() {
                descs.push(vk::MicromapTriangleEXT {
                    data_offset: 0,
                    subdivision_level: 0,
                    format: FORMAT_4_STATE,
                });
                data.push(0);
            }
            let mut histogram: Vec<vk::MicromapUsageEXT> = Vec::new();
            for desc in &descs {
                match histogram
                    .iter_mut()
                    .find(|usage| usage.subdivision_level == u32::from(desc.subdivision_level))
                {
                    Some(usage) => usage.count += 1,
                    None => histogram.push(vk::MicromapUsageEXT {
                        count: 1,
                        subdivision_level: u32::from(desc.subdivision_level),
                        format: u32::from(FORMAT_4_STATE),
                    }),
                }
            }
            let usage: Vec<vk::MicromapUsageEXT> = source
                .usage()
                .into_iter()
                .map(|(level, count)| vk::MicromapUsageEXT {
                    count,
                    subdivision_level: level,
                    format: u32::from(FORMAT_4_STATE),
                })
                .collect();
            let ctx = &self.ctx;
            let sizes = {
                let info = vk::MicromapBuildInfoEXT::default()
                    .ty(vk::MicromapTypeEXT::OPACITY_MICROMAP)
                    .flags(vk::BuildMicromapFlagsEXT::PREFER_FAST_TRACE)
                    .mode(vk::BuildMicromapModeEXT::BUILD)
                    .usage_counts(&histogram);
                let mut sizes = vk::MicromapBuildSizesInfoEXT::default();
                // SAFETY: a size query on a live device, the usage counts alive for the call.
                unsafe {
                    (ctx.micromap.fp().get_micromap_build_sizes_ext)(
                        ctx.device.handle(),
                        vk::AccelerationStructureBuildTypeKHR::DEVICE,
                        &info,
                        &mut sizes,
                    )
                };
                sizes
            };
            let input = vk::BufferUsageFlags::MICROMAP_BUILD_INPUT_READ_ONLY_EXT;
            let mut made: Vec<RawBuffer> = Vec::new();
            let mut make = |size: u64, usage: vk::BufferUsageFlags, host: bool| {
                let buffer = create_buffer(ctx, size, MICROMAP_ALIGNMENT, usage, host)?;
                made.push(buffer);
                Ok::<RawBuffer, String>(buffer)
            };
            let made_all = (|| {
                let storage = make(
                    sizes.micromap_size,
                    vk::BufferUsageFlags::MICROMAP_STORAGE_EXT,
                    false,
                )?;
                let blas_input =
                    vk::BufferUsageFlags::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
                let data_buffer = make(data.len() as u64, input, true)?;
                let descs_buffer = make((descs.len() * 8) as u64, input, true)?;
                let indices = make((source.indices.len() * 4) as u64, blas_input, true)?;
                let positions = make((inputs.positions.len() * 12) as u64, blas_input, true)?;
                let triangles = make((inputs.indices.len() * 4) as u64, blas_input, true)?;
                Ok::<_, String>((
                    storage,
                    data_buffer,
                    descs_buffer,
                    indices,
                    positions,
                    triangles,
                ))
            })();
            let (storage, data_buffer, descs_buffer, indices, positions, triangles) = match made_all
            {
                Ok(buffers) => buffers,
                Err(error) => {
                    for buffer in &made {
                        destroy_buffer(ctx, buffer);
                    }
                    return Err(error);
                }
            };
            write_at(&data_buffer, MICROMAP_ALIGNMENT, &data);
            write_at(&descs_buffer, MICROMAP_ALIGNMENT, &desc_bytes(&descs));
            write_at(
                &indices,
                MICROMAP_ALIGNMENT,
                bytemuck::cast_slice(&source.indices),
            );
            write_at(
                &positions,
                MICROMAP_ALIGNMENT,
                bytemuck::cast_slice(&inputs.positions),
            );
            write_at(
                &triangles,
                MICROMAP_ALIGNMENT,
                bytemuck::cast_slice(&inputs.indices),
            );
            let create = vk::MicromapCreateInfoEXT::default()
                .buffer(storage.buffer)
                .offset(0)
                .size(sizes.micromap_size)
                .ty(vk::MicromapTypeEXT::OPACITY_MICROMAP);
            let mut micromap = vk::MicromapEXT::null();
            // SAFETY: the storage buffer was made with MICROMAP_STORAGE for at least this size.
            let result = unsafe {
                (ctx.micromap.fp().create_micromap_ext)(
                    ctx.device.handle(),
                    &create,
                    std::ptr::null(),
                    &mut micromap,
                )
            };
            if result != vk::Result::SUCCESS {
                for buffer in &made {
                    destroy_buffer(ctx, buffer);
                }
                return Err(format!("vkCreateMicromapEXT: {result}"));
            }
            self.meshes.insert(
                mesh,
                GpuMicromap {
                    source: Arc::clone(source),
                    micromap,
                    storage,
                    data: data_buffer,
                    descs: descs_buffer,
                    indices,
                    positions,
                    triangles,
                    vertex_count: inputs.positions.len() as u32,
                    index_count: inputs.indices.len() as u32,
                    histogram,
                    usage,
                    build_scratch: sizes.build_scratch_size,
                    blas_scratch: 0,
                    built: false,
                },
            );
            Ok(())
        }

        /// The geometry of the mesh's BLAS with its micromap.
        fn geometry<'a>(
            &self,
            gpu: &'a GpuMicromap,
            linkage: &'a mut vk::AccelerationStructureTrianglesOpacityMicromapEXT<'a>,
        ) -> vk::AccelerationStructureGeometryKHR<'a> {
            *linkage = vk::AccelerationStructureTrianglesOpacityMicromapEXT::default()
                .index_type(vk::IndexType::UINT32)
                .index_buffer(vk::DeviceOrHostAddressConstKHR {
                    device_address: gpu.indices.aligned(MICROMAP_ALIGNMENT),
                })
                .index_stride(4)
                .base_triangle(0)
                .usage_counts(&gpu.usage)
                .micromap(gpu.micromap);
            let triangles = vk::AccelerationStructureGeometryTrianglesDataKHR::default()
                .vertex_format(vk::Format::R32G32B32_SFLOAT)
                .vertex_data(vk::DeviceOrHostAddressConstKHR {
                    device_address: gpu.positions.aligned(MICROMAP_ALIGNMENT),
                })
                .vertex_stride(12)
                // As wgpu-hal writes it.
                .max_vertex(gpu.vertex_count)
                .index_type(vk::IndexType::UINT32)
                .index_data(vk::DeviceOrHostAddressConstKHR {
                    device_address: gpu.triangles.aligned(MICROMAP_ALIGNMENT),
                })
                .push_next(linkage);
            // Not opaque: the micromap's unknown micro-triangles are candidates, as every
            // triangle of a masked material was.
            vk::AccelerationStructureGeometryKHR::default()
                .geometry_type(vk::GeometryTypeKHR::TRIANGLES)
                .geometry(vk::AccelerationStructureGeometryDataKHR { triangles })
        }

        pub fn prepare_mesh(
            &mut self,
            device: &wgpu::Device,
            mesh: Handle<GpuMesh>,
            attached: &AttachedMicromap,
            range: &ArenaRange,
        ) -> Result<wgpu::BlasTriangleGeometrySizeDescriptor, String> {
            self.collect();
            self.ensure(mesh, attached)?;
            let gpu = &self.meshes[&mesh];
            if gpu.vertex_count != range.vertex_count || gpu.index_count != range.index_count {
                return Err("the micromap's mesh is not the mesh in the arena".into());
            }
            let mut linkage = vk::AccelerationStructureTrianglesOpacityMicromapEXT::default();
            let geometries = [self.geometry(gpu, &mut linkage)];
            let info = vk::AccelerationStructureBuildGeometryInfoKHR::default()
                .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
                .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                .geometries(&geometries);
            let mut sizes = vk::AccelerationStructureBuildSizesInfoKHR::default();
            // SAFETY: a size query; the chained linkage and its usage counts outlive the call.
            unsafe {
                self.ctx.accel.get_acceleration_structure_build_sizes(
                    vk::AccelerationStructureBuildTypeKHR::DEVICE,
                    &info,
                    &[range.index_count / 3],
                    &mut sizes,
                )
            };
            let needed = sizes.acceleration_structure_size;
            let scratch = sizes.build_scratch_size;
            if let Some(gpu) = self.meshes.get_mut(&mesh) {
                gpu.blas_scratch = scratch;
            }
            super::oversized::<Vulkan>(device, range, needed)
        }

        pub fn plan(&mut self, builds: Vec<MicromapBlas>) {
            self.collect();
            let mut micromaps = Vec::new();
            for build in &builds {
                if let Some(gpu) = self.meshes.get_mut(&build.mesh)
                    && !gpu.built
                    && !micromaps.contains(&build.mesh)
                {
                    // Built by this frame's record; a frame that never submits it leaves a
                    // BLAS naming an unbuilt micromap, which the ray scene's own `built` flags
                    // share (they are set in `prepare` too).
                    gpu.built = true;
                    micromaps.push(build.mesh);
                }
            }
            let align = self.ctx.scratch_alignment;
            let micromap_scratch: u64 = micromaps
                .iter()
                .map(|mesh| self.meshes[mesh].build_scratch.next_multiple_of(align))
                .sum();
            let blas_scratch: u64 = builds
                .iter()
                .filter_map(|build| self.meshes.get(&build.mesh))
                .map(|gpu| gpu.blas_scratch.next_multiple_of(align))
                .sum();
            let scratch = micromap_scratch.max(blas_scratch);
            if scratch > 0
                && self
                    .scratch
                    .is_none_or(|buffer| buffer.size < scratch + align)
            {
                if let Some(old) = self.scratch.take() {
                    self.graveyard.push((self.frame, Garbage::Buffer(old)));
                }
                match create_buffer(
                    &self.ctx,
                    scratch.next_power_of_two(),
                    align,
                    vk::BufferUsageFlags::STORAGE_BUFFER,
                    false,
                ) {
                    Ok(buffer) => self.scratch = Some(buffer),
                    Err(error) => {
                        tracing::error!(%error, "opacity micromaps have no scratch");
                    }
                }
            }
            self.stats.micromaps_built = micromaps.len() as u32;
            self.stats.blas_built = builds.len() as u32;
            self.stats.bytes = self
                .meshes
                .values()
                .map(|gpu| {
                    gpu.storage.size
                        + gpu.data.size
                        + gpu.descs.size
                        + gpu.indices.size
                        + gpu.positions.size
                        + gpu.triangles.size
                })
                .sum();
            self.plan = Plan {
                micromaps,
                blas: builds,
            };
        }

        pub fn record(&self, device: &wgpu::Device) -> Result<Option<wgpu::CommandBuffer>, String> {
            if self.plan.blas.is_empty() && self.plan.micromaps.is_empty() {
                return Ok(None);
            }
            let scratch = self
                .scratch
                .as_ref()
                .ok_or_else(|| "opacity micromaps have no scratch".to_owned())?;
            let ctx = &self.ctx;
            let align = ctx.scratch_alignment;
            let base = scratch.aligned(align);
            // The micromaps first, each with a span of the scratch of its own.
            let mut offset = 0;
            let micromap_infos: Vec<vk::MicromapBuildInfoEXT<'_>> = self
                .plan
                .micromaps
                .iter()
                .map(|mesh| {
                    let gpu = &self.meshes[mesh];
                    let info = vk::MicromapBuildInfoEXT::default()
                        .ty(vk::MicromapTypeEXT::OPACITY_MICROMAP)
                        .flags(vk::BuildMicromapFlagsEXT::PREFER_FAST_TRACE)
                        .mode(vk::BuildMicromapModeEXT::BUILD)
                        .dst_micromap(gpu.micromap)
                        .usage_counts(&gpu.histogram)
                        .data(vk::DeviceOrHostAddressConstKHR {
                            device_address: gpu.data.aligned(MICROMAP_ALIGNMENT),
                        })
                        .scratch_data(vk::DeviceOrHostAddressKHR {
                            device_address: base + offset,
                        })
                        .triangle_array(vk::DeviceOrHostAddressConstKHR {
                            device_address: gpu.descs.aligned(MICROMAP_ALIGNMENT),
                        })
                        .triangle_array_stride(8);
                    offset += gpu.build_scratch.next_multiple_of(align);
                    info
                })
                .collect();
            // Then the BLAS, the scratch used again from its start after the barrier.
            let mut linkages: Vec<vk::AccelerationStructureTrianglesOpacityMicromapEXT<'_>> = self
                .plan
                .blas
                .iter()
                .map(|_| vk::AccelerationStructureTrianglesOpacityMicromapEXT::default())
                .collect();
            let mut geometries: Vec<[vk::AccelerationStructureGeometryKHR<'_>; 1]> = Vec::new();
            for (build, linkage) in self.plan.blas.iter().zip(linkages.iter_mut()) {
                let gpu = self
                    .meshes
                    .get(&build.mesh)
                    .ok_or_else(|| "a micromap BLAS without its micromap".to_owned())?;
                geometries.push([self.geometry(gpu, linkage)]);
            }
            let mut blas_handles = Vec::with_capacity(self.plan.blas.len());
            for build in &self.plan.blas {
                let mut blas = build.blas.clone();
                // SAFETY: the handle is read and used only by this frame's recording, while
                // the plan keeps the BLAS.
                let handle = unsafe { blas.as_hal::<Vulkan>() }.map(|hal| {
                    // SAFETY: the handle is not destroyed here.
                    unsafe { hal.raw_handle() }
                });
                blas_handles
                    .push(handle.ok_or_else(|| "the BLAS is not a Vulkan BLAS".to_owned())?);
            }
            let mut offset = 0;
            let mut blas_infos = Vec::with_capacity(self.plan.blas.len());
            let mut ranges = Vec::with_capacity(self.plan.blas.len());
            for ((build, geometry), handle) in
                self.plan.blas.iter().zip(&geometries).zip(&blas_handles)
            {
                let gpu = &self.meshes[&build.mesh];
                blas_infos.push(
                    vk::AccelerationStructureBuildGeometryInfoKHR::default()
                        .ty(vk::AccelerationStructureTypeKHR::BOTTOM_LEVEL)
                        .flags(vk::BuildAccelerationStructureFlagsKHR::PREFER_FAST_TRACE)
                        .mode(vk::BuildAccelerationStructureModeKHR::BUILD)
                        .geometries(geometry)
                        .dst_acceleration_structure(*handle)
                        .scratch_data(vk::DeviceOrHostAddressKHR {
                            device_address: base + offset,
                        }),
                );
                offset += gpu.blas_scratch.next_multiple_of(align);
                ranges.push([vk::AccelerationStructureBuildRangeInfoKHR::default()
                    .primitive_count(build.range.index_count / 3)]);
            }
            let range_refs: Vec<&[vk::AccelerationStructureBuildRangeInfoKHR]> =
                ranges.iter().map(|range| range.as_slice()).collect();

            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee opacity micromaps"),
            });
            let record = |cmd: vk::CommandBuffer| {
                // The queue's writes and the frame's earlier passes before the builds read.
                barrier(ctx, cmd);
                if !micromap_infos.is_empty() {
                    // SAFETY: every address is a live buffer of the size and usage the build
                    // reads or writes; the usage counts live as long as the infos.
                    unsafe {
                        (ctx.micromap.fp().cmd_build_micromaps_ext)(
                            cmd,
                            micromap_infos.len() as u32,
                            micromap_infos.as_ptr(),
                        )
                    };
                    barrier(ctx, cmd);
                }
                if !blas_infos.is_empty() {
                    // SAFETY: the destinations are wgpu's BLAS, made large enough for these
                    // builds (`prepare_mesh`); the micromaps they name were built above or in
                    // an earlier frame, and their inputs are the builder's own.
                    unsafe {
                        ctx.accel
                            .cmd_build_acceleration_structures(cmd, &blas_infos, &range_refs)
                    };
                    barrier(ctx, cmd);
                }
            };
            // SAFETY: the encoder is fresh and used only raw; the commands name objects that
            // live until the frame is done (micromaps and their buffers go to the graveyard).
            let recorded = unsafe {
                encoder
                    .as_hal_mut::<Vulkan, _, _>(|encoder| encoder.map(|e| record(e.raw_handle())))
            };
            recorded.ok_or_else(|| "the encoder is not a Vulkan encoder".to_owned())?;
            // SAFETY: every BLAS was built in this encoder.
            unsafe {
                encoder.mark_acceleration_structures_built(
                    self.plan.blas.iter().map(|build| &build.blas),
                    std::iter::empty(),
                )
            };
            Ok(Some(encoder.finish()))
        }

        pub fn forget(&mut self, mesh: Handle<GpuMesh>) {
            if let Some(gpu) = self.meshes.remove(&mesh) {
                let frame = self.frame;
                self.graveyard
                    .push((frame, Garbage::Micromap(gpu.micromap)));
                for buffer in [
                    gpu.storage,
                    gpu.data,
                    gpu.descs,
                    gpu.indices,
                    gpu.positions,
                    gpu.triangles,
                ] {
                    self.graveyard.push((frame, Garbage::Buffer(buffer)));
                }
            }
        }

        pub fn submitted(&mut self, queue: &wgpu::Queue) {
            self.plan = Plan::default();
            let frame = self.frame;
            let completed = Arc::clone(&self.completed);
            queue.on_submitted_work_done(move || {
                completed.fetch_max(frame, Ordering::AcqRel);
            });
            self.frame += 1;
        }

        /// Destroys what finished frames held.
        fn collect(&mut self) {
            let completed = self.completed.load(Ordering::Acquire);
            let ctx = &self.ctx;
            self.graveyard.retain(|(frame, garbage)| {
                if *frame > completed {
                    return true;
                }
                destroy(ctx, garbage);
                false
            });
        }
    }

    fn destroy(ctx: &Context, garbage: &Garbage) {
        match garbage {
            Garbage::Buffer(buffer) => destroy_buffer(ctx, buffer),
            // SAFETY: every frame that used the micromap has finished, and it is destroyed
            // once, before its storage buffer (both are in the same frame's garbage, in order).
            Garbage::Micromap(micromap) => unsafe {
                (ctx.micromap.fp().destroy_micromap_ext)(
                    ctx.device.handle(),
                    *micromap,
                    std::ptr::null(),
                )
            },
        }
    }

    impl Drop for Builder {
        fn drop(&mut self) {
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
            let meshes: Vec<Handle<GpuMesh>> = self.meshes.keys().copied().collect();
            for mesh in meshes {
                self.forget(mesh);
            }
            if let Some(scratch) = self.scratch.take() {
                self.graveyard.push((0, Garbage::Buffer(scratch)));
            }
            for (_, garbage) in self.graveyard.drain(..) {
                destroy(&self.ctx, &garbage);
            }
        }
    }

    fn write_at(buffer: &RawBuffer, alignment: u64, bytes: &[u8]) {
        let skip = (buffer.aligned(alignment) - buffer.address) as usize;
        let mut padded = vec![0u8; skip];
        padded.extend_from_slice(bytes);
        buffer.write(&padded);
    }

    /// The descriptors as the build reads them: `VkMicromapTriangleEXT`, 8 bytes each.
    fn desc_bytes(descs: &[vk::MicromapTriangleEXT]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(descs.len() * 8);
        for desc in descs {
            bytes.extend_from_slice(&desc.data_offset.to_le_bytes());
            bytes.extend_from_slice(&desc.subdivision_level.to_le_bytes());
            bytes.extend_from_slice(&desc.format.to_le_bytes());
        }
        bytes
    }
}

#[cfg(windows)]
mod dx12 {
    //! DXR 1.2's opacity micromaps through the raw D3D12 command list (28e) and the patched
    //! wgpu-hal's acceleration-structure resource. The structures the `windows` crate does not
    //! have yet are written out here from DirectX-Headers (MIT), `d3d12.h` of Agility SDK 1.619.

    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use ackee_core::Handle;
    use ackee_geometry::micromap::{FORMAT_4_STATE, OpacityMicromap};
    use windows::Win32::Graphics::Direct3D12 as d3d12;
    use windows::Win32::Graphics::Dxgi::Common as dxgi;
    use windows::core::Interface;

    use super::{AttachedMicromap, MicromapBlas, MicromapStats};
    use crate::renderer::GpuMesh;

    type Dx12 = wgpu::hal::api::Dx12;

    /// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_OPACITY_MICROMAP_ARRAY`.
    const TYPE_OPACITY_MICROMAP_ARRAY: i32 = 2;
    /// `D3D12_RAYTRACING_GEOMETRY_TYPE_OMM_TRIANGLES`.
    const GEOMETRY_TYPE_OMM_TRIANGLES: i32 = 2;
    /// `D3D12_RAYTRACING_TIER_1_2`.
    const RAYTRACING_TIER_1_2: i32 = 12;
    /// Where every buffer here starts: the acceleration-structure and micromap-array alignments
    /// (256 and 128) and the input alignments, at once.
    const ALIGNMENT: u64 = 256;
    /// Levels DXR 1.2 allows a four-state micromap.
    const MAX_LEVEL: u32 = 12;

    /// `D3D12_RAYTRACING_OPACITY_MICROMAP_HISTOGRAM_ENTRY`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy)]
    struct HistogramEntry {
        count: u32,
        subdivision_level: u32,
        format: u32,
    }

    /// `D3D12_RAYTRACING_OPACITY_MICROMAP_ARRAY_DESC`.
    #[repr(C)]
    struct ArrayDesc {
        num_histogram_entries: u32,
        histogram: *const HistogramEntry,
        input_buffer: u64,
        per_omm_descs: d3d12::D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE,
    }

    /// `D3D12_RAYTRACING_GEOMETRY_OMM_LINKAGE_DESC`.
    #[repr(C)]
    struct LinkageDesc {
        index_buffer: d3d12::D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE,
        index_format: dxgi::DXGI_FORMAT,
        base_location: u32,
        array: u64,
    }

    /// `D3D12_RAYTRACING_GEOMETRY_DESC` with its union as `OmmTriangles`
    /// (`D3D12_RAYTRACING_GEOMETRY_OMM_TRIANGLES_DESC`: two pointers), padded to the union's
    /// size so an array of these is an array of the `windows` crate's.
    #[repr(C)]
    struct OmmGeometryDesc {
        ty: i32,
        flags: i32,
        triangles: *const d3d12::D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC,
        linkage: *const LinkageDesc,
        _rest: [u64; 4],
    }

    const _: () = {
        assert!(size_of::<HistogramEntry>() == 12);
        assert!(size_of::<ArrayDesc>() == 40);
        assert!(size_of::<LinkageDesc>() == 32);
        assert!(size_of::<OmmGeometryDesc>() == size_of::<d3d12::D3D12_RAYTRACING_GEOMETRY_DESC>());
    };

    /// A committed buffer: upload (written by the CPU, read by builds) or default (written by
    /// builds).
    struct Resource {
        resource: d3d12::ID3D12Resource,
        size: u64,
        address: u64,
    }

    impl Resource {
        fn new(
            device: &d3d12::ID3D12Device,
            size: u64,
            upload: bool,
            state: d3d12::D3D12_RESOURCE_STATES,
        ) -> Result<Self, String> {
            let size = size.max(ALIGNMENT).next_multiple_of(ALIGNMENT);
            let heap = d3d12::D3D12_HEAP_PROPERTIES {
                Type: match upload {
                    true => d3d12::D3D12_HEAP_TYPE_UPLOAD,
                    false => d3d12::D3D12_HEAP_TYPE_DEFAULT,
                },
                ..Default::default()
            };
            let desc = d3d12::D3D12_RESOURCE_DESC {
                Dimension: d3d12::D3D12_RESOURCE_DIMENSION_BUFFER,
                Alignment: 0,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: dxgi::DXGI_FORMAT_UNKNOWN,
                SampleDesc: dxgi::DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: d3d12::D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: match upload {
                    true => d3d12::D3D12_RESOURCE_FLAG_NONE,
                    false => d3d12::D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                },
            };
            let mut resource: Option<d3d12::ID3D12Resource> = None;
            // SAFETY: a plain committed buffer on a live device.
            unsafe {
                device.CreateCommittedResource(
                    &heap,
                    d3d12::D3D12_HEAP_FLAG_NONE,
                    &desc,
                    state,
                    None,
                    &mut resource,
                )
            }
            .map_err(|error| format!("CreateCommittedResource({size}): {error}"))?;
            let resource =
                resource.ok_or_else(|| "CreateCommittedResource gave nothing".to_owned())?;
            // SAFETY: a buffer of this device.
            let address = unsafe { resource.GetGPUVirtualAddress() };
            Ok(Self {
                resource,
                size,
                address,
            })
        }

        fn upload(device: &d3d12::ID3D12Device, bytes: &[u8]) -> Result<Self, String> {
            let buffer = Self::new(
                device,
                bytes.len() as u64,
                true,
                d3d12::D3D12_RESOURCE_STATE_GENERIC_READ,
            )?;
            let mut mapped = std::ptr::null_mut();
            // SAFETY: an upload buffer, mapped whole, written within its size and unmapped.
            unsafe {
                buffer
                    .resource
                    .Map(0, None, Some(&mut mapped))
                    .map_err(|error| format!("Map: {error}"))?;
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast::<u8>(), bytes.len());
                buffer.resource.Unmap(0, None);
            }
            Ok(buffer)
        }
    }

    struct GpuMicromap {
        source: Arc<OpacityMicromap>,
        /// The micromap array, and the build's inputs.
        array: Resource,
        data: Resource,
        descs: Resource,
        histogram: Vec<HistogramEntry>,
        array_scratch: u64,
        /// The BLAS's inputs: positions, triangles and each triangle's micromap index.
        positions: Resource,
        triangles: Resource,
        indices: Resource,
        vertex_count: u32,
        index_count: u32,
        blas_scratch: u64,
        built: bool,
    }

    #[derive(Default)]
    struct Plan {
        micromaps: Vec<Handle<GpuMesh>>,
        blas: Vec<MicromapBlas>,
    }

    pub(crate) struct Builder {
        device: d3d12::ID3D12Device5,
        wgpu_device: wgpu::Device,
        meshes: HashMap<Handle<GpuMesh>, GpuMicromap>,
        scratch: Option<Resource>,
        plan: Plan,
        frame: u64,
        completed: Arc<AtomicU64>,
        graveyard: Vec<(u64, Vec<Resource>)>,
        stats: MicromapStats,
    }

    // SAFETY: COM interfaces of a free-threaded device; the builder is owned by the frame half,
    // which moves between threads whole, and `record` takes `&self` and writes nothing.
    unsafe impl Send for Builder {}
    // SAFETY: as above.
    unsafe impl Sync for Builder {}

    impl std::fmt::Debug for Builder {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("dx12::Builder")
                .field("meshes", &self.meshes.len())
                .field("stats", &self.stats)
                .finish_non_exhaustive()
        }
    }

    /// Whether `device` can build and trace micromaps: raytracing tier 1.2, and shaders compiled
    /// for Shader Model 6.9, whose ray queries are declared to allow them (the patched naga).
    pub(crate) fn supports(device: &wgpu::Device) -> Result<(), String> {
        // SAFETY: the device is only queried, within this call.
        let hal = unsafe { device.as_hal::<Dx12>() }
            .ok_or_else(|| "the device is not a D3D12 device".to_owned())?;
        let raw = hal.raw_device();
        let mut options5 = d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
        // SAFETY: the structure is the one the feature names, of its size.
        unsafe {
            raw.CheckFeatureSupport(
                d3d12::D3D12_FEATURE_D3D12_OPTIONS5,
                (&raw mut options5).cast(),
                size_of::<d3d12::D3D12_FEATURE_DATA_D3D12_OPTIONS5>() as u32,
            )
        }
        .map_err(|error| format!("CheckFeatureSupport: {error}"))?;
        if options5.RaytracingTier.0 < RAYTRACING_TIER_1_2 {
            return Err(format!(
                "the D3D12 device is of raytracing tier {}.{}, and micromaps need 1.2 (the Agility SDK 1.619 or later)",
                options5.RaytracingTier.0 / 10,
                options5.RaytracingTier.0 % 10
            ));
        }
        if !hal.ray_query_allows_opacity_micromaps() {
            return Err(
                "the D3D12 device compiles below Shader Model 6.9, whose ray queries may allow \
                 micromaps (DXC 1.9 and the Agility SDK 1.619)"
                    .into(),
            );
        }
        Ok(())
    }

    impl Builder {
        pub fn new(device: &wgpu::Device) -> Result<Self, String> {
            supports(device)?;
            // SAFETY: the interface is cloned out and used while the builder holds the device.
            let raw = unsafe { device.as_hal::<Dx12>() }
                .ok_or_else(|| "the device is not a D3D12 device".to_owned())?
                .raw_device()
                .clone();
            let device5 = raw
                .cast::<d3d12::ID3D12Device5>()
                .map_err(|error| format!("ID3D12Device5: {error}"))?;
            Ok(Self {
                device: device5,
                wgpu_device: device.clone(),
                meshes: HashMap::new(),
                scratch: None,
                plan: Plan::default(),
                frame: 1,
                completed: Arc::new(AtomicU64::new(0)),
                graveyard: Vec::new(),
                stats: MicromapStats::default(),
            })
        }

        pub fn max_level(&self) -> u32 {
            MAX_LEVEL
        }

        pub fn stats(&self) -> MicromapStats {
            self.stats
        }

        fn raw(&self) -> d3d12::ID3D12Device {
            self.device.clone().into()
        }

        fn array_inputs(
            histogram: &[HistogramEntry],
            desc: &mut ArrayDesc,
        ) -> d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            desc.num_histogram_entries = histogram.len() as u32;
            desc.histogram = histogram.as_ptr();
            d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: d3d12::D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE(
                    TYPE_OPACITY_MICROMAP_ARRAY,
                ),
                Flags: d3d12::D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
                NumDescs: 1,
                DescsLayout: d3d12::D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    // The union's pOpacityMicromapArrayDesc.
                    pGeometryDescs: (desc as *const ArrayDesc).cast(),
                },
            }
        }

        fn prebuild(
            &self,
            inputs: &d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
        ) -> d3d12::D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO {
            let mut info = d3d12::D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            // SAFETY: the inputs and everything they point at live for the call.
            unsafe {
                self.device
                    .GetRaytracingAccelerationStructurePrebuildInfo(inputs, &mut info)
            };
            info
        }

        fn ensure(
            &mut self,
            mesh: Handle<GpuMesh>,
            attached: &AttachedMicromap,
        ) -> Result<(), String> {
            if self
                .meshes
                .get(&mesh)
                .is_some_and(|gpu| Arc::ptr_eq(&gpu.source, &attached.binding.micromap))
            {
                return Ok(());
            }
            self.forget(mesh);
            let source = &attached.binding.micromap;
            let inputs = &attached.inputs;
            let mut descs: Vec<u8> = Vec::new();
            let mut data = source.data.clone();
            let mut histogram: Vec<HistogramEntry> = Vec::new();
            let mut push = |offset: u32, level: u16| {
                descs.extend_from_slice(&offset.to_le_bytes());
                descs.extend_from_slice(&level.to_le_bytes());
                descs.extend_from_slice(&FORMAT_4_STATE.to_le_bytes());
                match histogram
                    .iter_mut()
                    .find(|entry| entry.subdivision_level == u32::from(level))
                {
                    Some(entry) => entry.count += 1,
                    None => histogram.push(HistogramEntry {
                        count: 1,
                        subdivision_level: u32::from(level),
                        format: u32::from(FORMAT_4_STATE),
                    }),
                }
            };
            for desc in &source.descs {
                push(desc.offset, desc.level);
            }
            // An array is never empty: one unused level-0 micromap where every triangle took a
            // special index.
            if source.descs.is_empty() {
                push(0, 0);
                data.push(0);
            }
            let raw = self.raw();
            let data_buffer = Resource::upload(&raw, &data)?;
            let descs_buffer = Resource::upload(&raw, &descs)?;
            let mut desc = ArrayDesc {
                num_histogram_entries: 0,
                histogram: std::ptr::null(),
                input_buffer: data_buffer.address,
                per_omm_descs: d3d12::D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: descs_buffer.address,
                    StrideInBytes: 8,
                },
            };
            let array_inputs = Self::array_inputs(&histogram, &mut desc);
            let info = self.prebuild(&array_inputs);
            let array = Resource::new(
                &raw,
                info.ResultDataMaxSizeInBytes,
                false,
                d3d12::D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            )?;
            let positions = Resource::upload(&raw, bytemuck::cast_slice(&inputs.positions))?;
            let triangles = Resource::upload(&raw, bytemuck::cast_slice(&inputs.indices))?;
            let indices = Resource::upload(&raw, bytemuck::cast_slice(&source.indices))?;
            let mut gpu = GpuMicromap {
                source: Arc::clone(source),
                array,
                data: data_buffer,
                descs: descs_buffer,
                histogram,
                array_scratch: info.ScratchDataSizeInBytes,
                positions,
                triangles,
                indices,
                vertex_count: inputs.positions.len() as u32,
                index_count: inputs.indices.len() as u32,
                blas_scratch: 0,
                built: false,
            };
            let parts = Self::blas_parts(&gpu);
            gpu.blas_scratch = self
                .prebuild(&Self::blas_inputs(&parts.2))
                .ScratchDataSizeInBytes;
            self.meshes.insert(mesh, gpu);
            Ok(())
        }

        /// The BLAS geometry over a mesh's micromap: its triangles, the linkage and the
        /// geometry that points at both (boxed, so the pointers stay put).
        fn blas_parts(
            gpu: &GpuMicromap,
        ) -> (
            Box<d3d12::D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC>,
            Box<LinkageDesc>,
            Box<OmmGeometryDesc>,
        ) {
            let triangles = Box::new(d3d12::D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: 0,
                IndexFormat: dxgi::DXGI_FORMAT_R32_UINT,
                VertexFormat: dxgi::DXGI_FORMAT_R32G32B32_FLOAT,
                IndexCount: gpu.index_count,
                VertexCount: gpu.vertex_count,
                IndexBuffer: gpu.triangles.address,
                VertexBuffer: d3d12::D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: gpu.positions.address,
                    StrideInBytes: 12,
                },
            });
            let linkage = Box::new(LinkageDesc {
                index_buffer: d3d12::D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: gpu.indices.address,
                    StrideInBytes: 4,
                },
                index_format: dxgi::DXGI_FORMAT_R32_UINT,
                base_location: 0,
                array: gpu.array.address,
            });
            let geometry = Box::new(OmmGeometryDesc {
                ty: GEOMETRY_TYPE_OMM_TRIANGLES,
                // Not opaque: the unknown micro-triangles are candidates.
                flags: 0,
                triangles: &raw const *triangles,
                linkage: &raw const *linkage,
                _rest: [0; 4],
            });
            (triangles, linkage, geometry)
        }

        fn blas_inputs(
            geometry: &OmmGeometryDesc,
        ) -> d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: d3d12::D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                Flags: d3d12::D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
                NumDescs: 1,
                DescsLayout: d3d12::D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    pGeometryDescs: (geometry as *const OmmGeometryDesc).cast(),
                },
            }
        }

        pub fn prepare_mesh(
            &mut self,
            device: &wgpu::Device,
            mesh: Handle<GpuMesh>,
            attached: &AttachedMicromap,
            range: &crate::geometry::ArenaRange,
        ) -> Result<wgpu::BlasTriangleGeometrySizeDescriptor, String> {
            self.collect();
            self.ensure(mesh, attached)?;
            let gpu = &self.meshes[&mesh];
            if gpu.vertex_count != range.vertex_count || gpu.index_count != range.index_count {
                return Err("the micromap's mesh is not the mesh in the arena".into());
            }
            let parts = Self::blas_parts(gpu);
            let info = self.prebuild(&Self::blas_inputs(&parts.2));
            super::oversized::<Dx12>(device, range, info.ResultDataMaxSizeInBytes)
        }

        pub fn plan(&mut self, builds: Vec<MicromapBlas>) {
            self.collect();
            let mut micromaps = Vec::new();
            for build in &builds {
                if let Some(gpu) = self.meshes.get_mut(&build.mesh)
                    && !gpu.built
                    && !micromaps.contains(&build.mesh)
                {
                    gpu.built = true;
                    micromaps.push(build.mesh);
                }
            }
            let array: u64 = micromaps
                .iter()
                .map(|mesh| self.meshes[mesh].array_scratch.next_multiple_of(ALIGNMENT))
                .sum();
            let blas: u64 = builds
                .iter()
                .filter_map(|build| self.meshes.get(&build.mesh))
                .map(|gpu| gpu.blas_scratch.next_multiple_of(ALIGNMENT))
                .sum();
            let scratch = array.max(blas);
            if scratch > 0
                && self
                    .scratch
                    .as_ref()
                    .is_none_or(|buffer| buffer.size < scratch)
            {
                if let Some(old) = self.scratch.take() {
                    self.graveyard.push((self.frame, vec![old]));
                }
                match Resource::new(
                    &self.raw(),
                    scratch.next_power_of_two(),
                    false,
                    d3d12::D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                ) {
                    Ok(buffer) => self.scratch = Some(buffer),
                    Err(error) => tracing::error!(%error, "opacity micromaps have no scratch"),
                }
            }
            self.stats.micromaps_built = micromaps.len() as u32;
            self.stats.blas_built = builds.len() as u32;
            self.stats.bytes = self
                .meshes
                .values()
                .map(|gpu| {
                    gpu.array.size
                        + gpu.data.size
                        + gpu.descs.size
                        + gpu.positions.size
                        + gpu.triangles.size
                        + gpu.indices.size
                })
                .sum();
            self.plan = Plan {
                micromaps,
                blas: builds,
            };
        }

        pub fn record(&self, device: &wgpu::Device) -> Result<Option<wgpu::CommandBuffer>, String> {
            if self.plan.blas.is_empty() && self.plan.micromaps.is_empty() {
                return Ok(None);
            }
            let scratch = self
                .scratch
                .as_ref()
                .ok_or_else(|| "opacity micromaps have no scratch".to_owned())?;
            let mut destinations = Vec::with_capacity(self.plan.blas.len());
            for build in &self.plan.blas {
                let mut blas = build.blas.clone();
                // SAFETY: the address is read and used only by this frame's recording, while
                // the plan keeps the BLAS.
                let address = unsafe { blas.as_hal::<Dx12>() }.map(|hal| {
                    // SAFETY: the resource is only read for its address.
                    unsafe { hal.raw_resource().GetGPUVirtualAddress() }
                });
                destinations
                    .push(address.ok_or_else(|| "the BLAS is not a D3D12 BLAS".to_owned())?);
            }
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ackee opacity micromaps"),
            });
            let record = |list: &d3d12::ID3D12GraphicsCommandList| -> Result<(), String> {
                let list = list
                    .cast::<d3d12::ID3D12GraphicsCommandList4>()
                    .map_err(|error| format!("ID3D12GraphicsCommandList4: {error}"))?;
                let uav = || d3d12::D3D12_RESOURCE_BARRIER {
                    Type: d3d12::D3D12_RESOURCE_BARRIER_TYPE_UAV,
                    Flags: d3d12::D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: d3d12::D3D12_RESOURCE_BARRIER_0 {
                        UAV: std::mem::ManuallyDrop::new(d3d12::D3D12_RESOURCE_UAV_BARRIER {
                            pResource: std::mem::ManuallyDrop::new(None),
                        }),
                    },
                };
                // SAFETY: every build below reads buffers made for it and writes a resource of
                // the size its prebuild asked for, with a span of the scratch of its own; the
                // global UAV barriers order the arrays before the BLAS that name them and the
                // BLAS before the frame's TLAS build and traces.
                unsafe {
                    list.ResourceBarrier(&[uav()]);
                    let mut offset = 0;
                    for mesh in &self.plan.micromaps {
                        let gpu = &self.meshes[mesh];
                        let mut desc = ArrayDesc {
                            num_histogram_entries: 0,
                            histogram: std::ptr::null(),
                            input_buffer: gpu.data.address,
                            per_omm_descs: d3d12::D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                                StartAddress: gpu.descs.address,
                                StrideInBytes: 8,
                            },
                        };
                        let build = d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                            DestAccelerationStructureData: gpu.array.address,
                            Inputs: Self::array_inputs(&gpu.histogram, &mut desc),
                            SourceAccelerationStructureData: 0,
                            ScratchAccelerationStructureData: scratch.address + offset,
                        };
                        list.BuildRaytracingAccelerationStructure(&build, None);
                        offset += gpu.array_scratch.next_multiple_of(ALIGNMENT);
                    }
                    if !self.plan.micromaps.is_empty() {
                        list.ResourceBarrier(&[uav()]);
                    }
                    let mut offset = 0;
                    for (build, destination) in self.plan.blas.iter().zip(&destinations) {
                        let gpu = self
                            .meshes
                            .get(&build.mesh)
                            .ok_or_else(|| "a micromap BLAS without its micromap".to_owned())?;
                        let parts = Self::blas_parts(gpu);
                        let desc = d3d12::D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                            DestAccelerationStructureData: *destination,
                            Inputs: Self::blas_inputs(&parts.2),
                            SourceAccelerationStructureData: 0,
                            ScratchAccelerationStructureData: scratch.address + offset,
                        };
                        list.BuildRaytracingAccelerationStructure(&desc, None);
                        offset += gpu.blas_scratch.next_multiple_of(ALIGNMENT);
                    }
                    list.ResourceBarrier(&[uav()]);
                }
                Ok(())
            };
            // SAFETY: the encoder is fresh and used only raw; the commands name resources that
            // live until the frame is done (retired ones go to the graveyard).
            let recorded = unsafe {
                encoder.as_hal_mut::<Dx12, _, _>(|encoder| {
                    encoder.map(|encoder| {
                        // The list is open, and only raw commands go into it.
                        match encoder.raw_command_list() {
                            Some(list) => record(list),
                            None => Err("the encoder is not recording".to_owned()),
                        }
                    })
                })
            };
            recorded.ok_or_else(|| "the encoder is not a D3D12 encoder".to_owned())??;
            // SAFETY: every BLAS was built in this encoder.
            unsafe {
                encoder.mark_acceleration_structures_built(
                    self.plan.blas.iter().map(|build| &build.blas),
                    std::iter::empty(),
                )
            };
            Ok(Some(encoder.finish()))
        }

        pub fn forget(&mut self, mesh: Handle<GpuMesh>) {
            if let Some(gpu) = self.meshes.remove(&mesh) {
                self.graveyard.push((
                    self.frame,
                    vec![
                        gpu.array,
                        gpu.data,
                        gpu.descs,
                        gpu.positions,
                        gpu.triangles,
                        gpu.indices,
                    ],
                ));
            }
        }

        pub fn submitted(&mut self, queue: &wgpu::Queue) {
            self.plan = Plan::default();
            let frame = self.frame;
            let completed = Arc::clone(&self.completed);
            queue.on_submitted_work_done(move || {
                completed.fetch_max(frame, Ordering::AcqRel);
            });
            self.frame += 1;
        }

        fn collect(&mut self) {
            let completed = self.completed.load(Ordering::Acquire);
            self.graveyard.retain(|(frame, _)| *frame > completed);
        }
    }

    impl Drop for Builder {
        fn drop(&mut self) {
            // The resources are released when dropped; the GPU must be done with them first.
            let _ = self.wgpu_device.poll(wgpu::PollType::wait_indefinitely());
        }
    }
}

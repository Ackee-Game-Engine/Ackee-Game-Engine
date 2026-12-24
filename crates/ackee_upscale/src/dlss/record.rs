//! What every DLSS feature's recording shares: NVIDIA's commands in an encoder of their own, the
//! pass that puts textures in the states it expects, and the raw handles it is given (the module
//! documentation of [`super`] says how a frame's evaluation reaches the GPU).

use std::ffi::c_void;

use ash::vk::Handle as _;
use windows_core::Interface as _;

use crate::{UpscaleError, UpscaleInputs};

type Dx12 = wgpu::hal::api::Dx12;
type Vulkan = wgpu::hal::api::Vulkan;

/// Binds nothing it reads: the pass exists for the states its bindings put resources in.
const PREPARE_SHADER: &str = "@compute @workgroup_size(1)\nfn cs_prepare() {}\n";

/// The graphics API a frame is recorded for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Api {
    D3d12,
    Vulkan,
}

/// The pass that puts DLSS's inputs and output in the states it expects.
#[derive(Debug)]
pub(super) struct Prepare {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}

/// A texture and its first mip's view on Vulkan, as raw handles.
#[derive(Clone, Copy, Debug)]
pub(super) struct VkImage {
    pub image_view: u64,
    pub image: u64,
    pub format: u32,
}

/// A texture's `ID3D12Resource*`.
pub(super) fn d3d12_resource(texture: &wgpu::Texture) -> Result<*mut c_void, UpscaleError> {
    // SAFETY: the resource is only read for its pointer here and is not destroyed through it.
    let hal = unsafe { texture.as_hal::<Dx12>() }
        .ok_or_else(|| UpscaleError::Failed("a DLSS texture is not a D3D12 texture".into()))?;
    // SAFETY: the pointer is used while `texture` is alive, which the caller of `record` keeps.
    Ok(unsafe { hal.raw_resource() }.as_raw())
}

/// The `VkFormat` of the formats DLSS is given.
pub(super) fn vk_format(format: wgpu::TextureFormat) -> Result<u32, UpscaleError> {
    use ash::vk::Format;
    let format = match format {
        wgpu::TextureFormat::Rgba16Float => Format::R16G16B16A16_SFLOAT,
        wgpu::TextureFormat::Rg16Float => Format::R16G16_SFLOAT,
        wgpu::TextureFormat::R32Float => Format::R32_SFLOAT,
        wgpu::TextureFormat::Rg32Float => Format::R32G32_SFLOAT,
        wgpu::TextureFormat::R16Float => Format::R16_SFLOAT,
        // Ray Reconstruction's guides.
        wgpu::TextureFormat::Rgba32Float => Format::R32G32B32A32_SFLOAT,
        wgpu::TextureFormat::Rgba8Unorm => Format::R8G8B8A8_UNORM,
        wgpu::TextureFormat::Rgba8Snorm => Format::R8G8B8A8_SNORM,
        wgpu::TextureFormat::Rgb10a2Unorm => Format::A2B10G10R10_UNORM_PACK32,
        wgpu::TextureFormat::Rg11b10Ufloat => Format::B10G11R11_UFLOAT_PACK32,
        wgpu::TextureFormat::R8Unorm => Format::R8_UNORM,
        // A window's, for Frame Generation.
        wgpu::TextureFormat::Rgba8UnormSrgb => Format::R8G8B8A8_SRGB,
        wgpu::TextureFormat::Bgra8Unorm => Format::B8G8R8A8_UNORM,
        wgpu::TextureFormat::Bgra8UnormSrgb => Format::B8G8R8A8_SRGB,
        other => {
            return Err(UpscaleError::Failed(format!(
                "DLSS on Vulkan is not given {other:?} textures"
            )));
        }
    };
    Ok(format.as_raw() as u32)
}

/// `texture` and `view`, its first mip's, as raw handles.
pub(super) fn vk_image(
    texture: &wgpu::Texture,
    view: &wgpu::TextureView,
) -> Result<VkImage, UpscaleError> {
    // Each guard holds wgpu's snatch lock, which may not be taken twice, so each is dropped
    // before the next is taken.
    let image = {
        // SAFETY: the image and view are only read for their handles, which are used while the
        // texture and view are alive (the caller keeps both until the work is submitted, and
        // the keep-alive pass holds them until it has executed).
        let hal = unsafe { texture.as_hal::<Vulkan>() }
            .ok_or_else(|| UpscaleError::Failed("a DLSS texture is not a Vulkan texture".into()))?;
        // SAFETY: as above.
        unsafe { hal.raw_handle() }.as_raw()
    };
    let image_view = {
        // SAFETY: as above.
        let hal = unsafe { view.as_hal::<Vulkan>() }
            .ok_or_else(|| UpscaleError::Failed("a DLSS view is not a Vulkan view".into()))?;
        // SAFETY: as above.
        unsafe { hal.raw_handle() }.as_raw()
    };
    Ok(VkImage {
        image_view,
        image,
        format: vk_format(texture.format())?,
    })
}

/// Records NVIDIA's commands into an encoder of their own, which holds nothing else (wgpu 30
/// takes an encoder's commands from wgpu or from raw calls, never both): `record` is handed the
/// encoder's `ID3D12GraphicsCommandList*` on D3D12 (the patched wgpu-hal's
/// `raw_command_list`, 28e) or its `VkCommandBuffer` on Vulkan. The finished command buffer is
/// spliced into the frame by the caller.
pub(super) fn raw_commands(
    device: &wgpu::Device,
    api: Api,
    label: &'static str,
    record: impl FnOnce(*mut c_void) -> Result<(), UpscaleError>,
) -> Result<wgpu::CommandBuffer, UpscaleError> {
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    let not = |what: &str| UpscaleError::Failed(format!("{label}: the encoder is not {what}"));
    // SAFETY: the encoder is fresh and used only raw; NVIDIA's library records into its list or command
    // buffer, which wgpu ends at `finish`, and nothing else touches it meanwhile. The caller
    // keeps every resource it is given alive, and in the state it expects, until the command
    // buffer has executed.
    let result = unsafe {
        match api {
            Api::D3d12 => encoder.as_hal_mut::<Dx12, _, _>(|encoder| {
                let encoder = encoder.ok_or_else(|| not("a D3D12 encoder"))?;
                let list = encoder.raw_command_list().ok_or_else(|| not("recording"))?;
                record(list.as_raw())
            }),
            Api::Vulkan => encoder.as_hal_mut::<Vulkan, _, _>(|encoder| {
                let encoder = encoder.ok_or_else(|| not("a Vulkan encoder"))?;
                record(encoder.raw_handle().as_raw() as usize as *mut c_void)
            }),
        }
    };
    result.map(|()| encoder.finish())
}

/// Whether DLSS can take these inputs as they are.
pub(super) fn check_inputs(inputs: &UpscaleInputs<'_>) -> Result<(), UpscaleError> {
    let render = inputs.render_size;
    let output = inputs.output_size;
    let colour_size = inputs.colour.size();
    if render[0] == 0
        || render[1] == 0
        || render[0] > colour_size.width
        || render[1] > colour_size.height
        || inputs.output.size().width < output[0]
        || inputs.output.size().height < output[1]
    {
        return Err(UpscaleError::Failed(format!(
            "DLSS was given a {render:?} render rectangle in a {}x{} colour texture and a \
             {output:?} output in a {}x{} one",
            colour_size.width,
            colour_size.height,
            inputs.output.size().width,
            inputs.output.size().height
        )));
    }

    // The prepare pass binds these as the crate's conventions describe them; anything else
    // would be a wgpu validation error rather than a DLSS one.
    let sampled = [inputs.colour, inputs.depth, inputs.motion];
    if sampled.iter().any(|texture| {
        !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    }) || inputs.output.format() != wgpu::TextureFormat::Rgba16Float
        || !inputs
            .output
            .usage()
            .contains(wgpu::TextureUsages::STORAGE_BINDING)
    {
        return Err(UpscaleError::Failed(
            "DLSS needs sampled inputs and an Rgba16Float storage output".into(),
        ));
    }
    Ok(())
}

/// Writes the frame's exposure into the 1x1 texture DLSS reads it from.
pub(super) fn write_exposure(queue: &wgpu::Queue, texture: &wgpu::Texture, exposure: f32) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::bytes_of(&exposure.max(f32::MIN_POSITIVE)),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
}

/// A view of a texture's first mip level.
pub(super) fn mip_0(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("ackee dlss"),
        base_mip_level: 0,
        mip_level_count: Some(1),
        base_array_layer: 0,
        array_layer_count: Some(1),
        dimension: Some(wgpu::TextureViewDimension::D2),
        ..Default::default()
    })
}

impl Prepare {
    /// A pass binding `sampled` textures and then one `Rgba16Float` storage texture.
    pub(super) fn with_sampled(device: &wgpu::Device, sampled: u32) -> Self {
        Self::binding(device, sampled, Some(wgpu::TextureFormat::Rgba16Float))
    }

    /// A pass binding `sampled` textures and nothing else.
    pub(super) fn sampling(device: &wgpu::Device, sampled: u32) -> Self {
        Self::binding(device, sampled, None)
    }

    fn binding(device: &wgpu::Device, sampled: u32, storage: Option<wgpu::TextureFormat>) -> Self {
        let mut entries: Vec<wgpu::BindGroupLayoutEntry> = (0..sampled)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            })
            .collect();
        entries.extend(storage.map(|format| wgpu::BindGroupLayoutEntry {
            binding: sampled,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        }));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee dlss prepare"),
            entries: &entries,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee dlss prepare"),
            source: wgpu::ShaderSource::Wgsl(PREPARE_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee dlss prepare"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee dlss prepare"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_prepare"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self { layout, pipeline }
    }

    /// The sampled views in binding order, then the storage view: for Super Resolution colour,
    /// depth, motion, exposure and the output.
    pub(super) fn bind_group(
        &self,
        device: &wgpu::Device,
        views: &[wgpu::TextureView],
    ) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry<'_>> = views
            .iter()
            .enumerate()
            .map(|(binding, view)| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: wgpu::BindingResource::TextureView(view),
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee dlss prepare"),
            layout: &self.layout,
            entries: &entries,
        })
    }

    pub(super) fn record(&self, encoder: &mut wgpu::CommandEncoder, bind_group: &wgpu::BindGroup) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee dlss prepare"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
}

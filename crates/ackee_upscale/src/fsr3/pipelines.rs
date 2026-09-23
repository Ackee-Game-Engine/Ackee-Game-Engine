//! The bind group layouts and compute pipelines of the FSR 3.1 passes. Each layout lists its
//! bindings in the order of the pass's `@binding` numbers, from 0.

use super::constants::CONSTANTS_SIZE;
use super::shaders::{self, Module};
use wgpu::TextureFormat;

/// One binding of a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    /// The constants.
    Uniform,
    /// A float texture the pass samples with the linear sampler (or loads).
    Texture,
    /// A float texture the pass only loads, in a format that need not be filterable
    /// (`R32Float`, `Rg32Float`).
    UnfilterableTexture,
    /// The linear clamp sampler (`s_LinearClamp`).
    Sampler,
    /// A write-only storage texture.
    Storage(TextureFormat),
    /// A read-write storage buffer.
    StorageBuffer,
    /// A read-only storage buffer.
    ReadOnlyBuffer,
}

use Slot::*;

pub(crate) const PREPARE_INPUTS: &[Slot] = &[
    Uniform,
    Texture,             // r_input_motion_vectors
    UnfilterableTexture, // r_input_depth
    Texture,             // r_input_color_jittered
    Storage(TextureFormat::Rg32Float),
    Storage(TextureFormat::R32Float),
    StorageBuffer, // rw_reconstructed_previous_nearest_depth
    Storage(TextureFormat::R32Float),
    Storage(TextureFormat::Rgba16Float),
];

pub(crate) const LUMA_PYRAMID: &[Slot] = &[
    Uniform,
    Texture,             // r_current_luma
    UnfilterableTexture, // r_farthest_depth
    StorageBuffer,       // rw_spd_mip5
    Storage(TextureFormat::Rgba16Float),
    StorageBuffer, // rw_frame_info
];

pub(crate) const SHADING_CHANGE_PYRAMID: &[Slot] = &[
    Uniform,
    Texture,             // r_current_luma
    Texture,             // r_previous_luma
    UnfilterableTexture, // r_dilated_motion_vectors
    Storage(TextureFormat::Rgba16Float),
    Storage(TextureFormat::Rgba16Float),
    Storage(TextureFormat::Rgba16Float),
];

pub(crate) const SHADING_CHANGE: &[Slot] = &[
    Uniform,
    Texture, // r_spd_mips
    Sampler,
    Storage(TextureFormat::Rgba8Unorm),
];

pub(crate) const PREPARE_REACTIVITY: &[Slot] = &[
    Uniform,
    ReadOnlyBuffer,      // r_reconstructed_previous_nearest_depth
    UnfilterableTexture, // r_dilated_motion_vectors
    UnfilterableTexture, // r_dilated_depth
    Texture,             // r_reactive_mask
    Texture,             // r_transparency_and_composition_mask
    Texture,             // r_accumulation
    Texture,             // r_shading_change
    Texture,             // r_current_luma
    Sampler,
    Storage(TextureFormat::Rgba8Unorm), // rw_dilated_reactive_masks
    StorageBuffer,                      // rw_new_locks
    Storage(TextureFormat::Rgba8Unorm), // rw_accumulation
];

pub(crate) const LUMA_INSTABILITY: &[Slot] = &[
    Uniform,
    Texture,             // r_dilated_reactive_masks
    UnfilterableTexture, // r_dilated_motion_vectors
    Texture,             // r_luma_history
    Texture,             // r_farthest_depth_mip1
    Texture,             // r_current_luma
    Sampler,
    Storage(TextureFormat::Rgba16Float), // rw_luma_history
    Storage(TextureFormat::Rgba16Float), // rw_luma_instability
];

pub(crate) const ACCUMULATE: &[Slot] = &[
    Uniform,
    Texture,             // r_dilated_reactive_masks
    UnfilterableTexture, // r_dilated_motion_vectors
    Texture,             // r_internal_upscaled_color
    Texture,             // r_farthest_depth_mip1
    Texture,             // r_luma_instability
    Texture,             // r_input_color_jittered
    Sampler,
    Storage(TextureFormat::Rgba16Float), // rw_internal_upscaled_color
    Storage(TextureFormat::Rgba16Float), // rw_upscaled_output
    StorageBuffer,                       // rw_new_locks
];

pub(crate) const RCAS: &[Slot] = &[
    Uniform,
    Texture, // r_rcas_input
    Storage(TextureFormat::Rgba16Float),
];

fn layout_entry(binding: u32, slot: Slot) -> wgpu::BindGroupLayoutEntry {
    let texture = |filterable| wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let buffer = |read_only| wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only },
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let ty = match slot {
        Uniform => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(CONSTANTS_SIZE),
        },
        Texture => texture(true),
        UnfilterableTexture => texture(false),
        Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        Storage(format) => wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        StorageBuffer => buffer(false),
        ReadOnlyBuffer => buffer(true),
    };
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    }
}

/// One pass: its layout and a pipeline per entry point, in the order of
/// [`Module::entry_points`].
pub(crate) struct Pass {
    pub layout: wgpu::BindGroupLayout,
    pub pipelines: Vec<wgpu::ComputePipeline>,
}

impl Pass {
    fn new(device: &wgpu::Device, module: Module, slots: &[Slot]) -> Self {
        let label = format!("ackee fsr3 {}", module.file.trim_end_matches(".wgsl"));
        let entries: Vec<_> = slots
            .iter()
            .enumerate()
            .map(|(binding, slot)| layout_entry(binding as u32, *slot))
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(&label),
            entries: &entries,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&label),
            source: wgpu::ShaderSource::Wgsl(shaders::source(module).into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(&label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipelines = module
            .entry_points
            .iter()
            .map(|entry| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();
        Self { layout, pipelines }
    }

    /// A bind group of `resources`, one for each of the layout's bindings in order.
    pub fn bind(
        &self,
        device: &wgpu::Device,
        resources: &[wgpu::BindingResource<'_>],
    ) -> wgpu::BindGroup {
        let entries: Vec<_> = resources
            .iter()
            .enumerate()
            .map(|(binding, resource)| wgpu::BindGroupEntry {
                binding: binding as u32,
                resource: resource.clone(),
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &entries,
        })
    }
}

/// Every pass's pipelines.
pub(crate) struct Pipelines {
    pub prepare_inputs: Pass,
    /// The tiles, then the last workgroup.
    pub luma_pyramid: Pass,
    pub shading_change_pyramid: Pass,
    pub shading_change: Pass,
    pub prepare_reactivity: Pass,
    pub luma_instability: Pass,
    /// Without sharpening, then with.
    pub accumulate: Pass,
    pub rcas: Pass,
}

impl Pipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        Self {
            prepare_inputs: Pass::new(device, shaders::PREPARE_INPUTS, PREPARE_INPUTS),
            luma_pyramid: Pass::new(device, shaders::LUMA_PYRAMID, LUMA_PYRAMID),
            shading_change_pyramid: Pass::new(
                device,
                shaders::SHADING_CHANGE_PYRAMID,
                SHADING_CHANGE_PYRAMID,
            ),
            shading_change: Pass::new(device, shaders::SHADING_CHANGE, SHADING_CHANGE),
            prepare_reactivity: Pass::new(device, shaders::PREPARE_REACTIVITY, PREPARE_REACTIVITY),
            luma_instability: Pass::new(device, shaders::LUMA_INSTABILITY, LUMA_INSTABILITY),
            accumulate: Pass::new(device, shaders::ACCUMULATE, ACCUMULATE),
            rcas: Pass::new(device, shaders::RCAS, RCAS),
        }
    }
}

//! The bind group layouts and pipelines of the frame generation passes. Each layout lists its
//! bindings in the order of the pass's `@binding` numbers, from 0.
//!
//! The game vector field is two buffers, X and Y (see `resources.rs`). Y is the last binding of
//! each pass that binds the field, so the others keep the numbers they had while one buffer
//! held both. Three passes bind five storage buffers ([`MAX_STORAGE_BUFFERS`]).

use super::constants::{
    FRAME_INTERPOLATION_CONSTANTS_SIZE, INPAINTING_PYRAMID_CONSTANTS_SIZE,
    OPTICAL_FLOW_CONSTANTS_SIZE,
};
use super::shaders::{self, INTERMEDIATE_FORMAT, Module, OUTPUT_FORMAT};
use wgpu::TextureFormat;

/// One binding of a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slot {
    /// A uniform buffer of this size.
    Uniform(u64),
    /// A float texture the pass samples with the linear sampler (or loads).
    Texture,
    /// A float texture the pass only loads, in a format that need not be filterable.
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

const FI: Slot = Uniform(FRAME_INTERPOLATION_CONSTANTS_SIZE);
const OF: Slot = Uniform(OPTICAL_FLOW_CONSTANTS_SIZE);
const SPD: Slot = Uniform(INPAINTING_PYRAMID_CONSTANTS_SIZE);

const OF_PREPARE_LUMA: &[Slot] = &[
    OF,
    Texture,       // r_input_color
    StorageBuffer, // rw_optical_flow_input
];

const OF_LUMA_PYRAMID: &[Slot] = &[
    OF,
    StorageBuffer, // rw_optical_flow_input
];

const OF_SCD_HISTOGRAM: &[Slot] = &[
    OF,
    ReadOnlyBuffer, // r_optical_flow_input
    StorageBuffer,  // rw_optical_flow_scd_histogram
];

const OF_SCD_DIVERGENCE: &[Slot] = &[
    OF,
    ReadOnlyBuffer, // rw_optical_flow_scd_histogram (only read here)
    StorageBuffer,  // rw_optical_flow_scd_previous_histogram
    StorageBuffer,  // rw_optical_flow_scd
];

const OF_SCD_FINISH: &[Slot] = &[
    OF,
    StorageBuffer, // rw_optical_flow_scd_histogram
    StorageBuffer, // rw_optical_flow_scd_previous_histogram
    StorageBuffer, // rw_optical_flow_scd
];

const OF_SEARCH: &[Slot] = &[
    OF,
    ReadOnlyBuffer, // r_optical_flow_input
    ReadOnlyBuffer, // r_optical_flow_previous_input
    StorageBuffer,  // rw_optical_flow
    ReadOnlyBuffer, // rw_optical_flow_scd_output
];

const OF_FILTER: &[Slot] = &[
    OF,
    ReadOnlyBuffer, // r_optical_flow_previous
    StorageBuffer,  // rw_optical_flow
];

const OF_SCALE: &[Slot] = &[
    OF,
    ReadOnlyBuffer, // r_optical_flow_input
    ReadOnlyBuffer, // r_optical_flow_previous_input
    StorageBuffer,  // rw_optical_flow
    ReadOnlyBuffer, // rw_optical_flow_scd_output
];

const FI_RECONSTRUCT_AND_DILATE: &[Slot] = &[
    FI,
    UnfilterableTexture, // r_input_motion_vectors
    UnfilterableTexture, // r_input_depth
    StorageBuffer,       // rw_reconstructed_depth_previous_frame
    Storage(TextureFormat::Rg32Float),
    Storage(TextureFormat::R32Float),
];

const FI_SETUP: &[Slot] = &[
    FI,
    ReadOnlyBuffer, // r_optical_flow_scd
    StorageBuffer,  // rw_game_motion_vector_field_x
    StorageBuffer,  // rw_optical_flow_motion_vector_field
    StorageBuffer,  // rw_counters
    Storage(TextureFormat::Rgba8Unorm),
    StorageBuffer, // rw_game_motion_vector_field_y
];

const FI_RECONSTRUCT_PREVIOUS_DEPTH: &[Slot] = &[
    FI,
    UnfilterableTexture, // r_dilated_motion_vectors
    UnfilterableTexture, // r_dilated_depth
    StorageBuffer,       // rw_reconstructed_depth_interpolated_frame
];

const FI_GAME_MOTION_VECTOR_FIELD: &[Slot] = &[
    FI,
    UnfilterableTexture, // r_dilated_motion_vectors
    UnfilterableTexture, // r_dilated_depth
    Texture,             // r_previous_interpolation_source
    Texture,             // r_current_interpolation_source
    Sampler,
    StorageBuffer, // rw_game_motion_vector_field_x
    StorageBuffer, // rw_game_motion_vector_field_y
];

const FI_GAME_VECTOR_FIELD_INPAINTING_PYRAMID: &[Slot] = &[
    FI,
    SPD,
    ReadOnlyBuffer, // r_game_motion_vector_field_x
    StorageBuffer,  // rw_inpainting_pyramid
    ReadOnlyBuffer, // r_game_motion_vector_field_y
];

const FI_OPTICAL_FLOW_VECTOR_FIELD: &[Slot] = &[
    FI,
    ReadOnlyBuffer, // r_optical_flow
    Texture,        // r_previous_interpolation_source
    Texture,        // r_current_interpolation_source
    Sampler,
    StorageBuffer, // rw_optical_flow_motion_vector_field
];

const FI_DISOCCLUSION_MASK: &[Slot] = &[
    FI,
    ReadOnlyBuffer,      // r_game_motion_vector_field_x
    ReadOnlyBuffer,      // r_reconstructed_depth_previous_frame
    UnfilterableTexture, // r_dilated_depth
    ReadOnlyBuffer,      // r_reconstructed_depth_interpolated_frame
    ReadOnlyBuffer,      // r_inpainting_pyramid
    Storage(TextureFormat::Rgba8Unorm),
    ReadOnlyBuffer, // r_game_motion_vector_field_y
];

fn fi_interpolation(intermediate: TextureFormat) -> [Slot; 11] {
    [
        FI,
        ReadOnlyBuffer, // r_game_motion_vector_field_x
        ReadOnlyBuffer, // r_optical_flow_motion_vector_field
        Texture,        // r_previous_interpolation_source
        Texture,        // r_current_interpolation_source
        Texture,        // r_disocclusion_mask
        ReadOnlyBuffer, // r_inpainting_pyramid
        ReadOnlyBuffer, // r_counters
        Sampler,
        Storage(intermediate), // rw_output
        ReadOnlyBuffer,        // r_game_motion_vector_field_y
    ]
}

const FI_INPAINTING_PYRAMID: &[Slot] = &[
    FI,
    SPD,
    Texture,       // r_output
    StorageBuffer, // rw_inpainting_pyramid
];

fn fi_inpainting(output: TextureFormat) -> [Slot; 5] {
    [
        FI,
        ReadOnlyBuffer, // r_inpainting_pyramid
        Texture,        // r_output
        Texture,        // r_ui
        Storage(output),
    ]
}

/// The most storage buffers a pass binds: five, in the setup, the disocclusion mask and the
/// interpolation. WebGPU's default and the engine's Full tier allow eight a shader stage;
/// wgpu's downlevel defaults allow four, too few for these passes.
pub(crate) const MAX_STORAGE_BUFFERS: u32 = 5;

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
        Uniform(size) => wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size),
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

/// The WGSL name of a storage format the port writes.
pub(crate) fn wgsl_storage_format(format: TextureFormat) -> &'static str {
    match format {
        TextureFormat::Rgba8Unorm => "rgba8unorm",
        _ => "rgba16float",
    }
}

/// One pass: its layout and a pipeline per entry point, in the order of
/// [`Module::entry_points`].
pub(crate) struct Pass {
    pub layout: wgpu::BindGroupLayout,
    pub pipelines: Vec<wgpu::ComputePipeline>,
}

impl Pass {
    fn new(
        device: &wgpu::Device,
        module: Module,
        slots: &[Slot],
        formats: &[(&str, &str)],
    ) -> Self {
        let label = format!(
            "ackee frame generation {}",
            module.file.trim_end_matches(".wgsl")
        );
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
            source: wgpu::ShaderSource::Wgsl(shaders::source_with(module, formats).into()),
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

/// The two storage formats the port's intermediate and directly written outputs take.
pub(crate) const STORAGE_FORMATS: [TextureFormat; 2] =
    [TextureFormat::Rgba16Float, TextureFormat::Rgba8Unorm];

/// Every pass's pipelines.
pub(crate) struct Pipelines {
    pub of_prepare_luma: Pass,
    pub of_luma_pyramid: Pass,
    pub of_scd_histogram: Pass,
    pub of_scd_divergence: Pass,
    pub of_scd_finish: Pass,
    pub of_search: Pass,
    pub of_filter: Pass,
    pub of_scale: Pass,
    pub fi_reconstruct_and_dilate: Pass,
    pub fi_setup: Pass,
    pub fi_reconstruct_previous_depth: Pass,
    /// The primaries, then the secondaries.
    pub fi_game_motion_vector_field: Pass,
    /// The tiles, then the last workgroup.
    pub fi_game_vector_field_inpainting_pyramid: Pass,
    pub fi_optical_flow_vector_field: Pass,
    pub fi_disocclusion_mask: Pass,
    /// Writing each of [`STORAGE_FORMATS`].
    pub fi_interpolation: [Pass; 2],
    /// The tiles, then the last workgroup.
    pub fi_inpainting_pyramid: Pass,
    /// Writing each of [`STORAGE_FORMATS`].
    pub fi_inpainting: [Pass; 2],
}

impl Pipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        let pass = |module, slots: &[Slot]| Pass::new(device, module, slots, &[]);
        Self {
            of_prepare_luma: pass(shaders::OF_PREPARE_LUMA, OF_PREPARE_LUMA),
            of_luma_pyramid: pass(shaders::OF_LUMA_PYRAMID, OF_LUMA_PYRAMID),
            of_scd_histogram: pass(shaders::OF_SCD_HISTOGRAM, OF_SCD_HISTOGRAM),
            of_scd_divergence: pass(shaders::OF_SCD_DIVERGENCE, OF_SCD_DIVERGENCE),
            of_scd_finish: pass(shaders::OF_SCD_FINISH, OF_SCD_FINISH),
            of_search: pass(shaders::OF_SEARCH, OF_SEARCH),
            of_filter: pass(shaders::OF_FILTER, OF_FILTER),
            of_scale: pass(shaders::OF_SCALE, OF_SCALE),
            fi_reconstruct_and_dilate: pass(
                shaders::FI_RECONSTRUCT_AND_DILATE,
                FI_RECONSTRUCT_AND_DILATE,
            ),
            fi_setup: pass(shaders::FI_SETUP, FI_SETUP),
            fi_reconstruct_previous_depth: pass(
                shaders::FI_RECONSTRUCT_PREVIOUS_DEPTH,
                FI_RECONSTRUCT_PREVIOUS_DEPTH,
            ),
            fi_game_motion_vector_field: pass(
                shaders::FI_GAME_MOTION_VECTOR_FIELD,
                FI_GAME_MOTION_VECTOR_FIELD,
            ),
            fi_game_vector_field_inpainting_pyramid: pass(
                shaders::FI_GAME_VECTOR_FIELD_INPAINTING_PYRAMID,
                FI_GAME_VECTOR_FIELD_INPAINTING_PYRAMID,
            ),
            fi_optical_flow_vector_field: pass(
                shaders::FI_OPTICAL_FLOW_VECTOR_FIELD,
                FI_OPTICAL_FLOW_VECTOR_FIELD,
            ),
            fi_disocclusion_mask: pass(shaders::FI_DISOCCLUSION_MASK, FI_DISOCCLUSION_MASK),
            fi_interpolation: STORAGE_FORMATS.map(|format| {
                Pass::new(
                    device,
                    shaders::FI_INTERPOLATION,
                    &fi_interpolation(format),
                    &[(INTERMEDIATE_FORMAT, wgsl_storage_format(format))],
                )
            }),
            fi_inpainting_pyramid: pass(shaders::FI_INPAINTING_PYRAMID, FI_INPAINTING_PYRAMID),
            fi_inpainting: STORAGE_FORMATS.map(|format| {
                Pass::new(
                    device,
                    shaders::FI_INPAINTING,
                    &fi_inpainting(format),
                    &[(OUTPUT_FORMAT, wgsl_storage_format(format))],
                )
            }),
        }
    }
}

/// The copy into outputs a compute shader cannot write: a full-screen draw per output format.
pub(crate) struct Blit {
    pub layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    pipelines: Vec<(TextureFormat, wgpu::RenderPipeline)>,
}

impl Blit {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee frame generation blit"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee frame generation blit"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee frame generation blit"),
            source: wgpu::ShaderSource::Wgsl(shaders::source(shaders::BLIT).into()),
        });
        Self {
            layout,
            pipeline_layout,
            module,
            pipelines: Vec::new(),
        }
    }

    /// The pipeline drawing into `format`, built the first time it is asked for.
    pub fn pipeline(
        &mut self,
        device: &wgpu::Device,
        format: TextureFormat,
    ) -> &wgpu::RenderPipeline {
        let index = match self.pipelines.iter().position(|(f, _)| *f == format) {
            Some(index) => index,
            None => {
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ackee frame generation blit"),
                    layout: Some(&self.pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.module,
                        entry_point: Some("vs_fullscreen"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &self.module,
                        entry_point: Some("fs_blit"),
                        compilation_options: Default::default(),
                        targets: &[Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                self.pipelines.push((format, pipeline));
                self.pipelines.len() - 1
            }
        };
        &self.pipelines[index].1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_pass_binds_more_storage_buffers_than_the_port_asks_for() {
        let interpolation = STORAGE_FORMATS.map(fi_interpolation);
        let inpainting = STORAGE_FORMATS.map(fi_inpainting);
        let passes: Vec<&[Slot]> = [
            OF_PREPARE_LUMA,
            OF_LUMA_PYRAMID,
            OF_SCD_HISTOGRAM,
            OF_SCD_DIVERGENCE,
            OF_SCD_FINISH,
            OF_SEARCH,
            OF_FILTER,
            OF_SCALE,
            FI_RECONSTRUCT_AND_DILATE,
            FI_SETUP,
            FI_RECONSTRUCT_PREVIOUS_DEPTH,
            FI_GAME_MOTION_VECTOR_FIELD,
            FI_GAME_VECTOR_FIELD_INPAINTING_PYRAMID,
            FI_OPTICAL_FLOW_VECTOR_FIELD,
            FI_DISOCCLUSION_MASK,
            FI_INPAINTING_PYRAMID,
        ]
        .into_iter()
        .chain(interpolation.iter().map(|slots| &slots[..]))
        .chain(inpainting.iter().map(|slots| &slots[..]))
        .collect();
        let count = |slots: &[Slot], wanted: fn(&Slot) -> bool| {
            slots.iter().filter(|slot| wanted(slot)).count() as u32
        };
        let most = passes
            .iter()
            .map(|slots| count(slots, |slot| matches!(slot, StorageBuffer | ReadOnlyBuffer)))
            .max();
        assert_eq!(most, Some(MAX_STORAGE_BUFFERS));
        assert!(
            MAX_STORAGE_BUFFERS <= wgpu::Limits::default().max_storage_buffers_per_shader_stage
        );
        // WebGPU's four storage textures a stage still hold.
        for slots in &passes {
            assert!(count(slots, |slot| matches!(slot, Storage(_))) <= 4);
        }
    }
}

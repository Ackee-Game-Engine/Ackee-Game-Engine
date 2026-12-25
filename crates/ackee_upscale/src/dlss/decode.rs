//! Ray Reconstruction's inputs before NVIDIA sees them: the check that they are what it takes,
//! and the pass that decodes the pre-pass's octahedral normals.

use super::ray_reconstruction::{DECODE_NORMALS_WGSL, NormalRoughness, RayReconstructionGuides};
use super::record::mip_0;
use crate::{UpscaleError, UpscaleInputs};

/// The compute pass that decodes [`NormalRoughness::Octahedral`] into NVIDIA's layout, and the
/// texture it decodes into.
pub(super) struct Decode {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    target: Option<wgpu::Texture>,
}

/// Checks the inputs and guides are what the passes and NVIDIA's library can take.
pub(super) fn validate(
    inputs: &UpscaleInputs<'_>,
    guides: &RayReconstructionGuides<'_>,
) -> Result<(), UpscaleError> {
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
            "Ray Reconstruction was given a {render:?} render rectangle in a {}x{} colour \
             texture and a {output:?} output in a {}x{} one",
            colour_size.width,
            colour_size.height,
            inputs.output.size().width,
            inputs.output.size().height
        )));
    }
    let guide_list = [
        ("diffuse albedo", Some(guides.diffuse_albedo)),
        ("specular albedo", Some(guides.specular_albedo)),
        (
            "normal and roughness",
            Some(guides.normal_roughness.texture()),
        ),
        ("specular hit distance", guides.specular_hit_distance),
        ("specular motion", guides.specular_motion),
    ];
    for (name, texture) in guide_list {
        let Some(texture) = texture else { continue };
        let size = texture.size();
        if size.width < render[0] || size.height < render[1] {
            return Err(UpscaleError::Failed(format!(
                "the {name} guide is {}x{}, smaller than the {render:?} render size",
                size.width, size.height
            )));
        }
        if !texture
            .usage()
            .contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(UpscaleError::Failed(format!(
                "the {name} guide was not created with TEXTURE_BINDING"
            )));
        }
        if texture.format().is_srgb() {
            return Err(UpscaleError::Failed(format!(
                "the {name} guide is {:?}; Ray Reconstruction does not read sRGB guides",
                texture.format()
            )));
        }
    }
    if guides.specular_hit_distance.is_some() && guides.matrices.is_none() {
        return Err(UpscaleError::Failed(
            "a specular hit distance needs the camera's matrices \
             (RayReconstructionGuides::matrices)"
                .into(),
        ));
    }
    if let NormalRoughness::Octahedral(texture) = guides.normal_roughness
        && texture.format() != wgpu::TextureFormat::Rgba8Unorm
    {
        return Err(UpscaleError::Failed(format!(
            "the octahedral normal guide is {:?}; the pre-pass writes Rgba8Unorm",
            texture.format()
        )));
    }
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
            "Ray Reconstruction needs sampled inputs and an Rgba16Float storage output".into(),
        ));
    }
    Ok(())
}

impl Decode {
    /// Records the octahedral decode into `encoder` and returns the texture it writes.
    pub(super) fn record(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        packed: &wgpu::Texture,
        depth: &wgpu::Texture,
    ) -> wgpu::Texture {
        let size = packed.size();
        let target = match &self.target {
            Some(target) if target.size() == size => target.clone(),
            _ => {
                let target = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("ackee dlss rr normals"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba16Float,
                    usage: wgpu::TextureUsages::STORAGE_BINDING
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                self.target = Some(target.clone());
                target
            }
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee dlss rr decode"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&mip_0(packed)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mip_0(depth)),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&mip_0(&target)),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee dlss rr decode"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(8), 1);
        drop(pass);
        target
    }

    pub(super) fn new(device: &wgpu::Device) -> Self {
        let sampled = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee dlss rr decode"),
            entries: &[
                sampled(0),
                sampled(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee dlss rr decode"),
            source: wgpu::ShaderSource::Wgsl(DECODE_NORMALS_WGSL.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee dlss rr decode"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee dlss rr decode"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_decode"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self {
            layout,
            pipeline,
            target: None,
        }
    }
}

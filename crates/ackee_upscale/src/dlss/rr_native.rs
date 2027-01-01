//! The Windows side of [`super::DlssRayReconstruction`]: an NGX context of its own on wgpu's
//! D3D12 or Vulkan device, the Ray Reconstruction feature, the octahedral-normal decode and the
//! per-frame evaluation. Submission and resource states work as for Super Resolution (the
//! module documentation of [`crate::dlss`]); the prepare pass binds the guides too.

use std::collections::HashMap;
use std::ffi::c_void;

use super::native::{self, Api, Prepare};
use super::ray_reconstruction::{DECODE_NORMALS_WGSL, NormalRoughness, RayReconstructionGuides};
use super::shim::{
    self, D3d12RrImages, DlssFrame, OptimalSettings, RrCreate, RrEntryPoints, RrFrame, Shim,
    VkRrImages,
};
use crate::{FrameCommands, Quality, UpscaleError, UpscaleInputs};

type Vulkan = wgpu::hal::api::Vulkan;

/// What a Ray Reconstruction feature was created for; a different key recreates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FeatureKey {
    output: [u32; 2],
    /// The render size every evaluation uses (Ray Reconstruction has no dynamic resolution).
    render: [u32; 2],
    quality: Quality,
}

struct Feature {
    handle: *mut c_void,
    key: FeatureKey,
}

/// The compute pass that decodes [`NormalRoughness::Octahedral`] into NGX's layout, and the
/// texture it decodes into.
struct Decode {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    target: Option<wgpu::Texture>,
}

pub(super) struct RrInner {
    shim: &'static Shim,
    rr: &'static RrEntryPoints,
    api: Api,
    device: wgpu::Device,
    context: *mut c_void,
    feature: Option<Feature>,
    pub(super) quality: Quality,
    /// Prepare passes by how many sampled textures they bind (the optional guides vary it).
    prepare: HashMap<u32, Prepare>,
    decode: Option<Decode>,
    /// NGX's answers per output size and mode, which do not change for a device.
    settings: HashMap<([u32; 2], Quality), Option<OptimalSettings>>,
    /// Whether evaluations are spliced into the frame rather than submitted ahead of it.
    splice: bool,
}

// SAFETY: as for Super Resolution's `Inner`: the raw pointers are an NGX context and feature,
// which NGX allows on any thread as long as calls do not overlap, and `RrInner` is only reached
// through `&mut DlssRayReconstruction` (or dropped).
unsafe impl Send for RrInner {}

impl Drop for RrInner {
    fn drop(&mut self) {
        // NGX's release and shutdown need the feature's command buffers finished (on D3D12
        // too, when they were wgpu's).
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        self.release_feature();
        match self.api {
            // SAFETY: the context is live and its feature was just released; the D3D12 destroy
            // waits for the shim's own queue work first.
            Api::D3d12 => unsafe { self.shim.d3d12_destroy_context(self.context) },
            // SAFETY: as above, and the device is idle after the poll.
            Api::Vulkan => unsafe { self.shim.vulkan_destroy_context(self.context) },
        }
    }
}

impl RrInner {
    pub(super) fn new(
        shim: &'static Shim,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
    ) -> Result<Self, UpscaleError> {
        // An interface-1 shim is turned away before NGX is touched.
        let rr = shim.rr()?;
        let (api, context) = if let Some(context) = native::Inner::d3d12_context(shim, device)? {
            (Api::D3d12, context)
        } else if let Some(context) = native::Inner::vulkan_context(shim, device)? {
            (Api::Vulkan, context)
        } else {
            return Err(UpscaleError::Unavailable(
                "DLSS Ray Reconstruction runs on D3D12 and Vulkan; this device is on neither"
                    .into(),
            ));
        };
        let inner = Self {
            shim,
            rr,
            api,
            device: device.clone(),
            context,
            feature: None,
            quality: Quality::default(),
            prepare: HashMap::new(),
            decode: None,
            settings: HashMap::new(),
            splice: native::can_splice(super::splicing(), api, shim),
        };
        // SAFETY: the context was just created and is live; if this fails, dropping `inner`
        // destroys it.
        unsafe { rr.available(context) }?;
        Ok(inner)
    }

    pub(super) fn backend(&self) -> wgpu::Backend {
        match self.api {
            Api::D3d12 => wgpu::Backend::Dx12,
            Api::Vulkan => wgpu::Backend::Vulkan,
        }
    }

    /// Whether evaluations are spliced into the frame rather than submitted ahead of it.
    pub(super) fn splices(&self) -> bool {
        self.splice
    }

    fn query(&self, output: [u32; 2], quality: Quality) -> Option<OptimalSettings> {
        // SAFETY: the context is live for as long as `self`.
        unsafe {
            self.rr
                .optimal_settings(self.context, output, native::ngx_quality(quality))
        }
        .ok()
        .filter(|settings| settings.render_width > 0 && settings.render_height > 0)
    }

    fn settings(&mut self, output: [u32; 2], quality: Quality) -> Option<OptimalSettings> {
        if let Some(settings) = self.settings.get(&(output, quality)) {
            return *settings;
        }
        let settings = self.query(output, quality);
        self.settings.insert((output, quality), settings);
        settings
    }

    pub(super) fn optimal_render_size(
        &self,
        output: [u32; 2],
        quality: Quality,
    ) -> Option<[u32; 2]> {
        self.settings
            .get(&(output, quality))
            .copied()
            .unwrap_or_else(|| self.query(output, quality))
            .map(|s| [s.render_width, s.render_height])
    }

    /// The feature a frame at `render` → `output` needs: DLAA at 1:1, otherwise the chosen
    /// mode if its optimal size is the render size, else whichever mode's is, else the chosen
    /// mode created at the render size itself.
    fn feature_key(&mut self, render: [u32; 2], output: [u32; 2]) -> FeatureKey {
        if render == output {
            return FeatureKey {
                output,
                render,
                quality: Quality::Native,
            };
        }
        let chosen = if self.quality == Quality::Native {
            Quality::default()
        } else {
            self.quality
        };
        let candidates = std::iter::once(chosen).chain(
            Quality::ALL
                .into_iter()
                .filter(move |quality| *quality != Quality::Native && *quality != chosen),
        );
        for quality in candidates {
            if let Some(settings) = self.settings(output, quality)
                && [settings.render_width, settings.render_height] == render
            {
                return FeatureKey {
                    output,
                    render,
                    quality,
                };
            }
        }
        FeatureKey {
            output,
            render,
            quality: chosen,
        }
    }

    fn release_feature(&mut self) {
        let Some(feature) = self.feature.take() else {
            return;
        };
        match self.api {
            Api::D3d12 => {
                // A spliced evaluation is in a list of wgpu's, which the shim cannot wait for.
                if self.splice {
                    let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                }
                // SAFETY: the feature belongs to the context; the shim waits for its own queue
                // work before releasing it, the poll above for wgpu's, and its release function
                // releases any feature.
                unsafe { self.shim.d3d12_release_dlss(self.context, feature.handle) }
            }
            Api::Vulkan => {
                // The feature's last evaluation must have executed.
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                // SAFETY: the feature belongs to the context and the device is idle.
                unsafe { self.shim.vulkan_release_dlss(self.context, feature.handle) }
            }
        }
    }

    /// Makes sure the feature matches `key`, recreating it if not. Returns whether it did.
    fn ensure_feature(
        &mut self,
        queue: &wgpu::Queue,
        key: FeatureKey,
    ) -> Result<bool, UpscaleError> {
        if self
            .feature
            .as_ref()
            .is_some_and(|feature| feature.key == key)
        {
            return Ok(false);
        }
        self.release_feature();
        let desc = RrCreate {
            render_width: key.render[0],
            render_height: key.render[1],
            output_width: key.output[0],
            output_height: key.output[1],
            quality: native::ngx_quality(key.quality),
            flags: shim::FLAG_HDR | shim::FLAG_MV_LOW_RES,
            // Always NGX's packed layout: the octahedral guide is decoded into it.
            roughness_packed: 1,
            // The crate's depth is device depth, 0 near and 1 far.
            hardware_depth: 1,
            preset: 0,
        };
        let handle = match self.api {
            // SAFETY: the context is live; the shim executes the creation on wgpu's queue and
            // waits for it.
            Api::D3d12 => unsafe { self.rr.d3d12_create(self.context, &desc) }?,
            Api::Vulkan => {
                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("ackee dlss rr create"),
                        });
                let (rr, context) = (self.rr, self.context);
                // SAFETY: the encoder is fresh and used only raw; NGX records into its command
                // buffer, which wgpu ends at `finish`, and nothing else touches it meanwhile.
                let handle = unsafe {
                    encoder.as_hal_mut::<Vulkan, _, _>(|encoder| {
                        let encoder = encoder.ok_or_else(|| {
                            UpscaleError::Failed(
                                "the Ray Reconstruction encoder is not a Vulkan encoder".into(),
                            )
                        })?;
                        rr.vulkan_create(context, native::vk_pointer(encoder.raw_handle()), &desc)
                    })
                }?;
                queue.submit([encoder.finish()]);
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                handle
            }
        };
        self.feature = Some(Feature { handle, key });
        Ok(true)
    }

    /// Checks the inputs and guides are what the passes and NGX can take.
    fn validate(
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

    /// Records the octahedral decode into `encoder` and returns the texture it writes.
    fn decode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        packed: &wgpu::Texture,
        depth: &wgpu::Texture,
    ) -> wgpu::Texture {
        let decode = self.decode.get_or_insert_with(|| Decode::new(device));
        let size = packed.size();
        let target = match &decode.target {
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
                decode.target = Some(target.clone());
                target
            }
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee dlss rr decode"),
            layout: &decode.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&mip0(packed)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&mip0(depth)),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&mip0(&target)),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee dlss rr decode"),
            timestamp_writes: crate::stamp().compute(),
        });
        pass.set_pipeline(&decode.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(8), 1);
        drop(pass);
        target
    }

    pub(super) fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn FrameCommands,
        inputs: &UpscaleInputs<'_>,
        guides: &RayReconstructionGuides<'_>,
    ) -> Result<(), UpscaleError> {
        Self::validate(inputs, guides)?;
        let render = inputs.render_size;
        let output = inputs.output_size;

        let key = self.feature_key(render, output);
        let recreated = self.ensure_feature(queue, key)?;
        let feature = self.feature.as_ref().map(|feature| feature.handle);
        let feature = feature.expect("ensure_feature leaves a feature");

        let normals = match guides.normal_roughness {
            NormalRoughness::WorldSpace(texture) => texture.clone(),
            NormalRoughness::Octahedral(packed) => {
                self.decode(device, frame.encoder(), packed, inputs.depth)
            }
        };

        // Sampled in this order, then the output as storage; the optional guides go last so
        // the indices of the others are fixed.
        let mut textures: Vec<&wgpu::Texture> = vec![
            inputs.colour,
            inputs.depth,
            inputs.motion,
            guides.diffuse_albedo,
            guides.specular_albedo,
            &normals,
        ];
        let hit_index = guides.specular_hit_distance.map(|texture| {
            textures.push(texture);
            textures.len() - 1
        });
        let specular_motion_index = guides.specular_motion.map(|texture| {
            textures.push(texture);
            textures.len() - 1
        });
        let sampled = textures.len() as u32;
        textures.push(inputs.output);
        let views: Vec<wgpu::TextureView> = textures.iter().map(|texture| mip0(texture)).collect();
        let prepare = &*self
            .prepare
            .entry(sampled)
            .or_insert_with(|| Prepare::with_sampled(device, sampled));
        let bind_group = prepare.bind_group(device, &views);

        // 1. Put the inputs in the read state and the output in the write state.
        prepare.record(frame.encoder(), &bind_group);

        // 2. Evaluate: spliced into the frame, or submitted after everything so far.
        let matrices = guides.matrices;
        let rr_frame = RrFrame {
            base: DlssFrame {
                jitter_x: inputs.jitter[0],
                jitter_y: -inputs.jitter[1],
                motion_scale_x: -0.5 * render[0] as f32,
                motion_scale_y: 0.5 * render[1] as f32,
                render_width: render[0],
                render_height: render[1],
                reset: i32::from(inputs.reset || recreated),
                frame_time_ms: inputs.delta_seconds * 1000.0,
                pre_exposure: 1.0,
            },
            world_to_view: matrices.map_or([0.0; 16], |m| m.world_to_view),
            view_to_clip: matrices.map_or([0.0; 16], |m| m.view_to_clip),
            has_matrices: i32::from(matrices.is_some()),
        };
        let output_index = views.len() - 1;
        let (shim, rr, context, api) = (self.shim, self.rr, self.context, self.api);
        let result = match api {
            Api::D3d12 => {
                let resource = |index: usize| native::d3d12_resource(textures[index]);
                let optional =
                    |index: Option<usize>| index.map_or(Ok(std::ptr::null_mut()), &resource);
                let images = D3d12RrImages {
                    colour: resource(0)?,
                    depth: resource(1)?,
                    motion: resource(2)?,
                    output: resource(output_index)?,
                    diffuse_albedo: resource(3)?,
                    specular_albedo: resource(4)?,
                    normals: resource(5)?,
                    roughness: std::ptr::null_mut(),
                    specular_hit_distance: optional(hit_index)?,
                    specular_motion: optional(specular_motion_index)?,
                };
                if self.splice {
                    native::raw_commands(device, api, "ackee dlss rr", |list| {
                        let on_list = shim.on_list().ok_or_else(|| {
                            UpscaleError::Failed(
                                "the shim records no D3D12 evaluation into a list".into(),
                            )
                        })?;
                        // SAFETY: the list is recording; the resources are alive (the caller
                        // holds the inputs and guides, `self` the decoded normals) and in the
                        // states NGX needs once the pass above has run, which comes first in
                        // the frame; the pass below keeps them alive until the list has run.
                        unsafe { on_list.rr(context, list, feature, &images, &rr_frame) }
                    })
                    .map(|commands| frame.splice(commands))
                } else {
                    native::submit_early(device, queue, frame, "ackee after dlss rr");
                    // SAFETY: the resources are alive and were left in the states NGX needs by
                    // the pass submitted above; the pass below keeps them alive until NGX's
                    // list has executed.
                    unsafe { rr.d3d12_evaluate(context, feature, &images, &rr_frame) }
                }
            }
            Api::Vulkan => {
                let image = |index: usize| {
                    native::vk_image(textures[index], &views[index], index == output_index)
                };
                let colour = image(0)?;
                let depth = image(1)?;
                let motion = image(2)?;
                let out = image(output_index)?;
                let diffuse = image(3)?;
                let specular = image(4)?;
                let normal = image(5)?;
                let hit = hit_index.map(image).transpose()?;
                let specular_motion = specular_motion_index.map(image).transpose()?;
                let pointer = |image: &Option<shim::VkImage>| {
                    image
                        .as_ref()
                        .map_or(std::ptr::null(), |image| image as *const shim::VkImage)
                };
                let images = VkRrImages {
                    colour: &colour,
                    depth: &depth,
                    motion: &motion,
                    output: &out,
                    diffuse_albedo: &diffuse,
                    specular_albedo: &specular,
                    normals: &normal,
                    roughness: std::ptr::null(),
                    specular_hit_distance: pointer(&hit),
                    specular_motion: pointer(&specular_motion),
                };
                if !self.splice {
                    native::submit_early(device, queue, frame, "ackee after dlss rr");
                }
                let commands = native::raw_commands(device, api, "ackee dlss rr", |buffer| {
                    // SAFETY: the command buffer is recording; the images are alive and in the
                    // layouts NGX needs once the pass above has run, and the pass below holds
                    // them until the command buffer has executed.
                    unsafe { rr.vulkan_evaluate(context, buffer, feature, &images, &rr_frame) }
                });
                commands.map(|commands| {
                    if self.splice {
                        frame.splice(commands);
                    } else {
                        queue.submit([commands]);
                    }
                })
            }
        };

        // 3. Keep everything alive until NGX's work has run, and order what follows after it.
        prepare.record(frame.encoder(), &bind_group);
        result
    }
}

/// A view of a texture's first mip and layer, the only one NGX reads or writes.
fn mip0(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("ackee dlss rr"),
        base_mip_level: 0,
        mip_level_count: Some(1),
        base_array_layer: 0,
        array_layer_count: Some(1),
        dimension: Some(wgpu::TextureViewDimension::D2),
        ..Default::default()
    })
}

impl Decode {
    fn new(device: &wgpu::Device) -> Self {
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

//! The Windows side of [`super::DlssFrameGeneration`]: an NGX context of its own on wgpu's
//! D3D12 or Vulkan device, the Frame Generation feature, the passes around it (the copy into
//! NGX's backbuffer and the UI composite into the output) and the per-frame evaluation.
//! Submission and resource states work as for Super Resolution (the module documentation of
//! [`crate::dlss`]).

use std::collections::HashMap;
use std::ffi::c_void;

use super::dlssg::{
    self, COMPOSITE_WGSL, CURRENT_FORMATS, EXPORT_COMPUTE_WGSL, EXPORT_DRAW_WGSL,
    FrameGenerationCamera, IMPORT_WGSL,
};
use super::native::{self, Api, Prepare};
use super::shim::{D3d12FgImages, FgCreate, FgEntryPoints, FgFrame, Shim, VkFgImages};
use crate::frame_generation::InterpolationInputs;
use crate::{FrameCommands, UpscaleError};

type Vulkan = wgpu::hal::api::Vulkan;

/// `DXGI_FORMAT_R8G8B8A8_UNORM`.
const DXGI_RGBA8_UNORM: u32 = 28;
/// `DXGI_FORMAT_R16G16B16A16_FLOAT`.
const DXGI_RGBA16_FLOAT: u32 = 10;

struct Feature {
    handle: *mut c_void,
    desc: FgCreate,
    /// The depth and motion textures' size the feature was created for.
    pool: [u32; 2],
}

/// NGX's backbuffer (the copy of `current`) and the texture it writes the generated frame to.
struct Targets {
    size: [u32; 2],
    format: wgpu::TextureFormat,
    backbuffer: wgpu::Texture,
    generated: wgpu::Texture,
}

/// A bind group layout and the pipeline that uses it.
struct Pass<P> {
    layout: wgpu::BindGroupLayout,
    pipeline: P,
}

/// The passes around NGX, built on first use for each format they are needed for.
#[derive(Default)]
struct Passes {
    /// By backbuffer format and whether to encode sRGB.
    import: HashMap<(wgpu::TextureFormat, bool), Pass<wgpu::ComputePipeline>>,
    /// By output format, whether to decode sRGB and whether there is a UI.
    export_compute: HashMap<(wgpu::TextureFormat, bool, bool), Pass<wgpu::ComputePipeline>>,
    /// As `export_compute`, for render-attachment outputs.
    export_draw: HashMap<(wgpu::TextureFormat, bool, bool), Pass<wgpu::RenderPipeline>>,
    /// By the storage format bound last (NGX's generated frame).
    prepare: HashMap<wgpu::TextureFormat, Prepare>,
}

pub(super) struct FgInner {
    shim: &'static Shim,
    fg: &'static FgEntryPoints,
    api: Api,
    device: wgpu::Device,
    context: *mut c_void,
    feature: Option<Feature>,
    targets: Option<Targets>,
    passes: Passes,
    /// The 1x1 transparent texture bound when there is no UI.
    no_ui: wgpu::Texture,
    /// The next frame's camera, taken by `record`.
    pub(super) camera: Option<FrameGenerationCamera>,
    pub(super) not_rendering_game_frames: bool,
    /// Whether evaluations are spliced into the frame rather than submitted ahead of it.
    splice: bool,
}

// SAFETY: as for Super Resolution's `Inner`: the raw pointers are an NGX context and feature,
// which NGX allows on any thread as long as calls do not overlap, and `FgInner` is only reached
// through `&mut DlssFrameGeneration` (or dropped).
unsafe impl Send for FgInner {}

impl Drop for FgInner {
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

/// The adapter's LUID as Vulkan reports it, for the hardware-scheduling check.
fn vulkan_luid(device: &wgpu::Device) -> Option<[u8; 8]> {
    // SAFETY: the device is only read for its instance and physical device, which are used
    // within this call while the device is alive.
    let hal = unsafe { device.as_hal::<Vulkan>() }?;
    let instance = hal.shared_instance().raw_instance();
    let mut id = ash::vk::PhysicalDeviceIDProperties::default();
    let mut properties = ash::vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    // SAFETY: the physical device belongs to the instance, and the structure chain is ours
    // and well formed. wgpu requires Vulkan 1.1, where the query is core.
    unsafe { instance.get_physical_device_properties2(hal.raw_physical_device(), &mut properties) };
    (id.device_luid_valid == ash::vk::TRUE).then_some(id.device_luid)
}

/// A texture of one mip and layer for the passes and NGX.
fn target(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// A view of a texture's first mip and layer, the only one NGX and the passes touch.
fn mip0(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("ackee dlss fg"),
        base_mip_level: 0,
        mip_level_count: Some(1),
        base_array_layer: 0,
        array_layer_count: Some(1),
        dimension: Some(wgpu::TextureViewDimension::D2),
        ..Default::default()
    })
}

fn sampled_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn storage_entry(binding: u32, format: wgpu::TextureFormat) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

fn wgsl_bool(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

fn compute_pass(
    device: &wgpu::Device,
    label: &str,
    source: String,
    entry: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> Pass<wgpu::ComputePipeline> {
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        module: &module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    });
    Pass { layout, pipeline }
}

impl Passes {
    fn import(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        encode: bool,
    ) -> &Pass<wgpu::ComputePipeline> {
        self.import.entry((format, encode)).or_insert_with(|| {
            let source = IMPORT_WGSL
                .replace("{FORMAT}", dlssg::storage_format_name(format))
                .replace("{ENCODE}", wgsl_bool(encode));
            compute_pass(
                device,
                "ackee dlss fg import",
                source,
                "cs_import",
                &[
                    sampled_entry(0, wgpu::ShaderStages::COMPUTE),
                    storage_entry(1, format),
                ],
            )
        })
    }

    fn export_compute(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        decode: bool,
        ui: bool,
    ) -> &Pass<wgpu::ComputePipeline> {
        self.export_compute
            .entry((format, decode, ui))
            .or_insert_with(|| {
                let source = format!(
                    "{}{}",
                    COMPOSITE_WGSL
                        .replace("{DECODE}", wgsl_bool(decode))
                        .replace("{UI}", wgsl_bool(ui)),
                    EXPORT_COMPUTE_WGSL.replace("{FORMAT}", dlssg::storage_format_name(format))
                );
                compute_pass(
                    device,
                    "ackee dlss fg composite",
                    source,
                    "cs_export",
                    &[
                        sampled_entry(0, wgpu::ShaderStages::COMPUTE),
                        sampled_entry(1, wgpu::ShaderStages::COMPUTE),
                        storage_entry(2, format),
                    ],
                )
            })
    }

    fn export_draw(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        decode: bool,
        ui: bool,
    ) -> &Pass<wgpu::RenderPipeline> {
        self.export_draw
            .entry((format, decode, ui))
            .or_insert_with(|| {
                let label = "ackee dlss fg composite (draw)";
                let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some(label),
                    entries: &[
                        sampled_entry(0, wgpu::ShaderStages::FRAGMENT),
                        sampled_entry(1, wgpu::ShaderStages::FRAGMENT),
                    ],
                });
                let source = format!(
                    "{}{EXPORT_DRAW_WGSL}",
                    COMPOSITE_WGSL
                        .replace("{DECODE}", wgsl_bool(decode))
                        .replace("{UI}", wgsl_bool(ui)),
                );
                let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some(label),
                    source: wgpu::ShaderSource::Wgsl(source.into()),
                });
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(label),
                        bind_group_layouts: &[Some(&layout)],
                        immediate_size: 0,
                    });
                let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs_export"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fs_export"),
                        compilation_options: Default::default(),
                        targets: &[Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                Pass { layout, pipeline }
            })
    }
}

fn check(condition: bool, what: &str) -> Result<(), UpscaleError> {
    if condition {
        Ok(())
    } else {
        Err(UpscaleError::Failed(format!(
            "dlss frame generation: {what}"
        )))
    }
}

fn fits(size: [u32; 2], texture: &wgpu::Texture) -> bool {
    size[0] <= texture.width() && size[1] <= texture.height()
}

fn is_size(size: [u32; 2], texture: &wgpu::Texture) -> bool {
    size[0] == texture.width() && size[1] == texture.height()
}

/// Whether the output is written by the compute composite (a storage format with
/// `STORAGE_BINDING`) rather than a draw.
fn direct_output(output: &wgpu::Texture) -> bool {
    matches!(
        output.format(),
        wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba16Float
    ) && output
        .usage()
        .contains(wgpu::TextureUsages::STORAGE_BINDING)
}

/// Checks the inputs are what the passes and NGX can take (the FSR 3 generator's rules).
fn validate(inputs: &InterpolationInputs<'_>) -> Result<(), UpscaleError> {
    let render_size = inputs.render_size;
    let display_size = inputs.output_size;
    check(
        fits(render_size, inputs.depth),
        "the render size is larger than the depth texture",
    )?;
    check(
        fits(render_size, inputs.motion),
        "the render size is larger than the motion texture",
    )?;
    check(
        inputs.depth.format() == wgpu::TextureFormat::R32Float,
        "the depth is not R32Float",
    )?;
    check(
        [inputs.depth, inputs.motion, inputs.current]
            .iter()
            .all(|texture| {
                texture
                    .usage()
                    .contains(wgpu::TextureUsages::TEXTURE_BINDING)
            }),
        "the current frame, depth and motion need TEXTURE_BINDING",
    )?;
    check(
        is_size(display_size, inputs.current),
        "the current frame is not the output size",
    )?;
    check(
        CURRENT_FORMATS.contains(&inputs.current.format()),
        "the current frame's format is not supported",
    )?;
    if let Some(ui) = inputs.ui {
        check(is_size(display_size, ui), "the UI is not the output size")?;
        check(
            ui.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING),
            "the UI lacks TEXTURE_BINDING",
        )?;
    }
    check(
        fits(display_size, inputs.output),
        "the output size is larger than the output texture",
    )?;
    check(
        direct_output(inputs.output)
            || (CURRENT_FORMATS.contains(&inputs.output.format())
                && inputs
                    .output
                    .usage()
                    .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)),
        "the output is neither an Rgba8Unorm or Rgba16Float storage texture nor a supported \
         render attachment",
    )
}

impl FgInner {
    pub(super) fn new(
        shim: &'static Shim,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
    ) -> Result<Self, UpscaleError> {
        // An interface-1 or -2 shim is turned away before NGX is touched.
        let fg = shim.fg()?;
        let (api, context) = if let Some(context) = native::Inner::d3d12_context(shim, device)? {
            (Api::D3d12, context)
        } else if let Some(context) = native::Inner::vulkan_context(shim, device)? {
            (Api::Vulkan, context)
        } else {
            return Err(UpscaleError::Unavailable(
                "DLSS Frame Generation runs on D3D12 and Vulkan; this device is on neither".into(),
            ));
        };
        let no_ui = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee dlss fg no ui"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let inner = Self {
            shim,
            fg,
            api,
            device: device.clone(),
            context,
            feature: None,
            targets: None,
            passes: Passes::default(),
            no_ui,
            camera: None,
            not_rendering_game_frames: false,
            splice: native::can_splice(super::splicing(), api, shim),
        };
        let luid = match api {
            Api::D3d12 => None,
            Api::Vulkan => vulkan_luid(device),
        };
        // SAFETY: the context was just created and is live; if this fails, dropping `inner`
        // destroys it.
        unsafe { fg.available(context, luid) }?;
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

    pub(super) fn release(&mut self) {
        if self.api == Api::Vulkan || self.splice {
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        }
        self.release_feature();
        self.targets = None;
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
                // work before releasing it, and the poll above for wgpu's.
                unsafe { self.fg.d3d12_release(self.context, feature.handle) }
            }
            Api::Vulkan => {
                // The feature's last evaluation must have executed.
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                // SAFETY: the feature belongs to the context and the device is idle.
                unsafe { self.fg.vulkan_release(self.context, feature.handle) }
            }
        }
    }

    /// Makes sure the feature fits this frame, recreating it if not, and returns whether it
    /// did. A render size that changes inside the same depth and motion textures makes the
    /// feature dynamic-resolution from then on.
    fn ensure_feature(
        &mut self,
        queue: &wgpu::Queue,
        output: [u32; 2],
        render: [u32; 2],
        pool: [u32; 2],
        backbuffer_format: u32,
    ) -> Result<bool, UpscaleError> {
        let mut desc = FgCreate {
            output_width: output[0],
            output_height: output[1],
            render_width: render[0],
            render_height: render[1],
            backbuffer_format,
            dynamic_resolution: 0,
        };
        if let Some(feature) = &self.feature {
            let same = feature.pool == pool
                && feature.desc.output_width == output[0]
                && feature.desc.output_height == output[1]
                && feature.desc.backbuffer_format == backbuffer_format;
            if same
                && (feature.desc.dynamic_resolution != 0
                    || [feature.desc.render_width, feature.desc.render_height] == render)
            {
                return Ok(false);
            }
            if same {
                desc.dynamic_resolution = 1;
                desc.render_width = pool[0];
                desc.render_height = pool[1];
            }
        }
        self.release_feature();
        let handle = match self.api {
            // SAFETY: the context is live; the shim executes the creation on wgpu's queue and
            // waits for it.
            Api::D3d12 => unsafe { self.fg.d3d12_create(self.context, &desc) }?,
            Api::Vulkan => {
                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("ackee dlss fg create"),
                        });
                let (fg, context) = (self.fg, self.context);
                // SAFETY: the encoder is fresh and used only raw; NGX records into its command
                // buffer, which wgpu ends at `finish`, and nothing else touches it meanwhile.
                let handle = unsafe {
                    encoder.as_hal_mut::<Vulkan, _, _>(|encoder| {
                        let encoder = encoder.ok_or_else(|| {
                            UpscaleError::Failed(
                                "the Frame Generation encoder is not a Vulkan encoder".into(),
                            )
                        })?;
                        fg.vulkan_create(context, native::vk_pointer(encoder.raw_handle()), &desc)
                    })
                }?;
                queue.submit([encoder.finish()]);
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                handle
            }
        };
        self.feature = Some(Feature { handle, desc, pool });
        Ok(true)
    }

    /// The backbuffer and generated-frame textures for this frame's size and format.
    fn targets(
        &mut self,
        device: &wgpu::Device,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> (wgpu::Texture, wgpu::Texture) {
        match &self.targets {
            Some(targets) if targets.size == size && targets.format == format => {}
            _ => {
                self.targets = Some(Targets {
                    size,
                    format,
                    backbuffer: target(device, "ackee dlss fg backbuffer", size, format),
                    generated: target(device, "ackee dlss fg generated", size, format),
                });
            }
        }
        let targets = self.targets.as_ref().expect("the targets were just made");
        (targets.backbuffer.clone(), targets.generated.clone())
    }

    pub(super) fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn FrameCommands,
        inputs: &InterpolationInputs<'_>,
    ) -> Result<(), UpscaleError> {
        let camera = self.camera.take();
        let render = inputs.render_size;
        let output = inputs.output_size;
        if render.contains(&0) || output.contains(&0) {
            return Ok(());
        }
        validate(inputs)?;
        let constants = dlssg::camera_constants(
            camera.as_ref(),
            inputs.near,
            inputs.far,
            inputs.vertical_fov,
            output[0] as f32 / output[1] as f32,
        )?;

        let current_format = inputs.current.format();
        let working = dlssg::working_format(current_format);
        let srgb = current_format.is_srgb();
        let backbuffer_format = match self.api {
            Api::D3d12 if working == wgpu::TextureFormat::Rgba8Unorm => DXGI_RGBA8_UNORM,
            Api::D3d12 => DXGI_RGBA16_FLOAT,
            Api::Vulkan => native::vk_format(working)?,
        };
        let pool = [inputs.depth.width(), inputs.depth.height()];
        let recreated = self.ensure_feature(queue, output, render, pool, backbuffer_format)?;
        let feature = self.feature.as_ref().map(|feature| feature.handle);
        let feature = feature.expect("ensure_feature leaves a feature");
        let (backbuffer, generated) = self.targets(device, output, working);
        let groups = [output[0].div_ceil(8), output[1].div_ceil(8)];

        // 1. Copy the frame into NGX's backbuffer.
        let current_view = mip0(inputs.current);
        let backbuffer_view = mip0(&backbuffer);
        {
            let import = self.passes.import(device, working, srgb);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee dlss fg import"),
                layout: &import.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&current_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&backbuffer_view),
                    },
                ],
            });
            let mut pass = frame
                .encoder()
                .begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("ackee dlss fg import"),
                    timestamp_writes: crate::stamp().compute(),
                });
            pass.set_pipeline(&import.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups[0], groups[1], 1);
        }

        // 2. Put NGX's inputs in the read state and its output in the write state.
        let textures = [&backbuffer, inputs.depth, inputs.motion, &generated];
        let views: Vec<wgpu::TextureView> = textures.iter().map(|texture| mip0(texture)).collect();
        let prepare = &*self
            .passes
            .prepare
            .entry(working)
            .or_insert_with(|| Prepare::with_sampled_and_storage(device, 3, working));
        let bind_group = prepare.bind_group(device, &views);
        prepare.record(frame.encoder(), &bind_group);

        // 3. Evaluate: spliced into the frame, or submitted after everything so far.
        let fg_frame = FgFrame {
            clip_to_prev_clip: constants.clip_to_prev_clip,
            prev_clip_to_clip: constants.prev_clip_to_clip,
            view_to_clip: constants.view_to_clip,
            clip_to_view: constants.clip_to_view,
            camera_position: constants.position,
            camera_up: constants.up,
            camera_right: constants.right,
            camera_forward: constants.forward,
            near_plane: inputs.near,
            far_plane: inputs.far,
            vertical_fov: inputs.vertical_fov,
            aspect_ratio: output[0] as f32 / output[1] as f32,
            jitter_x: inputs.jitter[0],
            jitter_y: -inputs.jitter[1],
            // NGX's motion is in pixels of the motion texture's valid rectangle (the render
            // size), as its programming guide says; normalised motion scores as badly as none.
            motion_scale_x: -0.5 * render[0] as f32,
            motion_scale_y: 0.5 * render[1] as f32,
            render_width: render[0],
            render_height: render[1],
            reset: i32::from(inputs.reset || recreated),
            depth_inverted: 0,
            colour_hdr: i32::from(dlssg::is_hdr(inputs.transfer_function)),
            not_rendering_game_frames: i32::from(self.not_rendering_game_frames),
            orthographic: 0,
        };
        let (shim, fg, context, api, splice) =
            (self.shim, self.fg, self.context, self.api, self.splice);
        let result = match api {
            Api::D3d12 => {
                let images = D3d12FgImages {
                    backbuffer: native::d3d12_resource(&backbuffer)?,
                    depth: native::d3d12_resource(inputs.depth)?,
                    motion: native::d3d12_resource(inputs.motion)?,
                    output: native::d3d12_resource(&generated)?,
                    hudless: std::ptr::null_mut(),
                    ui: std::ptr::null_mut(),
                };
                if splice {
                    native::raw_commands(device, api, "ackee dlss fg", |list| {
                        let on_list = shim.on_list().ok_or_else(|| {
                            UpscaleError::Failed(
                                "the shim records no D3D12 evaluation into a list".into(),
                            )
                        })?;
                        // SAFETY: the list is recording; the resources are alive (the caller
                        // holds the depth and motion, `self` the backbuffer and generated
                        // frame) and in the states NGX needs once the pass above has run,
                        // which comes first in the frame; the pass below keeps them alive until
                        // the list has executed.
                        unsafe { on_list.fg(context, list, feature, &images, &fg_frame) }
                    })
                    .map(|commands| frame.splice(commands))
                } else {
                    native::submit_early(device, queue, frame, "ackee after dlss fg");
                    // SAFETY: the resources are alive and were left in the states NGX needs by
                    // the pass submitted above; the pass below keeps them alive until NGX's
                    // list has executed.
                    unsafe { fg.d3d12_evaluate(context, feature, &images, &fg_frame) }
                }
            }
            Api::Vulkan => {
                let image = |index: usize| {
                    let storage = textures[index]
                        .usage()
                        .contains(wgpu::TextureUsages::STORAGE_BINDING);
                    native::vk_image(textures[index], &views[index], storage)
                };
                let backbuffer_image = image(0)?;
                let depth = image(1)?;
                let motion = image(2)?;
                let out = image(3)?;
                let images = VkFgImages {
                    backbuffer: &backbuffer_image,
                    depth: &depth,
                    motion: &motion,
                    output: &out,
                    hudless: std::ptr::null(),
                    ui: std::ptr::null(),
                };
                if !splice {
                    native::submit_early(device, queue, frame, "ackee after dlss fg");
                }
                let commands = native::raw_commands(device, api, "ackee dlss fg", |buffer| {
                    // SAFETY: the command buffer is recording; the images are alive and in the
                    // layouts NGX needs once the pass above has run, and the pass below holds
                    // them until the command buffer has executed.
                    unsafe { fg.vulkan_evaluate(context, buffer, feature, &images, &fg_frame) }
                });
                commands.map(|commands| {
                    if splice {
                        frame.splice(commands);
                    } else {
                        queue.submit([commands]);
                    }
                })
            }
        };

        // 4. Keep everything alive until NGX's work has run, and order what follows after it.
        prepare.record(frame.encoder(), &bind_group);
        result?;

        // 5. The UI over the generated frame, into the output.
        let generated_view = &views[3];
        let ui_view = mip0(inputs.ui.unwrap_or(&self.no_ui));
        let has_ui = inputs.ui.is_some();
        let output_view = mip0(inputs.output);
        let output_format = inputs.output.format();
        let entries = |with_output: bool| {
            let mut entries = vec![
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(generated_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&ui_view),
                },
            ];
            if with_output {
                entries.push(wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&output_view),
                });
            }
            entries
        };
        if direct_output(inputs.output) {
            let export = self
                .passes
                .export_compute(device, output_format, srgb, has_ui);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee dlss fg composite"),
                layout: &export.layout,
                entries: &entries(true),
            });
            let mut pass = frame
                .encoder()
                .begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("ackee dlss fg composite"),
                    timestamp_writes: crate::stamp().compute(),
                });
            pass.set_pipeline(&export.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups[0], groups[1], 1);
        } else {
            let export = self.passes.export_draw(device, output_format, srgb, has_ui);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee dlss fg composite"),
                layout: &export.layout,
                entries: &entries(false),
            });
            let mut pass = frame
                .encoder()
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ackee dlss fg composite"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &output_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: crate::stamp().render(),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            pass.set_viewport(0.0, 0.0, output[0] as f32, output[1] as f32, 0.0, 1.0);
            pass.set_pipeline(&export.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        Ok(())
    }
}

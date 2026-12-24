//! The Windows side of [`super::Dlss`]: an NGX context on wgpu's D3D12 or Vulkan device, the
//! DLSS feature, and the per-frame evaluation (see the module documentation for how the
//! evaluation reaches the GPU and how resource states are arranged).

use std::collections::HashMap;
use std::ffi::c_void;

use ash::vk::Handle as _;
use windows_core::Interface as _;

use super::model::{self, DlssModel, preset};
use super::shim::{self, DlssCreate, DlssFrame, OptimalSettings, Shim};
use crate::{FrameCommands, Quality, UpscaleError, UpscaleInputs};

type Dx12 = wgpu::hal::api::Dx12;
type Vulkan = wgpu::hal::api::Vulkan;

/// Binds nothing it reads: the pass exists for the states its bindings put resources in.
pub(super) const PREPARE_SHADER: &str = "@compute @workgroup_size(1)\nfn cs_prepare() {}\n";

/// Which API NGX runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Api {
    D3d12,
    Vulkan,
}

/// What a DLSS feature was created for; a different key recreates it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FeatureKey {
    output: [u32; 2],
    /// The render size the feature was created at (NGX's optimal size for the mode).
    render: [u32; 2],
    quality: Quality,
    /// The Super Resolution render preset asked for ([`DlssModel::super_resolution_preset`]),
    /// which NGX reads only at creation: a new model is a new feature.
    preset: u32,
}

impl FeatureKey {
    /// What the CNN check's answer depends on: the sizes and the mode, not the preset.
    fn sizes(&self) -> ([u32; 2], [u32; 2], Quality) {
        (self.output, self.render, self.quality)
    }
}

struct Feature {
    handle: *mut c_void,
    key: FeatureKey,
    /// The model the feature runs ([`super::Dlss::active_model`]).
    model: DlssModel,
}

/// The pass that puts DLSS's inputs and output in the states NGX expects.
#[derive(Debug)]
pub(super) struct Prepare {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
}

pub(super) struct Inner {
    shim: &'static Shim,
    api: Api,
    device: wgpu::Device,
    context: *mut c_void,
    feature: Option<Feature>,
    pub(super) quality: Quality,
    pub(super) model: DlssModel,
    /// Whether NGX took the CNN preset, per feature size and mode, so switching back and forth
    /// checks once.
    cnn_honoured: HashMap<([u32; 2], [u32; 2], Quality), bool>,
    prepare: Prepare,
    exposure: wgpu::Texture,
    /// NGX's answers per output size and mode, which do not change for a device.
    settings: HashMap<([u32; 2], Quality), Option<OptimalSettings>>,
    /// Whether evaluations are spliced into the frame rather than submitted ahead of it.
    splice: bool,
}

// SAFETY: the raw pointers are an NGX context and feature, which NGX allows on any thread as
// long as calls do not overlap. `Inner` is only reached through `&mut Dlss` (or dropped), so
// calls on it never overlap.
unsafe impl Send for Inner {}

impl Drop for Inner {
    fn drop(&mut self) {
        // NGX's release and shutdown need the feature's command buffers finished: on Vulkan,
        // and on D3D12 whenever an evaluation went into a list of wgpu's, which the shim does
        // not track.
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

pub(super) fn ngx_quality(quality: Quality) -> i32 {
    quality.index() as i32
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

/// A texture and its mip-0 view as NGX sees them on Vulkan.
pub(super) fn vk_image(
    texture: &wgpu::Texture,
    view: &wgpu::TextureView,
    read_write: bool,
) -> Result<shim::VkImage, UpscaleError> {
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
    let size = texture.size();
    Ok(shim::VkImage {
        image_view,
        image,
        format: vk_format(texture.format())?,
        width: size.width,
        height: size.height,
        read_write: u32::from(read_write),
    })
}

/// A dispatchable Vulkan handle as the pointer the shim takes.
pub(super) fn vk_pointer(handle: impl ash::vk::Handle) -> *mut c_void {
    handle.as_raw() as usize as *mut c_void
}

/// Records NGX's commands into an encoder of their own, which holds nothing else (wgpu 30
/// takes an encoder's commands from wgpu or from raw calls, never both): `record` is handed the
/// encoder's `ID3D12GraphicsCommandList*` on D3D12 (the patched wgpu-hal's
/// `raw_command_list`, 28e) or its `VkCommandBuffer` on Vulkan. The finished command buffer is
/// spliced into the frame, or submitted, by the caller.
pub(super) fn raw_commands(
    device: &wgpu::Device,
    api: Api,
    label: &'static str,
    record: impl FnOnce(*mut c_void) -> Result<(), UpscaleError>,
) -> Result<wgpu::CommandBuffer, UpscaleError> {
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    let not = |what: &str| UpscaleError::Failed(format!("{label}: the encoder is not {what}"));
    // SAFETY: the encoder is fresh and used only raw; NGX records into its list or command
    // buffer, which wgpu ends at `finish`, and nothing else touches it meanwhile. The caller
    // keeps every resource NGX is given alive, and in the state NGX expects, until the command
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
                record(vk_pointer(encoder.raw_handle()))
            }),
        }
    };
    result.map(|()| encoder.finish())
}

/// Submits what the frame's encoder holds so far and carries on in a fresh one: the path for a
/// shim whose D3D12 evaluation submits itself (interface 5 and older), and for
/// `ACKEE_DLSS_SPLICE=off`.
pub(super) fn submit_early(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    frame: &mut dyn FrameCommands,
    label: &'static str,
) {
    let previous = std::mem::replace(
        frame.encoder(),
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) }),
    );
    queue.submit([previous.finish()]);
}

/// Whether NGX's work on `api` can be spliced into the frame: always on Vulkan, whose
/// evaluations have always recorded into a command buffer the caller gives, and on D3D12 with
/// an interface-6 shim; never with splicing turned off ([`super::splicing`]).
pub(super) fn can_splice(enabled: bool, api: Api, shim: &Shim) -> bool {
    enabled && (api == Api::Vulkan || shim.on_list().is_some())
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

/// The images of one Super Resolution evaluation, as NGX is given them on each API.
enum SrImages {
    /// Colour, depth, motion, exposure and output, as `ID3D12Resource*`.
    D3d12([*mut c_void; 5]),
    /// The same, as NGX's Vulkan image descriptions.
    Vulkan(Box<[shim::VkImage; 5]>),
}

impl Inner {
    pub(super) fn new(
        shim: &'static Shim,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
    ) -> Result<Self, UpscaleError> {
        let (api, context) = if let Some(context) = Self::d3d12_context(shim, device)? {
            (Api::D3d12, context)
        } else if let Some(context) = Self::vulkan_context(shim, device)? {
            (Api::Vulkan, context)
        } else {
            return Err(UpscaleError::Unavailable(
                "DLSS runs on D3D12 and Vulkan; this device is on neither".into(),
            ));
        };
        let exposure = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee dlss exposure"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        Ok(Self {
            shim,
            api,
            device: device.clone(),
            context,
            feature: None,
            quality: Quality::default(),
            model: DlssModel::default(),
            cnn_honoured: HashMap::new(),
            prepare: Prepare::new(device),
            exposure,
            settings: HashMap::new(),
            splice: can_splice(super::splicing(), api, shim),
        })
    }

    /// Whether evaluations are spliced into the frame ([`crate::Upscaler::record_into`])
    /// rather than submitted ahead of it.
    pub(super) fn splices(&self) -> bool {
        self.splice
    }

    pub(super) fn d3d12_context(
        shim: &'static Shim,
        device: &wgpu::Device,
    ) -> Result<Option<*mut c_void>, UpscaleError> {
        let (raw_device, raw_queue) = {
            // SAFETY: the device and queue are only read for their pointers, which the shim
            // AddRefs and keeps for as long as the NGX context lives.
            let Some(hal) = (unsafe { device.as_hal::<Dx12>() }) else {
                return Ok(None);
            };
            (hal.raw_device().as_raw(), hal.raw_queue().as_raw())
        };
        // SAFETY: both pointers are live D3D12 objects of one device (the queue is wgpu's
        // direct queue on it).
        unsafe { shim.d3d12_create_context(raw_device, raw_queue) }.map(Some)
    }

    pub(super) fn vulkan_context(
        shim: &'static Shim,
        device: &wgpu::Device,
    ) -> Result<Option<*mut c_void>, UpscaleError> {
        // SAFETY: the device is only read for its handles, and the NGX context made from them
        // is destroyed (in `Drop`) before `Inner` lets go of its clone of the device.
        let Some(hal) = (unsafe { device.as_hal::<Vulkan>() }) else {
            return Ok(None);
        };
        let shared = hal.shared_instance();
        let instance = vk_pointer(shared.raw_instance().handle());
        let physical_device = vk_pointer(hal.raw_physical_device());

        // NGX needs its extensions enabled when the instance and device were created.
        let mut missing = Vec::new();
        let enabled_instance = shared.extensions();
        for extension in shim.vulkan_instance_extensions()? {
            if !enabled_instance.contains(&extension.as_c_str()) {
                missing.push(extension.to_string_lossy().into_owned());
            }
        }
        let enabled_device = hal.enabled_device_extensions();
        // SAFETY: the instance and physical device are live and belong together.
        for extension in unsafe { shim.vulkan_device_extensions(instance, physical_device) }? {
            if !enabled_device.contains(&extension.as_c_str()) {
                missing.push(extension.to_string_lossy().into_owned());
            }
        }
        if !missing.is_empty() {
            return Err(UpscaleError::Unavailable(format!(
                "the Vulkan instance or device was created without {} (create them with \
                 ackee_upscale::dlss::create_vulkan_instance and request_vulkan_device)",
                missing.join(", ")
            )));
        }

        let get_instance_proc_addr = shared.entry().static_fn().get_instance_proc_addr;
        let get_device_proc_addr = shared.raw_instance().fp_v1_0().get_device_proc_addr;
        // SAFETY: the handles are wgpu's live instance, physical device and device, created
        // with every extension NGX asked for (checked above), and the function pointers are
        // the ones the instance was loaded with.
        unsafe {
            shim.vulkan_create_context(
                instance,
                physical_device,
                vk_pointer(hal.raw_device().handle()),
                get_instance_proc_addr as *mut c_void,
                get_device_proc_addr as *mut c_void,
            )
        }
        .map(Some)
    }

    /// The model the live feature runs, and the preset it was created with.
    pub(super) fn active(&self) -> Option<(DlssModel, u32)> {
        self.feature
            .as_ref()
            .map(|feature| (feature.model, feature.key.preset))
    }

    pub(super) fn backend(&self) -> wgpu::Backend {
        match self.api {
            Api::D3d12 => wgpu::Backend::Dx12,
            Api::Vulkan => wgpu::Backend::Vulkan,
        }
    }

    fn settings(&mut self, output: [u32; 2], quality: Quality) -> Option<OptimalSettings> {
        let (shim, context) = (self.shim, self.context);
        *self.settings.entry((output, quality)).or_insert_with(|| {
            // SAFETY: the context is live for as long as `self`.
            unsafe { shim.optimal_settings(context, output, ngx_quality(quality)) }
                .ok()
                .filter(|settings| settings.render_width > 0 && settings.render_height > 0)
        })
    }

    pub(super) fn optimal_render_size(
        &self,
        output: [u32; 2],
        quality: Quality,
    ) -> Option<[u32; 2]> {
        if let Some(settings) = self.settings.get(&(output, quality)) {
            return settings.map(|s| [s.render_width, s.render_height]);
        }
        // SAFETY: the context is live for as long as `self`.
        unsafe {
            self.shim
                .optimal_settings(self.context, output, ngx_quality(quality))
        }
        .ok()
        .filter(|s| s.render_width > 0 && s.render_height > 0)
        .map(|s| [s.render_width, s.render_height])
    }

    pub(super) fn render_size_range(
        &self,
        output: [u32; 2],
        quality: Quality,
    ) -> Option<([u32; 2], [u32; 2])> {
        let settings = match self.settings.get(&(output, quality)) {
            Some(settings) => *settings,
            // SAFETY: the context is live for as long as `self`.
            None => unsafe {
                self.shim
                    .optimal_settings(self.context, output, ngx_quality(quality))
            }
            .ok()
            .filter(|s| s.render_width > 0 && s.render_height > 0),
        }?;
        // A range NGX left empty is the recommended size alone.
        let min = [
            settings.min_width.max(1).min(settings.render_width),
            settings.min_height.max(1).min(settings.render_height),
        ];
        let max = [
            settings.max_width.max(settings.render_width),
            settings.max_height.max(settings.render_height),
        ];
        Some((min, max))
    }

    /// The feature a frame at `render` → `output` needs: DLAA at 1:1, otherwise the chosen mode
    /// if its range holds the render size, else whichever mode's does, else the chosen mode
    /// created at the render size itself.
    fn feature_key(&mut self, render: [u32; 2], output: [u32; 2]) -> FeatureKey {
        if render == output {
            return FeatureKey {
                output,
                render: output,
                quality: Quality::Native,
                preset: self.model.super_resolution_preset(Quality::Native),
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
                && (settings.min_width..=settings.max_width).contains(&render[0])
                && (settings.min_height..=settings.max_height).contains(&render[1])
            {
                return FeatureKey {
                    output,
                    render: [settings.render_width, settings.render_height],
                    quality,
                    preset: self.model.super_resolution_preset(quality),
                };
            }
        }
        FeatureKey {
            output,
            render,
            quality: chosen,
            preset: self.model.super_resolution_preset(chosen),
        }
    }

    fn release_feature(&mut self) {
        let Some(feature) = self.feature.take() else {
            return;
        };
        self.release_handle(feature.handle);
    }

    fn release_handle(&self, handle: *mut c_void) {
        match self.api {
            Api::D3d12 => {
                // A spliced evaluation is in a list of wgpu's, which the shim cannot wait for.
                if self.splice {
                    let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                }
                // SAFETY: the feature belongs to the context; the shim waits for its own queue
                // work before releasing it, and the poll above for wgpu's.
                unsafe { self.shim.d3d12_release_dlss(self.context, handle) }
            }
            Api::Vulkan => {
                // The feature's last evaluation must have executed.
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                // SAFETY: the feature belongs to the context and the device is idle.
                unsafe { self.shim.vulkan_release_dlss(self.context, handle) }
            }
        }
    }

    /// Creates a feature with `preset` for its mode, waiting until NGX has made it.
    fn create_handle(
        &self,
        queue: &wgpu::Queue,
        desc: &DlssCreate,
        preset: u32,
    ) -> Result<*mut c_void, UpscaleError> {
        match self.api {
            // SAFETY: the context is live; the shim executes the creation on wgpu's queue and
            // waits for it.
            Api::D3d12 => unsafe { self.shim.d3d12_create_dlss(self.context, desc, preset) },
            Api::Vulkan => {
                let mut encoder =
                    self.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("ackee dlss create"),
                        });
                let (shim, context) = (self.shim, self.context);
                // SAFETY: the encoder is fresh and used only raw; NGX records into its command
                // buffer, which wgpu ends at `finish`, and nothing else touches it meanwhile.
                let handle = unsafe {
                    encoder.as_hal_mut::<Vulkan, _, _>(|encoder| {
                        let encoder = encoder.ok_or_else(|| {
                            UpscaleError::Failed("the DLSS encoder is not a Vulkan encoder".into())
                        })?;
                        shim.vulkan_create_dlss(
                            context,
                            vk_pointer(encoder.raw_handle()),
                            desc,
                            preset,
                        )
                    })
                }?;
                queue.submit([encoder.finish()]);
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                Ok(handle)
            }
        }
    }

    /// NGX's DLSS video memory in this process ([`Shim::dlss_vram`]).
    pub(super) fn vram_bytes(&self) -> Option<u64> {
        // SAFETY: the context is live for as long as `self`.
        unsafe { self.shim.dlss_vram(self.context) }
    }

    /// Creates the feature for `key` and says which model it runs. A preset of the Transformer
    /// model or NGX's default runs the Transformer model (NGX's defaults in the SDK Ackee builds
    /// against are all Transformer presets). A CNN preset is checked, once per size and mode,
    /// since NGX cannot be asked which preset it used: a feature with NGX's default preset is
    /// made first and released, then the CNN one, and NGX's memory after each compared
    /// ([`model::cnn_honoured`]). A preset NGX does not take falls back to its default, the
    /// same network in the same memory; the CNN network is about two thirds of the size. NGX
    /// keeps a released feature's memory until the next creation and then lets it go, so each
    /// reading is the one feature's alone.
    fn create_feature(
        &mut self,
        queue: &wgpu::Queue,
        key: FeatureKey,
        desc: &DlssCreate,
    ) -> Result<Feature, UpscaleError> {
        let cnn = matches!(key.preset, preset::E | preset::F);
        let checked = self.cnn_honoured.get(&key.sizes()).copied();
        if !cnn || !self.shim.sets_presets() || checked.is_some() {
            if cnn && !self.shim.sets_presets() {
                tracing::warn!(
                    shim = %self.shim.path.display(),
                    "this ackee_ngx.dll predates render presets; DLSS runs NGX's default model"
                );
            }
            let handle = self.create_handle(queue, desc, key.preset)?;
            let model = if cnn && checked == Some(true) {
                DlssModel::Cnn
            } else {
                DlssModel::Transformer
            };
            return Ok(Feature { handle, key, model });
        }

        // NGX's default at these sizes, measured and let go.
        let default = match self.create_handle(queue, desc, preset::DEFAULT) {
            Ok(probe) => {
                let bytes = self.vram_bytes();
                self.release_handle(probe);
                bytes
            }
            Err(error) => {
                tracing::warn!(%error, "the DLSS CNN check could not create its probe");
                None
            }
        };
        let handle = self.create_handle(queue, desc, key.preset)?;
        let honoured = match (default, self.vram_bytes()) {
            (Some(default), Some(cnn)) => {
                let honoured = model::cnn_honoured(cnn, default);
                tracing::info!(
                    quality = ?key.quality,
                    output = ?key.output,
                    render = ?key.render,
                    preset = %preset::letter(key.preset).unwrap_or('?'),
                    cnn_bytes = cnn,
                    default_bytes = default,
                    honoured,
                    "DLSS CNN model check"
                );
                if !honoured {
                    tracing::warn!(
                        "NGX did not take the DLSS CNN preset: the DLSS library has no CNN \
                         model, or a driver-side override (the NVIDIA app's DLSS model \
                         presets) replaces it; DLSS runs the Transformer model"
                    );
                }
                honoured
            }
            _ => {
                // Nothing to measure by: the library that has the preset is the one that
                // honours it, so it is taken at its word.
                tracing::info!("NGX reports no DLSS memory; the CNN preset is taken as honoured");
                true
            }
        };
        self.cnn_honoured.insert(key.sizes(), honoured);
        let model = if honoured {
            DlssModel::Cnn
        } else {
            DlssModel::Transformer
        };
        Ok(Feature { handle, key, model })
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
        // The old feature goes first, so NGX's memory afterwards is the new one's alone (the
        // CNN check reads it) and the two are never both held.
        self.release_feature();
        let desc = DlssCreate {
            render_width: key.render[0],
            render_height: key.render[1],
            output_width: key.output[0],
            output_height: key.output[1],
            quality: ngx_quality(key.quality),
            flags: shim::FLAG_HDR | shim::FLAG_MV_LOW_RES,
        };
        self.feature = Some(self.create_feature(queue, key, &desc)?);
        Ok(true)
    }

    pub(super) fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn FrameCommands,
        inputs: &UpscaleInputs<'_>,
    ) -> Result<(), UpscaleError> {
        let render = inputs.render_size;
        let output = inputs.output_size;
        check_inputs(inputs)?;

        let key = self.feature_key(render, output);
        let recreated = self.ensure_feature(queue, key)?;
        let feature = self.feature.as_ref().map(|feature| feature.handle);
        let feature = feature.expect("ensure_feature leaves a feature");

        write_exposure(queue, &self.exposure, inputs.exposure);
        let view = mip_0;
        let views = [
            view(inputs.colour),
            view(inputs.depth),
            view(inputs.motion),
            view(&self.exposure),
            view(inputs.output),
        ];
        let bind_group = self.prepare.bind_group(device, &views);

        // 1. Put the inputs in the read state and the output in the write state.
        self.prepare.record(frame.encoder(), &bind_group);

        // 2. Evaluate: spliced into the frame, or submitted after everything so far.
        let dlss_frame = DlssFrame {
            jitter_x: inputs.jitter[0],
            jitter_y: -inputs.jitter[1],
            motion_scale_x: -0.5 * render[0] as f32,
            motion_scale_y: 0.5 * render[1] as f32,
            render_width: render[0],
            render_height: render[1],
            reset: i32::from(inputs.reset || recreated),
            frame_time_ms: inputs.delta_seconds * 1000.0,
            pre_exposure: 1.0,
        };
        let images = match self.api {
            Api::D3d12 => SrImages::D3d12([
                d3d12_resource(inputs.colour)?,
                d3d12_resource(inputs.depth)?,
                d3d12_resource(inputs.motion)?,
                d3d12_resource(&self.exposure)?,
                d3d12_resource(inputs.output)?,
            ]),
            Api::Vulkan => SrImages::Vulkan(Box::new([
                vk_image(inputs.colour, &views[0], false)?,
                vk_image(inputs.depth, &views[1], false)?,
                vk_image(inputs.motion, &views[2], false)?,
                vk_image(&self.exposure, &views[3], false)?,
                vk_image(inputs.output, &views[4], true)?,
            ])),
        };
        let (shim, context, api) = (self.shim, self.context, self.api);
        // Records the evaluation into a raw list or command buffer.
        let evaluate = |raw: *mut c_void| match &images {
            SrImages::D3d12([colour, depth, motion, exposure, output]) => {
                let on_list = shim.on_list().ok_or_else(|| {
                    UpscaleError::Failed("the shim records no D3D12 evaluation into a list".into())
                })?;
                // SAFETY: the list is recording; the resources are alive (the caller holds the
                // inputs, `self` the exposure) and in the states NGX needs once the pass above
                // has run, which comes first in the frame; the pass below keeps them alive
                // until the list has executed.
                unsafe {
                    on_list.dlss(
                        context,
                        raw,
                        feature,
                        *colour,
                        *depth,
                        *motion,
                        *exposure,
                        *output,
                        &dlss_frame,
                    )
                }
            }
            SrImages::Vulkan(images) => {
                let [colour, depth, motion, exposure, output] = &**images;
                // SAFETY: the command buffer is recording; the images are alive and in the
                // layouts NGX needs once the pass above has run, and the pass below holds them
                // until the command buffer has executed.
                unsafe {
                    shim.vulkan_evaluate_dlss(
                        context,
                        raw,
                        feature,
                        colour,
                        depth,
                        motion,
                        Some(exposure),
                        output,
                        &dlss_frame,
                    )
                }
            }
        };
        let result = if self.splice {
            raw_commands(device, api, "ackee dlss", evaluate).map(|commands| frame.splice(commands))
        } else {
            submit_early(device, queue, frame, "ackee after dlss");
            match &images {
                SrImages::D3d12([colour, depth, motion, exposure, output]) => {
                    // SAFETY: the resources are alive and were left in the states NGX needs by
                    // the pass submitted above; the pass below keeps them alive until NGX's
                    // list has executed.
                    unsafe {
                        shim.d3d12_evaluate_dlss(
                            context,
                            feature,
                            *colour,
                            *depth,
                            *motion,
                            *exposure,
                            *output,
                            &dlss_frame,
                        )
                    }
                }
                SrImages::Vulkan(_) => {
                    raw_commands(device, api, "ackee dlss", evaluate).map(|commands| {
                        queue.submit([commands]);
                    })
                }
            }
        };

        // 3. Keep everything alive until NGX's work has run, and order what follows after it.
        self.prepare.record(frame.encoder(), &bind_group);
        result
    }
}

impl Prepare {
    fn new(device: &wgpu::Device) -> Self {
        Self::with_sampled(device, 4)
    }

    /// A pass binding `sampled` textures and then one `Rgba16Float` storage texture.
    pub(super) fn with_sampled(device: &wgpu::Device, sampled: u32) -> Self {
        Self::with_sampled_and_storage(device, sampled, wgpu::TextureFormat::Rgba16Float)
    }

    /// A pass binding `sampled` textures and nothing else.
    pub(super) fn sampling(device: &wgpu::Device, sampled: u32) -> Self {
        Self::binding(device, sampled, None)
    }

    /// A pass binding `sampled` textures and then one storage texture of `storage` format.
    pub(super) fn with_sampled_and_storage(
        device: &wgpu::Device,
        sampled: u32,
        storage: wgpu::TextureFormat,
    ) -> Self {
        Self::binding(device, sampled, Some(storage))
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

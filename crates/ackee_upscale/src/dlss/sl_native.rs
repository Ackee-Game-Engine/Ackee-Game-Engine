//! [`super::Dlss`]'s side of NVIDIA Streamline: the options, the frame's tags and the
//! evaluation. How it reaches the GPU is in the module documentation of [`super`]; Streamline
//! makes and remakes the feature itself.

use std::collections::HashMap;

use ackee_streamline::{Feature, Streamline, Tag, sys};

use super::model::{self, DlssModel, Generation, preset};
use super::record::{Api, Prepare, raw_commands};
use super::streamline::{self, Viewport, failed};
use crate::{FrameCommands, Quality, UpscaleError, UpscaleInputs};

/// What Streamline was last told to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    output: [u32; 2],
    quality: Quality,
    preset: u32,
}

/// How far the check that a model was honoured has got (see [`model::honoured`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    /// A frame ran with the default preset; its memory is this.
    Default(Option<u64>),
    Known(bool),
}

/// A preset at an output size and mode, which is what a check is of.
type Checked = ([u32; 2], Quality, u32);

pub(super) struct Inner {
    streamline: &'static Streamline,
    api: Api,
    device: wgpu::Device,
    viewport: Viewport,
    options: Option<Key>,
    pub(super) quality: Quality,
    pub(super) model: DlssModel,
    /// The card's generation, which [`DlssModel::Auto`] goes by.
    generation: Option<Generation>,
    checks: HashMap<Checked, Check>,
    prepare: Prepare,
    exposure: wgpu::Texture,
    settings: HashMap<([u32; 2], Quality), Option<sys::OptimalSettings>>,
}

// SAFETY: the settings' headers hold a null pointer and nothing else of `Inner` is tied to a
// thread; it is only reached through `&mut Dlss` or dropped.
unsafe impl Send for Inner {}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        if self.options.is_some()
            && self.streamline.is_running()
            && let Err(error) = self
                .streamline
                .free(Feature::SuperResolution, self.viewport.0)
        {
            tracing::debug!(%error, "DLSS had nothing to let go of");
        }
    }
}

/// The mode Streamline calls `quality`.
pub(super) fn mode(quality: Quality) -> u32 {
    match quality {
        Quality::Native => sys::MODE_DLAA,
        Quality::Quality => sys::MODE_QUALITY,
        Quality::Balanced => sys::MODE_BALANCED,
        Quality::Performance => sys::MODE_PERFORMANCE,
        Quality::UltraPerformance => sys::MODE_ULTRA_PERFORMANCE,
    }
}

fn dlss_options(output: [u32; 2], quality: Quality, preset: u32) -> sys::DlssOptions {
    use sys::Structure as _;
    sys::DlssOptions {
        header: sys::DlssOptions::header(),
        mode: mode(quality),
        output_width: output[0],
        output_height: output[1],
        sharpness: 0.0,
        pre_exposure: 1.0,
        exposure_scale: 1.0,
        hdr: sys::TRUE,
        indicator_invert_x: sys::FALSE,
        indicator_invert_y: sys::FALSE,
        presets: sys::Presets::all(preset),
        auto_exposure: sys::FALSE,
        alpha_upscaling: sys::FALSE,
    }
}

/// Which API `device` is of.
pub(super) fn api(device: &wgpu::Device) -> Api {
    // SAFETY: the device is only asked which backend it is of.
    if unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }.is_some() {
        Api::D3d12
    } else {
        Api::Vulkan
    }
}

pub(super) fn exposure_texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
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
    })
}

impl Inner {
    pub(super) fn new(
        streamline: &'static Streamline,
        device: &wgpu::Device,
    ) -> Result<Self, UpscaleError> {
        if !streamline.has(Feature::SuperResolution) {
            return Err(UpscaleError::Unavailable(format!(
                "Streamline runs without DLSS: {} are not in {}",
                Feature::SuperResolution.files().join(" and "),
                streamline.directory().display()
            )));
        }
        let inner = Self {
            streamline,
            api: api(device),
            device: device.clone(),
            viewport: Viewport::new(),
            options: None,
            quality: Quality::default(),
            model: DlssModel::default(),
            generation: Generation::of(&device.adapter_info()),
            checks: HashMap::new(),
            prepare: Prepare::with_sampled(device, 4),
            exposure: exposure_texture(device),
            settings: HashMap::new(),
        };
        // The first question it answers says whether the feature runs at all.
        streamline
            .dlss_optimal(&dlss_options(
                [1920, 1080],
                Quality::Quality,
                preset::DEFAULT,
            ))
            .map_err(|error| UpscaleError::Unavailable(error.to_string()))?;
        Ok(inner)
    }

    /// The model that runs and the preset it was asked for with.
    pub(super) fn active(&self) -> Option<(DlssModel, u32)> {
        let key = self.options?;
        let taken = self.taken(&(key.output, key.quality, key.preset));
        let runs = if taken { key.preset } else { preset::DEFAULT };
        Some((DlssModel::of_preset(runs, key.quality), key.preset))
    }

    /// Whether a preset is another than its mode's default, so that whether it runs is to be
    /// checked.
    fn unusual(preset: u32, quality: Quality) -> bool {
        preset != preset::DEFAULT && preset != preset::default_for(quality)
    }

    /// Whether the preset in force was honoured, by the memory it takes. Nothing to measure by is
    /// taken as honoured.
    fn taken(&self, checked: &Checked) -> bool {
        let (_, quality, preset) = *checked;
        if !Self::unusual(preset, quality) {
            return true;
        }
        match self.checks.get(checked) {
            Some(Check::Known(honoured)) => *honoured,
            Some(Check::Default(Some(default))) if *default > 0 => {
                self.vram_bytes().is_none_or(|bytes| {
                    model::honoured(
                        DlssModel::of_preset(preset, quality),
                        DlssModel::of_preset(preset::DEFAULT, quality),
                        bytes,
                        *default,
                    )
                })
            }
            _ => true,
        }
    }

    pub(super) fn backend(&self) -> wgpu::Backend {
        match self.api {
            Api::D3d12 => wgpu::Backend::Dx12,
            Api::Vulkan => wgpu::Backend::Vulkan,
        }
    }

    pub(super) fn vram_bytes(&self) -> Option<u64> {
        self.streamline
            .dlss_vram(self.viewport.0)
            .ok()
            .filter(|bytes| *bytes > 0)
    }

    fn ask(&self, output: [u32; 2], quality: Quality) -> Option<sys::OptimalSettings> {
        self.streamline
            .dlss_optimal(&dlss_options(output, quality, preset::DEFAULT))
            .ok()
            .filter(|settings| settings.render_width > 0 && settings.render_height > 0)
    }

    pub(super) fn optimal_render_size(
        &self,
        output: [u32; 2],
        quality: Quality,
    ) -> Option<[u32; 2]> {
        let settings = match self.settings.get(&(output, quality)) {
            Some(settings) => *settings,
            None => self.ask(output, quality),
        }?;
        Some([settings.render_width, settings.render_height])
    }

    pub(super) fn render_size_range(
        &self,
        output: [u32; 2],
        quality: Quality,
    ) -> Option<([u32; 2], [u32; 2])> {
        let settings = match self.settings.get(&(output, quality)) {
            Some(settings) => *settings,
            None => self.ask(output, quality),
        }?;
        // A range left empty is the recommended size alone.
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

    /// The mode a frame at `render` → `output` runs: DLAA at 1:1, otherwise the chosen mode if
    /// its range holds the render size, else whichever mode's does, else the chosen one.
    fn mode_for(&mut self, render: [u32; 2], output: [u32; 2]) -> Quality {
        if render == output {
            return Quality::Native;
        }
        let chosen = match self.quality {
            Quality::Native => Quality::default(),
            other => other,
        };
        let others = Quality::ALL
            .into_iter()
            .filter(|quality| *quality != Quality::Native && *quality != chosen);
        for quality in std::iter::once(chosen).chain(others) {
            let asked = match self.settings.get(&(output, quality)) {
                Some(settings) => *settings,
                None => {
                    let settings = self.ask(output, quality);
                    self.settings.insert((output, quality), settings);
                    settings
                }
            };
            if let Some(settings) = asked
                && (settings.min_width..=settings.max_width).contains(&render[0])
                && (settings.min_height..=settings.max_height).contains(&render[1])
            {
                return quality;
            }
        }
        chosen
    }

    /// The preset to run this frame. One that is not its mode's default is checked the first
    /// time at a size and mode, as the preset in force cannot be asked for: one frame runs
    /// NVIDIA's default, the next the preset, and their memory is compared.
    fn preset_for(&mut self, output: [u32; 2], quality: Quality) -> u32 {
        let wanted = self.model.super_resolution_preset(quality, self.generation);
        if !Self::unusual(wanted, quality) {
            return wanted;
        }
        let checked = (output, quality, wanted);
        match self.checks.get(&checked).copied() {
            None => preset::DEFAULT,
            Some(Check::Default(None)) => {
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                let bytes = self.vram_bytes().unwrap_or(0);
                self.checks.insert(checked, Check::Default(Some(bytes)));
                wanted
            }
            Some(Check::Default(Some(_))) => {
                let honoured = self.taken(&checked);
                let asked = DlssModel::of_preset(wanted, quality).label();
                if honoured {
                    tracing::info!(
                        model = asked,
                        ?quality,
                        ?output,
                        "DLSS runs the model asked for"
                    );
                } else {
                    tracing::warn!(
                        asked,
                        runs = DlssModel::of_preset(preset::DEFAULT, quality).label(),
                        ?quality,
                        "NVIDIA's library did not take the DLSS model asked for: this version is \
                         without it, or the NVIDIA app chooses another for every game"
                    );
                }
                self.checks.insert(checked, Check::Known(honoured));
                wanted
            }
            Some(Check::Known(_)) => wanted,
        }
    }

    pub(super) fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn FrameCommands,
        inputs: &UpscaleInputs<'_>,
    ) -> Result<(), UpscaleError> {
        let (render, output) = (inputs.render_size, inputs.output_size);
        super::record::check_inputs(inputs)?;

        let quality = self.mode_for(render, output);
        let key = Key {
            output,
            quality,
            preset: self.preset_for(output, quality),
        };
        let changed = self.options != Some(key);
        if changed {
            // The feature is made again. The old one goes first, with nothing still running it,
            // or its memory stays allocated beside the new one's.
            if self.options.take().is_some() {
                let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
                self.streamline
                    .free(Feature::SuperResolution, self.viewport.0)
                    .map_err(failed)?;
            }
            self.streamline
                .dlss_set_options(self.viewport.0, &dlss_options(output, quality, key.preset))
                .map_err(failed)?;
            self.options = Some(key);
        }
        let token = streamline::frame_token(
            self.streamline,
            self.viewport.0,
            &inputs.into(),
            None,
            inputs.reset || changed,
        )?;

        super::record::write_exposure(queue, &self.exposure, inputs.exposure);
        let views = [
            super::record::mip_0(inputs.colour),
            super::record::mip_0(inputs.depth),
            super::record::mip_0(inputs.motion),
            super::record::mip_0(&self.exposure),
            super::record::mip_0(inputs.output),
        ];
        let bind_group = self.prepare.bind_group(device, &views);
        self.prepare.record(frame.encoder(), &bind_group);

        let tag = |buffer, texture, view, size: [u32; 2], written| {
            Ok::<_, UpscaleError>(Tag {
                buffer,
                resource: streamline::resource(texture, view, written)?,
                extent: sys::Extent {
                    top: 0,
                    left: 0,
                    width: size[0],
                    height: size[1],
                },
                lifecycle: sys::LIFECYCLE_UNTIL_EVALUATE,
            })
        };
        let tags = [
            tag(
                sys::BUFFER_SCALING_INPUT,
                inputs.colour,
                &views[0],
                render,
                false,
            )?,
            tag(sys::BUFFER_DEPTH, inputs.depth, &views[1], render, false)?,
            tag(sys::BUFFER_MOTION, inputs.motion, &views[2], render, false)?,
            tag(
                sys::BUFFER_EXPOSURE,
                &self.exposure,
                &views[3],
                [1, 1],
                false,
            )?,
            tag(
                sys::BUFFER_SCALING_OUTPUT,
                inputs.output,
                &views[4],
                output,
                true,
            )?,
        ];
        let (streamline, viewport) = (self.streamline, self.viewport.0);
        let result = raw_commands(device, self.api, "ackee dlss", |raw| {
            // SAFETY: the list or command buffer is recording and holds nothing else; the
            // textures are alive (the caller holds the inputs, `self` the exposure) and in the
            // states named once the pass above has run, which comes first in the frame; the
            // pass below keeps them alive until the list has executed.
            unsafe {
                streamline
                    .tag(token, viewport, &tags, raw)
                    .map_err(failed)?;
                streamline
                    .evaluate(Feature::SuperResolution, token, viewport, raw)
                    .map_err(failed)
            }
        })
        .map(|commands| frame.splice(commands));
        self.prepare.record(frame.encoder(), &bind_group);

        let wanted = self.model.super_resolution_preset(quality, self.generation);
        if Self::unusual(wanted, quality) {
            self.checks
                .entry((output, quality, wanted))
                .or_insert(Check::Default(None));
        }
        result
    }
}

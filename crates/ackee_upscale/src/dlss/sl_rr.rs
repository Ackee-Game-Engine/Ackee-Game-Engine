//! [`super::DlssRayReconstruction`]'s side of NVIDIA Streamline: the options, the frame's tags and the
//! evaluation, as [`super::sl_native`] does for Super Resolution.

use std::collections::HashMap;

use ackee_streamline::{Feature, Streamline, Tag, sys};

use super::FrameGenerationCamera;
use super::decode::{Decode, validate};
use super::ray_reconstruction::{NormalRoughness, RayReconstructionGuides};
use super::record::{Api, Prepare, mip_0, raw_commands};
use super::streamline::{self, Viewport, failed};
use crate::{FrameCommands, Quality, UpscaleError, UpscaleInputs};

/// What Streamline last ran. Another render size is another feature: Ray Reconstruction has no
/// dynamic resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    output: [u32; 2],
    render: [u32; 2],
    quality: Quality,
}

pub(super) struct Inner {
    streamline: &'static Streamline,
    api: Api,
    device: wgpu::Device,
    viewport: Viewport,
    active: Option<Key>,
    pub(super) quality: Quality,
    prepare: HashMap<u32, Prepare>,
    decode: Option<Decode>,
    sizes: HashMap<([u32; 2], Quality), Option<[u32; 2]>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        if self.active.is_some()
            && self.streamline.is_running()
            && let Err(error) = self
                .streamline
                .free(Feature::RayReconstruction, self.viewport.0)
        {
            tracing::debug!(%error, "Ray Reconstruction had nothing to let go of");
        }
    }
}

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

fn options(
    output: [u32; 2],
    quality: Quality,
    world_to_view: [f32; 16],
) -> Result<sys::RayReconstructionOptions, UpscaleError> {
    use sys::Structure as _;
    let view_to_world = super::camera::inverse(&world_to_view).ok_or_else(|| {
        UpscaleError::Failed("the camera's world-to-view matrix has no inverse".into())
    })?;
    Ok(sys::RayReconstructionOptions {
        header: sys::RayReconstructionOptions::header(),
        mode: super::sl_native::mode(quality),
        output_width: output[0],
        output_height: output[1],
        sharpness: 0.0,
        pre_exposure: 1.0,
        exposure_scale: 1.0,
        hdr: sys::TRUE,
        indicator_invert_x: sys::FALSE,
        indicator_invert_y: sys::FALSE,
        normal_roughness: sys::NORMAL_ROUGHNESS_PACKED,
        world_to_view: streamline::rows(world_to_view),
        view_to_world: streamline::rows(view_to_world),
        alpha_upscaling: sys::FALSE,
        presets: sys::Presets::default(),
    })
}

impl Inner {
    pub(super) fn new(
        streamline: &'static Streamline,
        device: &wgpu::Device,
    ) -> Result<Self, UpscaleError> {
        if !streamline.has(Feature::RayReconstruction) {
            return Err(UpscaleError::Unavailable(format!(
                "Streamline runs without Ray Reconstruction: {} are not in {}",
                Feature::RayReconstruction.files().join(" and "),
                streamline.directory().display()
            )));
        }
        streamline
            .ray_reconstruction_optimal(&options([1920, 1080], Quality::Quality, IDENTITY)?)
            .map_err(|error| UpscaleError::Unavailable(error.to_string()))?;
        Ok(Self {
            streamline,
            api: super::sl_native::api(device),
            device: device.clone(),
            viewport: Viewport::new(),
            active: None,
            quality: Quality::default(),
            prepare: HashMap::new(),
            decode: None,
            sizes: HashMap::new(),
        })
    }

    pub(super) fn backend(&self) -> wgpu::Backend {
        match self.api {
            Api::D3d12 => wgpu::Backend::Dx12,
            Api::Vulkan => wgpu::Backend::Vulkan,
        }
    }

    pub(super) fn optimal_render_size(
        &self,
        output: [u32; 2],
        quality: Quality,
    ) -> Option<[u32; 2]> {
        if let Some(size) = self.sizes.get(&(output, quality)) {
            return *size;
        }
        self.streamline
            .ray_reconstruction_optimal(&options(output, quality, IDENTITY).ok()?)
            .ok()
            .map(|settings| [settings.render_width, settings.render_height])
            .filter(|size| size[0] > 0 && size[1] > 0)
    }

    /// DLAA at 1:1, otherwise the chosen mode if the render size is the one it recommends, else
    /// whichever mode's is, else the chosen one.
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
            let size = self.optimal_render_size(output, quality);
            self.sizes.insert((output, quality), size);
            if size == Some(render) {
                return quality;
            }
        }
        chosen
    }

    pub(super) fn record(
        &mut self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        frame: &mut dyn FrameCommands,
        inputs: &UpscaleInputs<'_>,
        guides: &RayReconstructionGuides<'_>,
    ) -> Result<(), UpscaleError> {
        validate(inputs, guides)?;
        let (render, output) = (inputs.render_size, inputs.output_size);
        let key = Key {
            output,
            render,
            quality: self.mode_for(render, output),
        };
        let changed = self.active != Some(key);
        if changed && self.active.take().is_some() {
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
            self.streamline
                .free(Feature::RayReconstruction, self.viewport.0)
                .map_err(failed)?;
        }
        // The camera is one of the options, so they are set each frame.
        let world_to_view = guides
            .matrices
            .map_or(IDENTITY, |matrices| matrices.world_to_view);
        self.streamline
            .ray_reconstruction_set_options(
                self.viewport.0,
                &options(output, key.quality, world_to_view)?,
            )
            .map_err(failed)?;
        self.active = Some(key);
        let camera = guides.matrices.map(|matrices| FrameGenerationCamera {
            world_to_view: matrices.world_to_view,
            view_to_clip: matrices.view_to_clip,
            previous_world_to_view: matrices.world_to_view,
            previous_view_to_clip: matrices.view_to_clip,
        });
        let token = streamline::frame_token(
            self.streamline,
            self.viewport.0,
            &inputs.into(),
            camera,
            inputs.reset || changed,
        )?;

        let normals = match guides.normal_roughness {
            NormalRoughness::WorldSpace(texture) => texture.clone(),
            NormalRoughness::Octahedral(packed) => self
                .decode
                .get_or_insert_with(|| Decode::new(device))
                .record(device, frame.encoder(), packed, inputs.depth),
        };
        let mut buffers: Vec<(sys::BufferType, &wgpu::Texture)> = vec![
            (sys::BUFFER_SCALING_INPUT, inputs.colour),
            (sys::BUFFER_DEPTH, inputs.depth),
            (sys::BUFFER_MOTION, inputs.motion),
            (sys::BUFFER_ALBEDO, guides.diffuse_albedo),
            (sys::BUFFER_SPECULAR_ALBEDO, guides.specular_albedo),
            (sys::BUFFER_NORMAL_ROUGHNESS, &normals),
        ];
        if let Some(texture) = guides.specular_hit_distance {
            buffers.push((sys::BUFFER_SPECULAR_HIT_DISTANCE, texture));
        }
        if let Some(texture) = guides.specular_motion {
            buffers.push((sys::BUFFER_SPECULAR_MOTION, texture));
        }
        let sampled = buffers.len() as u32;
        buffers.push((sys::BUFFER_SCALING_OUTPUT, inputs.output));
        let views: Vec<wgpu::TextureView> =
            buffers.iter().map(|(_, texture)| mip_0(texture)).collect();
        let prepare = &*self
            .prepare
            .entry(sampled)
            .or_insert_with(|| Prepare::with_sampled(device, sampled));
        let bind_group = prepare.bind_group(device, &views);
        prepare.record(frame.encoder(), &bind_group);

        let tags = buffers
            .iter()
            .zip(&views)
            .map(|((buffer, texture), view)| {
                let written = *buffer == sys::BUFFER_SCALING_OUTPUT;
                let size = if written { output } else { render };
                Ok(Tag {
                    buffer: *buffer,
                    resource: streamline::resource(texture, view, written)?,
                    extent: sys::Extent {
                        top: 0,
                        left: 0,
                        width: size[0],
                        height: size[1],
                    },
                    lifecycle: sys::LIFECYCLE_UNTIL_EVALUATE,
                })
            })
            .collect::<Result<Vec<Tag>, UpscaleError>>()?;
        let (streamline, viewport) = (self.streamline, self.viewport.0);
        let result = raw_commands(device, self.api, "ackee dlss rr", |raw| {
            // SAFETY: the list or command buffer is recording and holds nothing else; the
            // textures are alive (the caller holds the inputs and guides, `self` the decoded
            // normals) and in the states named once the pass above has run, which comes first
            // in the frame; the pass below keeps them alive until the list has executed.
            unsafe {
                streamline
                    .tag(token, viewport, &tags, raw)
                    .map_err(failed)?;
                streamline
                    .evaluate(Feature::RayReconstruction, token, viewport, raw)
                    .map_err(failed)
            }
        })
        .map(|commands| frame.splice(commands));
        prepare.record(frame.encoder(), &bind_group);
        result
    }
}

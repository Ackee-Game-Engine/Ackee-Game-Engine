//! DLSS Frame Generation on NVIDIA Streamline (Phase 117a and 117c).
//!
//! Unlike [`crate::frame_generation::FrameGenerator`]s, this one draws nothing the engine can
//! see. Streamline stands behind the window's swapchain: the engine hands it the frame's depth,
//! motion, HUD-less colour and UI layer ([`StreamlineGeneration::tag`]), presents the real frame
//! once, and Streamline makes the frames in between, presents them all and paces them. It needs
//! Reflex running, one set of camera constants a frame, and the swapchain made while its
//! frame generation plugin is loaded ([`load`]).

use ackee_streamline::{Feature, Streamline, Tag, sys};

use super::FrameGenerationCamera;
use super::record::{Api, Prepare, mip_0, raw_commands};
use super::streamline::{self, FrameView, MAIN_VIEWPORT, failed};
use crate::frame_generation::InterpolationInputs;
use crate::{FrameCommands, UpscaleError};

/// How many frames are shown for each one the engine draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Multiplier {
    /// 2 to 6 frames shown for each drawn.
    Fixed(u32),
    /// NVIDIA's Dynamic Multi Frame Generation: Streamline changes the count to hold the rate
    /// given, in frames a second, or the display's where that is 0.
    Dynamic { target: u32 },
}

/// What frame generation can do on this machine, and what is wrong with it if anything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GenerationState {
    /// Images presented since the state was last read.
    pub presented: u32,
    /// The most frames shown for each one drawn: 2 on an RTX 40 card, up to 6 on an RTX 50.
    pub max_multiplier: u32,
    /// Dynamic Multi Frame Generation runs here.
    pub dynamic: bool,
    /// V-Sync works together with it here.
    pub vsync: bool,
    /// Why it is not generating, as Streamline's bits; 0 while all is well.
    pub status: u32,
}

impl GenerationState {
    /// What [`GenerationState::status`] says, in words.
    pub fn problem(&self) -> Option<String> {
        const PROBLEMS: [&str; 5] = [
            "the window is too small",
            "Reflex is not running",
            "the window's HDR format is not supported",
            "the frame's camera constants are invalid",
            "the swapchain's back buffer index was not asked for",
        ];
        if self.status == 0 {
            return None;
        }
        let named: Vec<&str> = PROBLEMS
            .iter()
            .enumerate()
            .filter(|(bit, _)| self.status & (1 << bit) != 0)
            .map(|(_, problem)| *problem)
            .collect();
        Some(match named.is_empty() {
            true => format!("status {:#x}", self.status),
            false => named.join(", "),
        })
    }
}

/// Loads or unloads the plugin that stands behind the swapchain. The swapchain has to be made
/// again after it changes: one made with it loaded is Streamline's, and costs a copy a frame
/// even while nothing is generated.
pub fn load(loaded: bool) -> Result<(), UpscaleError> {
    let streamline = Streamline::current()
        .ok_or_else(|| UpscaleError::Unavailable("Streamline is not running".into()))?;
    if !streamline.has(Feature::FrameGeneration) {
        return Err(UpscaleError::Unavailable(
            "Streamline runs without Frame Generation".into(),
        ));
    }
    streamline
        .set_loaded(Feature::FrameGeneration, loaded)
        .map_err(failed)
}

/// Frame generation for the window Streamline serves.
#[derive(Debug)]
pub struct StreamlineGeneration {
    streamline: &'static Streamline,
    api: Api,
    prepare: Prepare,
    /// What it was last told: the options, less their pointer.
    told: Option<Told>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Told {
    multiplier: Option<Multiplier>,
    /// The size its motion and depth are worked on at while the render size moves.
    dynamic_resolution: Option<[u32; 2]>,
}

impl StreamlineGeneration {
    /// For `device`, which Streamline must serve.
    pub fn new(device: &wgpu::Device) -> Result<Self, UpscaleError> {
        let streamline = streamline::serving(device).ok_or_else(|| {
            UpscaleError::Unavailable("Streamline does not serve this device".into())
        })?;
        if !streamline.has(Feature::FrameGeneration) {
            return Err(UpscaleError::Unavailable(format!(
                "Streamline runs without Frame Generation: {} are not in {}",
                Feature::FrameGeneration.files().join(" and "),
                streamline.directory().display()
            )));
        }
        Ok(Self {
            streamline,
            api: super::sl_native::api(device),
            prepare: Prepare::sampling(device, 4),
            told: None,
        })
    }

    /// Chooses what is generated from the next present on: `None` pauses it and keeps its
    /// memory, so that it goes on without a stutter (a menu, a pause, a load).
    pub fn set(
        &mut self,
        multiplier: Option<Multiplier>,
        dynamic_resolution: Option<[u32; 2]>,
    ) -> Result<(), UpscaleError> {
        let told = Told {
            multiplier,
            dynamic_resolution,
        };
        if self.told == Some(told) {
            return Ok(());
        }
        self.streamline
            .frame_generation_set_options(MAIN_VIEWPORT, &options(told))
            .map_err(failed)?;
        self.told = Some(told);
        Ok(())
    }

    /// Hands over the frame about to be presented. The textures stay as they are until the
    /// frame after it is drawn.
    pub fn tag(
        &self,
        device: &wgpu::Device,
        commands: &mut dyn FrameCommands,
        inputs: &InterpolationInputs<'_>,
        camera: Option<FrameGenerationCamera>,
    ) -> Result<(), UpscaleError> {
        let ui = inputs.ui.ok_or_else(|| {
            UpscaleError::Failed("Streamline's Frame Generation needs the UI layer".into())
        })?;
        let token = streamline::frame_token(
            self.streamline,
            MAIN_VIEWPORT,
            &FrameView {
                jitter: inputs.jitter,
                output_size: inputs.output_size,
                near: inputs.near,
                far: inputs.far,
                vertical_fov: inputs.vertical_fov,
            },
            camera,
            inputs.reset,
        )?;
        let buffers = [
            (sys::BUFFER_DEPTH, inputs.depth, inputs.render_size),
            (sys::BUFFER_MOTION, inputs.motion, inputs.render_size),
            (sys::BUFFER_HUDLESS, inputs.current, inputs.output_size),
            (sys::BUFFER_UI_COLOUR_ALPHA, ui, inputs.output_size),
        ];
        let views: Vec<wgpu::TextureView> = buffers
            .iter()
            .map(|(_, texture, _)| mip_0(texture))
            .collect();
        let bind_group = self.prepare.bind_group(device, &views);
        self.prepare.record(commands.encoder(), &bind_group);
        let tags = buffers
            .iter()
            .zip(&views)
            .map(|((buffer, texture, size), view)| {
                Ok(Tag {
                    buffer: *buffer,
                    resource: streamline::resource(texture, view, false)?,
                    extent: sys::Extent {
                        top: 0,
                        left: 0,
                        width: size[0],
                        height: size[1],
                    },
                    lifecycle: sys::LIFECYCLE_UNTIL_PRESENT,
                })
            })
            .collect::<Result<Vec<Tag>, UpscaleError>>()?;
        let streamline = self.streamline;
        let recorded = raw_commands(device, self.api, "ackee frame generation", |raw| {
            // SAFETY: the list or command buffer is recording; the textures are sampled last
            // in this frame (by the pass above, and the real frame's composite, which leaves
            // them in the same state) and are the renderer's, kept until the next frame.
            unsafe { streamline.tag(token, MAIN_VIEWPORT, &tags, raw) }.map_err(failed)
        })?;
        commands.splice(recorded);
        Ok(())
    }

    /// What it is doing; read after a present, on the thread that presents.
    pub fn state(&self) -> Result<GenerationState, UpscaleError> {
        let state = self
            .streamline
            .frame_generation_state(MAIN_VIEWPORT)
            .map_err(failed)?;
        Ok(GenerationState {
            presented: state.presented,
            max_multiplier: state.frames_to_generate_max + 1,
            dynamic: state.dynamic_supported == sys::TRUE,
            vsync: state.vsync_available == sys::TRUE,
            status: state.status,
        })
    }
}

impl Drop for StreamlineGeneration {
    fn drop(&mut self) {
        if self.told.is_some() && self.streamline.is_running() {
            let off = Told {
                multiplier: None,
                dynamic_resolution: None,
            };
            let _ = self
                .streamline
                .frame_generation_set_options(MAIN_VIEWPORT, &options(off));
        }
    }
}

fn options(told: Told) -> sys::FrameGenerationOptions {
    use sys::Structure as _;
    let (mode, frames_to_generate, target) = match told.multiplier {
        None => (sys::GENERATION_OFF, 1, 0.0),
        Some(Multiplier::Fixed(shown)) => (sys::GENERATION_ON, shown.max(2) - 1, 0.0),
        Some(Multiplier::Dynamic { target }) => (sys::GENERATION_DYNAMIC, 1, target as f32),
    };
    let mut flags = sys::GENERATION_RETAIN_WHEN_OFF;
    if told.dynamic_resolution.is_some() {
        flags |= sys::GENERATION_DYNAMIC_RESOLUTION;
    }
    let [dynamic_width, dynamic_height] = told.dynamic_resolution.unwrap_or_default();
    sys::FrameGenerationOptions {
        header: sys::FrameGenerationOptions::header(),
        mode,
        frames_to_generate,
        flags,
        dynamic_width,
        dynamic_height,
        back_buffers: 0,
        motion_width: 0,
        motion_height: 0,
        colour_width: 0,
        colour_height: 0,
        colour_format: 0,
        motion_format: 0,
        depth_format: 0,
        hudless_format: 0,
        ui_format: 0,
        on_error: std::ptr::null(),
        reserved_15: sys::INVALID,
        queue_parallelism: 0,
        // The UI is handed over on its own, so it is kept out of the interpolation.
        recompose_ui: sys::TRUE,
        dynamic_target: target,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(multiplier: Option<Multiplier>) -> sys::FrameGenerationOptions {
        options(Told {
            multiplier,
            dynamic_resolution: None,
        })
    }

    #[test]
    fn a_multiplier_asks_for_one_generated_frame_fewer() {
        for shown in 2..=6 {
            let options = told(Some(Multiplier::Fixed(shown)));
            assert_eq!(options.mode, sys::GENERATION_ON);
            assert_eq!(options.frames_to_generate, shown - 1);
        }
        assert_eq!(told(None).mode, sys::GENERATION_OFF);
        assert_ne!(
            told(None).flags & sys::GENERATION_RETAIN_WHEN_OFF,
            0,
            "a pause keeps the memory"
        );
    }

    #[test]
    fn dynamic_asks_streamline_for_its_own_dynamic_mode() {
        let options = told(Some(Multiplier::Dynamic { target: 144 }));
        assert_eq!(options.mode, sys::GENERATION_DYNAMIC);
        assert_eq!(options.dynamic_target, 144.0);
    }

    #[test]
    fn a_status_is_said_in_words() {
        let mut state = GenerationState::default();
        assert_eq!(state.problem(), None);
        state.status = 0b10;
        assert_eq!(state.problem().unwrap(), "Reflex is not running");
        state.status = 1 << 9;
        assert_eq!(state.problem().unwrap(), "status 0x200");
    }
}

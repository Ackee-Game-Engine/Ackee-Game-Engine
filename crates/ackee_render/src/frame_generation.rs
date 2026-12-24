//! Frame generation in the renderer (Phase 22, milestone 22g): a frame halfway in time between
//! the last frame the renderer drew and this one, presented before it, so a window shows twice
//! as many frames as the renderer draws.
//!
//! # What a generating frame does
//!
//! Only a renderer that presents -- a window's ([`crate::Renderer::with_surface`]), or the
//! recording stand-in for one that tests use -- ever generates a frame, and only while
//! [`crate::Renderer::set_frame_generation`] asks for it on the Full tier. Offscreen renderers
//! (headless runs, replays, screenshots, `ackee render`, the editor and parity) store the
//! setting and draw exactly what they draw without it.
//!
//! A generating frame is drawn as any other up to the post-processing, which writes a HUD-less
//! frame at the output's size in the window's format rather than the window itself; debug lines
//! go onto it too. The UI is drawn into a layer of its own, cleared to transparent, with the
//! same pipeline and the same alpha blending as always, which leaves premultiplied colour and
//! coverage in it. Then:
//!
//! - **The generated frame** is the generator's frame halfway between the previous HUD-less
//!   frame and this one, with this frame's UI composited over it (the generators take the UI
//!   layer and never interpolate it), written straight into the texture acquired from the
//!   window and presented first.
//! - **The real frame** is the HUD-less frame with the UI layer composited over it
//!   (`ui + (1 - ui.a) * frame`, a small fullscreen pass), drawn into a second texture acquired
//!   from the window when it is presented. That is left to the caller, which paces it
//!   ([`crate::Renderer::present_pending`]); a frame that starts with one still waiting presents
//!   it first.
//!
//! So each rendered frame presents twice, and the real frame N is shown after the generated
//! frame N - 1/2: generation costs one real frame of latency by design, which is how every
//! interpolating frame generator works.
//!
//! The composite is exact where it matters: under opaque UI both presented frames hold the UI's
//! own bytes, and where there is no UI the real frame holds the HUD-less frame's bytes, which
//! are the bytes the same frame has without frame generation. Only translucent UI can differ,
//! by the rounding of the layer's own storage.
//!
//! # Behind the window's swapchain
//!
//! Where NVIDIA Streamline serves the window ([`crate::streamline`], Phase 117) DLSS Frame
//! Generation is its, and works the other way round. The frame is drawn the same way, into the
//! HUD-less frame and the UI layer; the renderer then hands both over with the depth and the
//! motion, puts the real frame together in the window's texture and presents that, once.
//! Streamline, which owns the swapchain for as long, makes the frames in between, puts the UI
//! over them, presents them all and paces them: nothing is pending, held or paced here. The
//! swapchain is made again whenever that starts or stops, since one made for it costs a copy a
//! frame even while it generates nothing. A menu, a pause or a load only pauses it
//! ([`crate::Renderer::set_frame_generation_paused`]), which keeps the swapchain.
//!
//! # The generators
//!
//! DLSS Frame Generation draws where DLSS Super Resolution is the active upscaler and NGX's
//! Frame Generation can start (an RTX 40 series GPU or later, hardware-accelerated GPU
//! scheduling, `nvngx_dlssg.dll` beside the shim); it is handed the camera, this frame's and the
//! last, without the jitter. Everywhere else, and wherever DLSS Frame Generation could not start
//! or failed a frame, FSR 3's portable generator draws. If that cannot be made or fails too,
//! frame generation turns off for good on the renderer and says so once.
//!
//! The generator starts its history over (its frame is then a copy of this one, which is not
//! presented) on the first frame it draws, after a frame that did not generate, when the
//! output's size or format changes, when the generator changes, and on the camera cuts the
//! renderer can see: a pre-pass history that was thrown away, and an upscaler's reset.
//! Depth and motion are the pre-pass's, which a generating frame always draws.

use crate::graph::BeginPass as _;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ackee_core::math::Mat4;
#[cfg(windows)]
use ackee_upscale::dlss::sl_generation::StreamlineGeneration;
use ackee_upscale::dlss::{DlssFrameGeneration, FrameGenerationCamera};
use ackee_upscale::frame_generation::{
    FrameGenerator, Fsr3FrameGeneration, InterpolationInputs, TransferFunction,
};

use crate::frame_multiplier::{FrameGenerationMode, Limits, MultiplierController, Resolved};

/// How many presents the log keeps the time of: several minutes at a few hundred a second.
const PRESENT_HISTORY: usize = 1 << 16;

/// GPU times, or presents waiting for theirs, kept at most: a few frames' worth, as they come
/// back a frame or two late.
const KEYS_KEPT: usize = 64;

/// How many generating frames' images a render thread's window holds at once: one the
/// presenter shows while the next is drawn into the other.
pub(crate) const HELD_SLOTS: usize = 2;

/// The formats the generators take the frame in: the window's format must be one of them.
const GENERATOR_FORMATS: [wgpu::TextureFormat; 6] = [
    wgpu::TextureFormat::Rgba8Unorm,
    wgpu::TextureFormat::Rgba8UnormSrgb,
    wgpu::TextureFormat::Bgra8Unorm,
    wgpu::TextureFormat::Bgra8UnormSrgb,
    wgpu::TextureFormat::Rgb10a2Unorm,
    wgpu::TextureFormat::Rgba16Float,
];

/// One image a renderer presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentRecord {
    /// When it was presented, on the clock [`ackee_core::profile::now`] reads.
    pub at: Duration,
    /// Whether it was a generated frame rather than a rendered one.
    pub generated: bool,
    /// When the GPU finished drawing it, on the GPU's own clock (only differences between two
    /// of these mean anything), where it was timed: a render thread's generating window
    /// times its presents, a frame or two after they are made (`crate::present_timing`).
    /// A present is shown no earlier than this, however early `present` was called.
    pub ready: Option<Duration>,
}

/// An image a recording renderer presented ([`crate::Renderer::recording`]).
#[derive(Debug, Clone)]
pub struct PresentedImage {
    /// What a window would have shown, read back as it was presented.
    pub image: ackee_asset::ImageData,
    /// Whether it was a generated frame rather than a rendered one.
    pub generated: bool,
}

/// How many images a renderer has presented, and when the recent ones were.
#[derive(Debug, Default)]
pub(crate) struct PresentLog {
    presented: u64,
    generated: u64,
    /// Generated frames presented by something else, whose times are not known: Streamline's.
    elsewhere: u64,
    recent: VecDeque<PresentRecord>,
    /// When the GPU finished images whose presents are not noted yet (a present made on another
    /// thread is noted when the render thread next hears of it), by the timestamp's key.
    early: VecDeque<(u64, Duration)>,
    /// Presents noted whose GPU time has not come back yet: the timestamp's key, and the
    /// present's number.
    awaiting: VecDeque<(u64, u64)>,
}

impl PresentLog {
    /// Notes one present, now.
    pub(crate) fn record(&mut self, generated: bool) -> PresentRecord {
        self.record_at(ackee_core::profile::now(), generated)
    }

    /// Notes one present made at `at` (on another thread, which says when).
    pub(crate) fn record_at(&mut self, at: Duration, generated: bool) -> PresentRecord {
        self.record_timed(at, generated, None)
    }

    /// Notes one present made at `at` whose image the GPU timed under `key`
    /// ([`crate::present_timing::ReadyClock`]): its time is filled in when it comes back
    /// ([`PresentLog::set_ready`]), before or after this.
    pub(crate) fn record_timed(
        &mut self,
        at: Duration,
        generated: bool,
        key: Option<u64>,
    ) -> PresentRecord {
        let index = self.presented;
        let ready =
            key.and_then(
                |key| match self.early.iter().position(|(early, _)| *early == key) {
                    Some(position) => self.early.remove(position).map(|(_, ready)| ready),
                    None => {
                        if self.awaiting.len() == KEYS_KEPT {
                            self.awaiting.pop_front();
                        }
                        self.awaiting.push_back((key, index));
                        None
                    }
                },
            );
        let record = PresentRecord {
            at,
            generated,
            ready,
        };
        self.presented += 1;
        self.generated += u64::from(generated);
        if self.recent.len() == PRESENT_HISTORY {
            self.recent.pop_front();
        }
        self.recent.push_back(record);
        record
    }

    pub(crate) fn presented(&self) -> u64 {
        self.presented
    }

    /// Notes when the GPU finished the image timed under `key`, whether its present is noted
    /// yet or not. Times for no present (a window that had no texture to give) are let go
    /// among the oldest.
    pub(crate) fn set_ready(&mut self, key: u64, ready: Duration) {
        let Some(position) = self
            .awaiting
            .iter()
            .position(|(awaiting, _)| *awaiting == key)
        else {
            if self.early.len() == KEYS_KEPT {
                self.early.pop_front();
            }
            self.early.push_back((key, ready));
            return;
        };
        let (_, index) = self.awaiting.remove(position).expect("just found");
        let first = self.presented - self.recent.len() as u64;
        if let Some(record) = index
            .checked_sub(first)
            .and_then(|offset| self.recent.get_mut(offset as usize))
        {
            record.ready = Some(ready);
        }
    }

    pub(crate) fn generated(&self) -> u64 {
        self.generated + self.elsewhere
    }

    /// Every image presented, those presented by something else included.
    pub(crate) fn shown(&self) -> u64 {
        self.presented + self.elsewhere
    }

    /// Counts generated frames something else presented.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn count_generated(&mut self, frames: u64) {
        self.elsewhere += frames;
    }

    pub(crate) fn recent(&self) -> &VecDeque<PresentRecord> {
        &self.recent
    }
}

/// The generator drawing the in-between frames. DLSS's is kept as itself for its camera.
pub(crate) enum Generator {
    Dlss(Box<DlssFrameGeneration>),
    Fsr3(Box<Fsr3FrameGeneration>),
    /// Streamline's, behind the window's swapchain: it is handed the frame and draws nothing
    /// the renderer sees.
    #[cfg(windows)]
    Streamline(Box<StreamlineGeneration>),
}

impl Generator {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Dlss(dlss) => dlss.name(),
            Self::Fsr3(fsr3) => fsr3.name(),
            #[cfg(windows)]
            Self::Streamline(_) => "dlss frame generation",
        }
    }

    fn is_dlss(&self) -> bool {
        matches!(self, Self::Dlss(_))
    }

    fn is_streamline(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(self, Self::Streamline(_))
        }
        #[cfg(not(windows))]
        false
    }

    /// Whether recording submits the encoder it is handed (DLSS's older path, 28e).
    fn submits(&self) -> bool {
        match self {
            Self::Dlss(dlss) => dlss.submits(),
            Self::Fsr3(fsr3) => fsr3.submits(),
            #[cfg(windows)]
            Self::Streamline(_) => false,
        }
    }
}

/// What one generating frame hands the generator, worked out before the frame graph borrows
/// the renderer. The sizes, jitter and camera are the upscaler's conventions
/// ([`InterpolationInputs`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct GenerationFrame {
    pub(crate) render_size: [u32; 2],
    pub(crate) output_size: [u32; 2],
    /// In render pixels, +y up.
    pub(crate) jitter: [f32; 2],
    pub(crate) near: f32,
    pub(crate) far: f32,
    pub(crate) vertical_fov: f32,
    pub(crate) reset: bool,
    pub(crate) delta_seconds: f32,
    pub(crate) transfer_function: TransferFunction,
    /// This frame's and the last frame's camera, unjittered, for DLSS.
    pub(crate) camera: FrameGenerationCamera,
}

/// The numbers [`FrameGeneration::prepare`] turns into a [`GenerationFrame`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameNumbers {
    pub(crate) render_size: [u32; 2],
    pub(crate) jitter: [f32; 2],
    pub(crate) near: f32,
    pub(crate) far: f32,
    pub(crate) vertical_fov: f32,
    pub(crate) delta_seconds: f32,
    /// World to view, this frame.
    pub(crate) world_to_view: Mat4,
    /// View to clip, this frame, without the jitter.
    pub(crate) view_to_clip: Mat4,
    /// The renderer saw a camera cut: its pre-pass history was thrown away, or its upscaler
    /// starts over.
    pub(crate) cut: bool,
    /// The frame before this one generated too.
    pub(crate) continuing: bool,
}

/// The textures a generating frame draws into in place of the window: the HUD-less frame and
/// the UI layer, at the output's size in the window's format.
pub(crate) struct Targets {
    size: (u32, u32),
    format: wgpu::TextureFormat,
    hudless: wgpu::Texture,
    hudless_view: wgpu::TextureView,
    ui: wgpu::Texture,
    ui_view: wgpu::TextureView,
    /// The composite's inputs for the real frame.
    real: wgpu::BindGroup,
    /// A render thread's window's generated and real frames, held for the thread presenting
    /// them while the next frame is drawn (Phase 23): made with the first such frame.
    held: Option<[HeldImages; HELD_SLOTS]>,
}

/// One generating frame's images, held for the presenter, and the copies' inputs. (A render
/// thread's window only, which the web has none of.)
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct HeldImages {
    generated: wgpu::Texture,
    generated_copy: wgpu::BindGroup,
    real_view: wgpu::TextureView,
    real_copy: wgpu::BindGroup,
}

impl Targets {
    pub(crate) fn hudless_view(&self) -> &wgpu::TextureView {
        &self.hudless_view
    }

    pub(crate) fn ui_view(&self) -> &wgpu::TextureView {
        &self.ui_view
    }
}

/// The composite that puts the real frame together, for one target format.
struct Composite {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// Copies a held image -- a render thread's window's generated or real frame -- into the
    /// window's texture (`fs_copy`).
    copy: wgpu::RenderPipeline,
}

/// The renderer's frame generation: the setting, the generator, its targets and what was
/// presented. See the module documentation.
pub(crate) struct FrameGeneration {
    /// [`crate::Renderer::set_frame_generation`].
    mode: FrameGenerationMode,
    /// [`crate::Renderer::set_frame_generation_paused`].
    paused: bool,
    /// The window's swapchain was made with Streamline's Frame Generation behind it.
    behind_swapchain: bool,
    /// Streamline's Frame Generation could not start here, or stopped working.
    streamline_refused: bool,
    /// What Streamline last said it can do, once it was asked.
    capability: Option<Capability>,
    /// The engine's own dynamic mode ([`Resolved::EngineDynamic`]).
    controller: MultiplierController,
    /// What was last run of the mode, so that a change is logged once.
    resolved: Option<Resolved>,
    /// How many frames are shown for each one drawn, as last asked for.
    times: u8,
    /// Every frame's camera, for Streamline's constants.
    tracked_camera: Option<(Mat4, Mat4)>,
    /// The last frame numbered for Streamline.
    frame_number: u32,
    /// Made on the first frame that generates. Behind a lock because the frame graph holds the
    /// renderer by shared reference, as the upscaler is.
    generator: Mutex<Option<Generator>>,
    /// DLSS Frame Generation could not start here, or failed a frame: FSR 3's generator draws
    /// from then on.
    dlss_refused: bool,
    /// Whether DLSS Frame Generation's shim can run on the adapter, asked once.
    dlss_probe: Option<bool>,
    /// No generator could be made, or FSR 3's failed a frame: frame generation is off for
    /// good on this renderer.
    failed: bool,
    targets: Option<Targets>,
    composite: Option<Composite>,
    /// Last frame's world-to-view and view-to-clip, for DLSS's camera.
    previous_camera: Option<(Mat4, Mat4)>,
    /// The last frame drawn generated a frame, so the generator's history is the frame before
    /// this one.
    generated_last_frame: bool,
    /// The generator was made since the last generating frame.
    fresh: bool,
    /// Set by the frame graph's pass when the generator failed the frame.
    record_failed: AtomicBool,
    /// A real frame is drawn and waits to be presented.
    pending: bool,
    /// Frames in a row Streamline said something was wrong.
    #[cfg_attr(not(windows), allow(dead_code))]
    problems: u32,
    /// Which held images the next generating frame of a render thread's window draws into.
    next_held: usize,
    log: PresentLog,
}

impl FrameGeneration {
    /// Moves last frame's camera with the world (a floating origin's rebase, Phase 55c).
    pub(crate) fn shift_origin(&mut self, delta: ackee_core::math::Vec3) {
        for camera in [&mut self.previous_camera, &mut self.tracked_camera] {
            if let Some((view, _)) = camera.as_mut() {
                *view *= ackee_core::math::Mat4::from_translation(delta);
            }
        }
    }
}

impl FrameGeneration {
    pub(crate) fn new() -> Self {
        Self {
            mode: FrameGenerationMode::Off,
            paused: false,
            behind_swapchain: false,
            streamline_refused: false,
            capability: None,
            controller: MultiplierController::default(),
            resolved: None,
            times: 1,
            tracked_camera: None,
            frame_number: 0,
            generator: Mutex::new(None),
            dlss_refused: false,
            dlss_probe: None,
            failed: false,
            targets: None,
            composite: None,
            previous_camera: None,
            generated_last_frame: false,
            fresh: false,
            record_failed: AtomicBool::new(false),
            pending: false,
            problems: 0,
            next_held: 0,
            log: PresentLog::default(),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.mode.is_on()
    }

    pub(crate) fn mode(&self) -> FrameGenerationMode {
        self.mode
    }

    pub(crate) fn set_mode(&mut self, mode: FrameGenerationMode) {
        self.mode = mode;
    }

    pub(crate) fn paused(&self) -> bool {
        self.paused
    }

    pub(crate) fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Whether Streamline's Frame Generation stands behind the window's swapchain.
    pub(crate) fn behind_swapchain(&self) -> bool {
        self.behind_swapchain
    }

    /// Notes that the swapchain was made with Streamline's Frame Generation behind it, or
    /// without.
    pub(crate) fn set_behind_swapchain(&mut self, behind: bool) {
        self.behind_swapchain = behind;
        self.release();
    }

    pub(crate) fn streamline_refused(&self) -> bool {
        self.streamline_refused
    }

    /// Gives up on Streamline's Frame Generation for this renderer: another generator draws.
    pub(crate) fn refuse_streamline(&mut self, reason: &dyn std::fmt::Display) {
        tracing::warn!(
            %reason,
            "DLSS Frame Generation stopped; FSR 3's generator draws the in-between frames"
        );
        self.streamline_refused = true;
    }

    /// The most frames shown for each drawn here, and whether NVIDIA's dynamic mode runs.
    pub(crate) fn capability(&self) -> Capability {
        self.capability.unwrap_or_default()
    }

    /// How many frames are shown for each one drawn now: 1 while nothing is generated.
    pub(crate) fn times(&self) -> u8 {
        self.times
    }

    /// Notes this frame's camera and returns it with the last frame's.
    pub(crate) fn track_camera(&mut self, now: (Mat4, Mat4)) -> FrameGenerationCamera {
        let previous = self.tracked_camera.replace(now).unwrap_or(now);
        camera_of(now, previous)
    }

    /// This frame's number for Streamline: the one its latency markers carry, or the next of
    /// the renderer's own where it has none.
    pub(crate) fn number_frame(&mut self, latency_frame: u64) -> u32 {
        self.frame_number = match latency_frame {
            0 => self.frame_number.wrapping_add(1),
            frame => frame as u32,
        };
        self.frame_number
    }

    /// Tells Streamline what to generate from this frame's present on, or to pause.
    #[cfg(windows)]
    pub(crate) fn steer(
        &mut self,
        limits: DisplayLimits,
        drawn: Duration,
        dynamic_resolution: Option<[u32; 2]>,
    ) {
        use ackee_upscale::dlss::sl_generation::Multiplier;
        let capability = self.capability();
        let resolved = match self.paused {
            true => Resolved::Off,
            false => self.mode.resolve(Limits {
                machine: capability.most,
                vendor_dynamic: capability.dynamic,
                direct3d: limits.direct3d,
                vsync: limits.vsync,
                refresh: limits.refresh,
            }),
        };
        if !self.paused && self.resolved.replace(resolved) != Some(resolved) {
            tracing::info!(asked = self.mode.name(), runs = ?resolved, "frame generation");
        }
        let target = limits.target.or(limits.refresh).unwrap_or(0.0);
        let multiplier = match resolved {
            Resolved::Off => None,
            Resolved::Times(times) => Some(Multiplier::Fixed(times.into())),
            Resolved::VendorDynamic => Some(Multiplier::Dynamic {
                target: limits.target.unwrap_or(0.0).round() as u32,
            }),
            Resolved::EngineDynamic { most } => Some(Multiplier::Fixed(
                self.controller.step(drawn, target, most).into(),
            )),
        };
        self.times = match multiplier {
            None => 1,
            Some(Multiplier::Fixed(times)) => times as u8,
            Some(Multiplier::Dynamic { .. }) => self.times.max(2),
        };
        let slot = self
            .generator
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(Generator::Streamline(streamline)) = slot else {
            return;
        };
        if let Err(error) = streamline.set(multiplier, dynamic_resolution) {
            self.refuse_streamline(&error);
        }
    }

    /// Reads what Streamline did with the frame just presented: counts the frames it showed,
    /// and gives up on it where it says it cannot go on.
    #[cfg(windows)]
    pub(crate) fn after_present(&mut self) {
        let slot = self
            .generator
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(Generator::Streamline(streamline)) = slot else {
            return;
        };
        match streamline.state() {
            Ok(state) => {
                self.capability = Some(Capability {
                    most: (state.max_multiplier.clamp(2, 6)) as u8,
                    dynamic: state.dynamic,
                });
                let generated = u64::from(state.presented.saturating_sub(1));
                self.log.count_generated(generated);
                self.times = (state.presented.clamp(1, 6)) as u8;
                if let Some(problem) = state.problem() {
                    self.problems += 1;
                    if self.problems == PROBLEMS_BORNE {
                        self.refuse_streamline(&problem);
                    }
                } else {
                    self.problems = 0;
                }
            }
            Err(error) => self.refuse_streamline(&error),
        }
    }

    /// Whether a generator failed for good on this renderer.
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// Whether the generators take frames in `format`.
    pub(crate) fn takes_format(format: wgpu::TextureFormat) -> bool {
        GENERATOR_FORMATS.contains(&format)
    }

    /// Whether the generator submits the encoder it records into and carries on in a fresh
    /// one, which the frame graph has to know before it records (Phase 23): DLSS's did until
    /// 28e and still does on its older path ([`ackee_upscale::frame_generation::FrameGenerator::submits`]);
    /// otherwise it splices its work into the frame.
    pub(crate) fn submits(&self) -> bool {
        self.generator
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .is_some_and(Generator::submits)
    }

    /// The name of the generator drawing, if one is made.
    pub(crate) fn generator_name(&self) -> Option<&'static str> {
        self.generator
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(Generator::name)
    }

    pub(crate) fn targets(&self) -> Option<&Targets> {
        self.targets.as_ref()
    }

    pub(crate) fn log(&self) -> &PresentLog {
        &self.log
    }

    pub(crate) fn log_mut(&mut self) -> &mut PresentLog {
        &mut self.log
    }

    pub(crate) fn pending(&self) -> bool {
        self.pending
    }

    pub(crate) fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }

    /// A generating frame that could not be shown (the window had no texture to give): the
    /// next frame starts the generator over.
    pub(crate) fn skip_frame(&mut self) {
        self.generated_last_frame = false;
    }

    /// The held images a render thread's generating frame draws into (see
    /// [`FrameGeneration::held`]): the next of [`HELD_SLOTS`], made the first time. `None`
    /// without targets.
    pub(crate) fn next_held(&mut self, device: &wgpu::Device) -> Option<usize> {
        let (targets, composite) = (self.targets.as_mut()?, self.composite.as_ref()?);
        if targets.held.is_none() {
            targets.held = Some(std::array::from_fn(|_| {
                HeldImages::new(device, &composite.layout, targets.format, targets.size)
            }));
        }
        let slot = self.next_held;
        self.next_held = (slot + 1) % HELD_SLOTS;
        Some(slot)
    }

    /// The texture a render thread's generating frame draws its generated frame into, in
    /// place of the window's.
    pub(crate) fn held_generated(&self, slot: usize) -> Option<&wgpu::Texture> {
        Some(&self.targets.as_ref()?.held.as_ref()?[slot].generated)
    }

    /// Puts the real frame together into a held texture rather than the window's.
    pub(crate) fn record_real_held(&self, encoder: &mut wgpu::CommandEncoder, slot: usize) {
        if let Some(held) = self.targets.as_ref().and_then(|t| t.held.as_ref()) {
            self.record_real(encoder, &held[slot].real_view);
        }
    }

    /// What copies held images into a window's texture: the pipeline, and its inputs for the
    /// generated frame and for the real one.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn held(
        &self,
        slot: usize,
    ) -> Option<(wgpu::RenderPipeline, wgpu::BindGroup, wgpu::BindGroup)> {
        let held = &self.targets.as_ref()?.held.as_ref()?[slot];
        let composite = self.composite.as_ref()?;
        Some((
            composite.copy.clone(),
            held.generated_copy.clone(),
            held.real_copy.clone(),
        ))
    }

    /// Takes whether the last frame drawn generated, for the frame starting now.
    pub(crate) fn take_continuing(&mut self) -> bool {
        std::mem::take(&mut self.generated_last_frame)
    }

    /// Lets the generator and the targets go: frame generation is off, or cannot run here.
    /// The next frame that generates makes them again and starts over.
    pub(crate) fn release(&mut self) {
        *self
            .generator
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.targets = None;
        self.previous_camera = None;
        self.pending = false;
    }

    /// The composite is built from the shaders in force: after a reload it is made again.
    pub(crate) fn drop_composite(&mut self) {
        self.composite = None;
    }

    /// Readies a generating frame: the generator for the upscaler drawing (`dlss_upscales`:
    /// DLSS Super Resolution is), the targets at `size` in `format`, and the composite.
    /// Returns `(generates, targets_made)`: whether this frame generates, and whether the
    /// targets were made (again) for it, which starts the generator over.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        adapter: &wgpu::AdapterInfo,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        dlss_upscales: bool,
        behind_swapchain: bool,
        composite_source: impl FnOnce() -> Option<String>,
    ) -> (bool, bool) {
        if self.failed {
            return (false, false);
        }
        let wants_dlss = !behind_swapchain
            && dlss_upscales
            && !self.dlss_refused
            && self.dlss_available(adapter);
        let slot = self
            .generator
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.as_ref().is_none_or(|generator| {
            generator.is_dlss() != wants_dlss || generator.is_streamline() != behind_swapchain
        }) {
            *slot = None;
            let mut made = None;
            #[cfg(windows)]
            if behind_swapchain {
                match StreamlineGeneration::new(device) {
                    Ok(streamline) => made = Some(Generator::Streamline(Box::new(streamline))),
                    Err(error) => {
                        self.refuse_streamline(&crate::caps::why(&error));
                        return (false, false);
                    }
                }
            }
            if wants_dlss {
                match DlssFrameGeneration::new(device, queue) {
                    Ok(dlss) => made = Some(Generator::Dlss(Box::new(dlss))),
                    Err(error) => {
                        tracing::warn!(
                            reason = crate::caps::why(&error),
                            "DLSS Frame Generation could not start; FSR 3's generator draws the \
                             in-between frames"
                        );
                        self.dlss_refused = true;
                    }
                }
            }
            let made = match made {
                Some(made) => made,
                None => match fsr3_generator(device) {
                    Ok(fsr3) => Generator::Fsr3(Box::new(fsr3)),
                    Err(error) => {
                        tracing::error!(
                            %error,
                            "FSR 3's frame generator could not be made; frame generation is off"
                        );
                        self.failed = true;
                        return (false, false);
                    }
                },
            };
            tracing::info!(
                generator = made.name(),
                "frame generation draws the in-between frames"
            );
            *slot = Some(made);
            self.fresh = true;
        }
        if self.composite.as_ref().is_none_or(|c| c.format != format) {
            let Some(source) = composite_source() else {
                tracing::error!(
                    "the frame generation composite does not build; frame generation is off"
                );
                self.failed = true;
                return (false, false);
            };
            self.composite = Some(Composite::new(device, &source, format));
            self.targets = None;
        }
        let mut made = false;
        if self
            .targets
            .as_ref()
            .is_none_or(|targets| targets.size != size || targets.format != format)
        {
            let composite = self.composite.as_ref().expect("made above");
            self.targets = Some(Targets::new(device, &composite.layout, format, size));
            made = true;
        }
        (true, made)
    }

    fn dlss_available(&mut self, adapter: &wgpu::AdapterInfo) -> bool {
        *self
            .dlss_probe
            .get_or_insert_with(|| match DlssFrameGeneration::available(adapter) {
                Ok(()) => true,
                Err(error) => {
                    tracing::info!(
                        reason = crate::caps::why(&error),
                        "DLSS Frame Generation is not available; FSR 3's generator draws the \
                         in-between frames"
                    );
                    false
                }
            })
    }

    /// This frame's numbers for the generator, and whether it starts over: see the module
    /// documentation for when it does.
    pub(crate) fn prepare(
        &mut self,
        numbers: FrameNumbers,
        output_size: [u32; 2],
        transfer_function: TransferFunction,
        targets_made: bool,
    ) -> GenerationFrame {
        let fresh = std::mem::take(&mut self.fresh);
        let reset = fresh || targets_made || numbers.cut || !numbers.continuing;
        let now = (numbers.world_to_view, numbers.view_to_clip);
        let previous = match reset {
            true => now,
            false => self.previous_camera.unwrap_or(now),
        };
        self.previous_camera = Some(now);
        GenerationFrame {
            render_size: numbers.render_size,
            output_size,
            jitter: numbers.jitter,
            near: numbers.near,
            far: numbers.far,
            vertical_fov: numbers.vertical_fov,
            reset,
            delta_seconds: numbers.delta_seconds,
            transfer_function,
            camera: camera_of(now, previous),
        }
    }

    /// Records the generated frame into `output` (the frame graph's "frame generation" pass).
    /// DLSS's generator splices its evaluation into `commands`, as its upscaler does (on its
    /// older path it submits the encoder and replaces it). A failure is noted for
    /// [`FrameGeneration::finish_frame`] and leaves `output` undefined.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        commands: &mut dyn ackee_upscale::FrameCommands,
        frame: &GenerationFrame,
        depth: &wgpu::Texture,
        motion: &wgpu::Texture,
        output: &wgpu::Texture,
    ) {
        let Some(targets) = self.targets.as_ref() else {
            self.record_failed.store(true, Ordering::Relaxed);
            return;
        };
        let mut slot = self
            .generator
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(generator) = slot.as_mut() else {
            self.record_failed.store(true, Ordering::Relaxed);
            return;
        };
        if let Generator::Dlss(dlss) = generator {
            dlss.set_camera(Some(frame.camera));
        }
        let inputs = InterpolationInputs {
            current: &targets.hudless,
            depth,
            motion,
            ui: Some(&targets.ui),
            output,
            render_size: frame.render_size,
            output_size: frame.output_size,
            jitter: frame.jitter,
            near: frame.near,
            far: frame.far,
            vertical_fov: frame.vertical_fov,
            reset: frame.reset,
            delta_seconds: frame.delta_seconds,
            transfer_function: frame.transfer_function,
        };
        let name = generator.name();
        let recorded = match generator {
            Generator::Dlss(dlss) => dlss.record_into(device, queue, commands, &inputs),
            Generator::Fsr3(fsr3) => fsr3.record_into(device, queue, commands, &inputs),
            #[cfg(windows)]
            Generator::Streamline(streamline) => {
                streamline.tag(device, commands, &inputs, Some(frame.camera))
            }
        };
        if let Err(error) = recorded {
            tracing::error!(generator = name, %error, "frame generation failed a frame");
            self.record_failed.store(true, Ordering::Relaxed);
        }
    }

    /// After a generating frame's commands are recorded: whether the generator drew its frame.
    /// A DLSS generator that failed gives way to FSR 3's from the next frame; FSR 3's failing
    /// turns frame generation off for good.
    pub(crate) fn finish_frame(&mut self) -> bool {
        let ok = !self.record_failed.swap(false, Ordering::Relaxed);
        if !ok {
            let slot = self
                .generator
                .get_mut()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match slot.take() {
                Some(Generator::Dlss(_)) => {
                    tracing::warn!(
                        "DLSS Frame Generation failed a frame; FSR 3's generator draws from the \
                         next frame on"
                    );
                    self.dlss_refused = true;
                }
                #[cfg(windows)]
                Some(Generator::Streamline(_)) => {
                    self.refuse_streamline(&"it refused a frame");
                }
                _ => {
                    tracing::error!(
                        "FSR 3's frame generator failed a frame; frame generation is off"
                    );
                    self.failed = true;
                    self.targets = None;
                }
            }
        }
        self.generated_last_frame = ok;
        ok
    }

    /// Records the real frame -- the HUD-less frame with the UI layer over it -- into `target`.
    pub(crate) fn record_real(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        let (Some(targets), Some(composite)) = (self.targets.as_ref(), self.composite.as_ref())
        else {
            return;
        };
        let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
            label: Some("ackee frame generation composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&composite.pipeline);
        pass.set_bind_group(0, &targets.real, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Frames in a row Streamline may say something is wrong before it is given up on: the first few
/// after a change (a new swapchain, Reflex starting) are not a fault.
#[cfg_attr(not(windows), allow(dead_code))]
const PROBLEMS_BORNE: u32 = 60;

/// What Streamline said a machine can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Capability {
    /// The most frames shown for each drawn.
    pub(crate) most: u8,
    /// NVIDIA's Dynamic Multi Frame Generation runs.
    pub(crate) dynamic: bool,
}

impl Default for Capability {
    fn default() -> Self {
        Self {
            most: 2,
            dynamic: false,
        }
    }
}

/// What the window's display says about how many frames to show.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct DisplayLimits {
    pub(crate) direct3d: bool,
    pub(crate) vsync: bool,
    pub(crate) refresh: Option<f32>,
    /// The frame rate the dynamic mode aims at, where one is set.
    pub(crate) target: Option<f32>,
}

/// Two frames' world-to-view and view-to-clip, as the generators take them.
fn camera_of(now: (Mat4, Mat4), previous: (Mat4, Mat4)) -> FrameGenerationCamera {
    FrameGenerationCamera {
        world_to_view: now.0.to_cols_array(),
        view_to_clip: now.1.to_cols_array(),
        previous_world_to_view: previous.0.to_cols_array(),
        previous_view_to_clip: previous.1.to_cols_array(),
    }
}

/// How a generator reads frames in `format`: an sRGB format reads linear values; a non-sRGB
/// 8-bit one holds sRGB-encoded values; the two HDR surfaces hold scRGB and PQ in nits.
pub(crate) fn transfer_function(
    format: wgpu::TextureFormat,
    brightness: crate::grading::DisplayBrightness,
) -> TransferFunction {
    use crate::grading::DisplayOutput;
    match DisplayOutput::for_format(format) {
        DisplayOutput::Srgb if format.is_srgb() => TransferFunction::LINEAR,
        DisplayOutput::Srgb => TransferFunction::Srgb,
        DisplayOutput::ScRgb => TransferFunction::ScRgb {
            min_luminance: 0.0,
            max_luminance: brightness.peak.max(80.0),
        },
        DisplayOutput::Pq => TransferFunction::Pq {
            max_luminance: brightness.peak,
        },
    }
}

/// FSR 3's generator, with any validation error its pipelines raise caught rather than
/// taken down the process.
fn fsr3_generator(device: &wgpu::Device) -> Result<Fsr3FrameGeneration, String> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let generator = Fsr3FrameGeneration::new(device);
    match pollster::block_on(scope.pop()) {
        Some(error) => Err(error.to_string()),
        None => Ok(generator),
    }
}

impl Targets {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        let texture = |label, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        // The generators copy the HUD-less frame into their history, and read both.
        let hudless = texture(
            "ackee hud-less frame",
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let ui = texture(
            "ackee ui layer",
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let hudless_view = hudless.create_view(&Default::default());
        let ui_view = ui.create_view(&Default::default());
        let real = composite_group(device, layout, &hudless_view, &ui_view);
        Self {
            size,
            format,
            hudless,
            hudless_view,
            ui,
            ui_view,
            real,
            held: None,
        }
    }
}

/// The composite's inputs: a colour and a UI layer.
fn composite_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    colour: &wgpu::TextureView,
    ui: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee frame generation composite"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(colour),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(ui),
            },
        ],
    })
}

impl HeldImages {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        let texture = |label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                // As a window's texture is drawn into, and read by the copy into one.
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let generated = texture("ackee held generated frame");
        let real = texture("ackee held real frame");
        let generated_view = generated.create_view(&Default::default());
        let real_view = real.create_view(&Default::default());
        // The copy reads only the first; the layout wants both.
        Self {
            generated_copy: composite_group(device, layout, &generated_view, &generated_view),
            real_copy: composite_group(device, layout, &real_view, &real_view),
            generated,
            real_view,
        }
    }
}

impl Composite {
    fn new(device: &wgpu::Device, source: &str, format: wgpu::TextureFormat) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee frame generation composite"),
            entries: &[texture(0), texture(1)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee frame generation composite"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee frame generation composite"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(source)),
        });
        let pipeline = |entry: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("ackee frame generation composite"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            format,
            layout,
            pipeline: pipeline("fs_composite"),
            copy: pipeline("fs_copy"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A present timed on the GPU gets its time whether the time comes back before the
    /// present is noted (a real frame presented on another thread) or after; a time for a
    /// present never made is let go.
    #[test]
    fn gpu_times_find_their_presents_by_key() {
        let ms = |ms: u64| Duration::from_millis(ms);
        let mut log = PresentLog::default();
        log.record_timed(ms(1), true, Some(10));
        log.set_ready(10, ms(3));
        log.set_ready(11, ms(6));
        log.record_timed(ms(2), false, Some(11));
        log.record_timed(ms(4), true, Some(12));
        log.record_at(ms(5), false);
        log.set_ready(99, ms(9));
        let ready: Vec<_> = log.recent().iter().map(|record| record.ready).collect();
        assert_eq!(ready, [Some(ms(3)), Some(ms(6)), None, None]);
        log.set_ready(12, ms(7));
        assert_eq!(log.recent()[2].ready, Some(ms(7)));
        for key in 100..100 + KEYS_KEPT as u64 * 2 {
            log.set_ready(key, ms(1));
        }
        assert_eq!(
            log.early.len(),
            KEYS_KEPT,
            "times for no present are let go"
        );
    }

    #[test]
    fn the_log_counts_every_present_and_keeps_the_recent_ones() {
        let mut log = PresentLog::default();
        for i in 0..PRESENT_HISTORY + 10 {
            log.record(i % 2 == 0);
        }
        assert_eq!(log.presented(), (PRESENT_HISTORY + 10) as u64);
        assert_eq!(log.generated(), (PRESENT_HISTORY / 2 + 5) as u64);
        assert_eq!(log.recent().len(), PRESENT_HISTORY);
        assert!(
            log.recent()
                .iter()
                .zip(log.recent().iter().skip(1))
                .all(|(a, b)| a.at <= b.at)
        );
    }

    #[test]
    fn the_transfer_function_follows_the_window_format() {
        let brightness = crate::grading::DisplayBrightness::default();
        assert_eq!(
            transfer_function(wgpu::TextureFormat::Bgra8UnormSrgb, brightness),
            TransferFunction::LINEAR
        );
        assert_eq!(
            transfer_function(wgpu::TextureFormat::Bgra8Unorm, brightness),
            TransferFunction::Srgb
        );
        assert_eq!(
            transfer_function(wgpu::TextureFormat::Rgba16Float, brightness),
            TransferFunction::ScRgb {
                min_luminance: 0.0,
                max_luminance: 1000.0
            }
        );
        assert_eq!(
            transfer_function(wgpu::TextureFormat::Rgb10a2Unorm, brightness),
            TransferFunction::Pq {
                max_luminance: 1000.0
            }
        );
    }
}

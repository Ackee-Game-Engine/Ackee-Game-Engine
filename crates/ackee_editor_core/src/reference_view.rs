//! The Path Traced view (Phase 48b): the baker's path tracer accumulating the scene from the
//! editor's camera, for checking the renderer's lighting against ground truth.
//!
//! On while the viewport's Show menu has it. Each frame adds a sample a pixel at a fraction of
//! the viewport's size; anything that changes the picture -- the camera, the scene, the size --
//! starts it over. It traces what the baker sees: geometry, base colours and emission, the
//! lights and the sky, the same diffuse model the probes are baked with.

use ackee_bake::gpu::GpuBaker;
use ackee_bake::gpu::view::ReferenceView;
use ackee_bake::reference::ViewCamera;
use ackee_engine::core::math::Vec3;
use ackee_engine::render::exposure::LUMINANCE_PER_UNIT;
use ackee_engine::render::{AutoExposure, Exposure, MIDDLE_GREY, ev100_from_luminance};
use ackee_engine::render_volumes::blended_settings_at;
use ackee_engine::scene::format::ExposureModeDesc;

use crate::editor::Editor;

/// Bounces a path takes: the probes' default.
const BOUNCES: u32 = 2;
/// The image is this fraction of the viewport in each direction.
const SCALE: u32 = 4;
/// Samples a pixel added each frame.
const PER_FRAME: u32 = 1;

/// The image so far, ready to show.
#[derive(Debug, Clone)]
pub struct ReferenceImage {
    pub width: u32,
    pub height: u32,
    /// Exposed by the camera's exposure value, tone mapped and in sRGB.
    pub rgba8: Vec<u8>,
    pub samples: u32,
    /// The multiplier the image was exposed by, in the renderer's HDR units.
    pub exposure: f32,
}

/// What the view keeps between frames.
#[derive(Default)]
pub struct ReferenceState {
    baker: Option<GpuBaker>,
    view: Option<(ReferenceView, u64)>,
    error: Option<String>,
}

impl std::fmt::Debug for ReferenceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReferenceState")
            .field("samples", &self.view.as_ref().map(|(v, _)| v.samples()))
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// The multiplier the composite would meter for this image once settled: the geometric mean
/// of its luminance put at middle grey, within the meter's EV bounds, as `exposure.wgsl`'s
/// `target_log_exposure` does with its histogram.
pub fn metered_exposure(pixels: &[Vec3], auto: &AutoExposure) -> f32 {
    // A luminance below this is black to the meter, as `METER_BLACK` is to the shader's.
    const BLACK: f32 = 1e-5;
    let (sum, count) = pixels
        .iter()
        .map(|c| c.dot(Vec3::new(0.2126, 0.7152, 0.0722)))
        .filter(|&l| l > BLACK)
        .fold((0.0f64, 0u32), |(sum, n), l| {
            (sum + f64::from(l.log2()), n + 1)
        });
    let average = if count == 0 {
        BLACK
    } else {
        ((sum / f64::from(count)) as f32).exp2()
    };
    let ev100 = ev100_from_luminance(average * LUMINANCE_PER_UNIT)
        .clamp(auto.min_ev, auto.max_ev.max(auto.min_ev));
    let bounded = ev100.exp2() / 8.0 / LUMINANCE_PER_UNIT;
    MIDDLE_GREY * auto.compensation.exp2() / bounded
}

/// Tone maps and encodes one pixel's radiance.
fn encode(c: Vec3, exposure: f32) -> [u8; 4] {
    let srgb = |v: f32| {
        let v = v * exposure;
        let v = v / (1.0 + v);
        let v = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };
    [srgb(c.x), srgb(c.y), srgb(c.z), 255]
}

impl Editor {
    /// The path tracer's camera for a `width` by `height` viewport: the editor's viewpoint and
    /// field of view, at a fraction of the viewport's size.
    pub fn reference_camera(&self, width: u32, height: u32) -> ViewCamera {
        let (width, height) = ((width / SCALE).max(8), (height / SCALE).max(8));
        let transform = self.camera.transform();
        ViewCamera {
            position: transform.translation,
            forward: transform.rotation * Vec3::NEG_Z,
            up: transform.rotation * Vec3::Y,
            fov_y_radians: self.camera.fov_y_degrees.to_radians(),
            width,
            height,
        }
    }

    /// The exposure the viewport would use at the editor's camera: the scene's environment
    /// blended with the render volumes around the camera, as the renderer is given it.
    pub fn reference_exposure(&self) -> Exposure {
        let viewpoint = self.camera.transform().translation;
        let settings = match blended_settings_at(self.world(), Some(viewpoint)) {
            Some(active) => active.settings,
            None => ackee_engine::scene::volume::RenderSettings::from_environment(
                &self.document().environment,
            ),
        };
        match settings.exposure_mode {
            None => Exposure::Manual(settings.exposure),
            Some(ExposureModeDesc::Physical) => Exposure::Physical,
            Some(ExposureModeDesc::Auto(auto)) => Exposure::Auto(AutoExposure {
                min_ev: auto.min_ev,
                max_ev: auto.max_ev,
                speed_up: auto.speed_up,
                speed_down: auto.speed_down,
                compensation: auto.compensation,
            }),
        }
    }

    /// Adds a frame's samples to the Path Traced view of a `width` by `height` viewport and
    /// returns the image so far; starts over when the camera or the scene has changed. `Err`
    /// says why there is none (no GPU, a scene that does not gather).
    ///
    /// The image is exposed as the viewport is: by the scene's multiplier, by the physical
    /// camera's settings (the editor's camera has none, so the defaults, as the renderer uses),
    /// or, where the scene meters, by metering the traced image itself as the auto-exposure
    /// would once settled. A change of exposure alone re-exposes the samples already taken
    /// rather than starting over.
    pub fn reference_view(&mut self, width: u32, height: u32) -> Result<ReferenceImage, String> {
        let camera = self.reference_camera(width, height);
        let (width, height) = (camera.width, camera.height);
        let exposure = self.reference_exposure();
        // The scene as the tracer sees it: its exposure is applied after, so changing it alone
        // keeps the samples.
        let mut traced = self.document().clone();
        traced.environment.exposure = 1.0;
        traced.environment.exposure_mode = None;
        let document = ron::to_string(&traced).unwrap_or_default();
        let key = hash(format!("{document}{camera:?}").as_bytes());
        let asset_root = self.asset_root().to_path_buf();
        let resolved = self
            .document()
            .resolve_prefabs(&asset_root)
            .map_err(|e| e.to_string())?;
        let state = &mut self.reference;
        if state.baker.is_none() {
            // Looking for a GPU takes a moment; one that was not there is not looked for again.
            if let Some(error) = &state.error {
                return Err(error.clone());
            }
            match GpuBaker::new() {
                Ok(baker) => state.baker = Some(baker),
                Err(error) => {
                    state.error = Some(error.clone());
                    return Err(error);
                }
            }
        }
        let baker = state.baker.as_mut().expect("made above");
        if state.view.as_ref().is_none_or(|(_, k)| *k != key) {
            let (scene, _) = ackee_bake::scene::gather(&resolved, &asset_root)?;
            let view = baker.reference_view(&scene, camera, BOUNCES, 1)?;
            state.view = Some((view, key));
        }
        let (view, _) = state.view.as_mut().expect("made above");
        baker.accumulate(view, PER_FRAME)?;
        let pixels = baker.read_view(view)?;
        let multiplier = match exposure {
            Exposure::Auto(auto) => metered_exposure(&pixels, &auto),
            fixed => fixed.multiplier(self.camera.camera().physical.as_ref()),
        };
        Ok(ReferenceImage {
            width,
            height,
            rgba8: pixels.iter().flat_map(|&c| encode(c, multiplier)).collect(),
            samples: view.samples(),
            exposure: multiplier,
        })
    }

    /// Lets the Path Traced view's GPU and image go, when the view is turned off.
    pub fn close_reference_view(&mut self) {
        self.reference.view = None;
    }
}

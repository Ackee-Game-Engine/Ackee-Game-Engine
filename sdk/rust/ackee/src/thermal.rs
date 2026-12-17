//! A thermal imager's picture (ABI 1.57, ADR 0159): the frame drawn by how warm things are rather
//! than by the light on them, for a gunner's sight or a pilot's pod.
//!
//! ```ignore
//! ctx.set_thermal_view(Some(ThermalView {
//!     white_hot: self.white_hot,
//!     gain: 1.5,
//!     noise: 0.3,
//!     resolution: 0.5,
//! }));
//! // What glows in it: an engine deck, a barrel that has fired, a fire.
//! ctx.set_field(deck, "Heat", "kelvin", Value::F32(60.0));
//! // ...and back to the day sight:
//! ctx.set_thermal_view(None);
//! ```
//!
//! It is drawn on the Full tier only. Where it is not (the Downlevel tier, a headless run, an
//! engine older than 1.57) `set_thermal_view` answers false and the frame stays lit.

use ackee_script_api::*;

use crate::Context;

/// A thermal imager's picture of the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalView {
    /// Hot things white on black; otherwise black on white.
    pub white_hot: bool,
    /// How much of the picture a degree takes: 1 for ground by day with contrast to spare, more to
    /// find a warm engine sooner and to be blinded by a fire sooner.
    pub gain: f32,
    /// The sensor's noise, 0 for none to 1 for an old one.
    pub noise: f32,
    /// The sensor's pixels along each side, as a share of the window's: above 0, to 1.
    pub resolution: f32,
}

impl Default for ThermalView {
    fn default() -> Self {
        Self {
            white_hot: true,
            gain: 1.0,
            noise: 0.25,
            resolution: 1.0,
        }
    }
}

/// A thermal imager's picture (ABI 1.57).
impl Context<'_> {
    /// Whether the engine has a thermal view (ABI 1.57). Whether this machine draws it is
    /// [`Context::set_thermal_view`]'s answer.
    pub fn has_thermal_view(&self) -> bool {
        self.api().abi_minor >= ACKEE_THERMAL_VIEW_MINOR
    }

    /// Draws the frame as a thermal imager sees it, or with `None` as the light has it. It stays as
    /// set, across frames and scene loads, until it is set again. True when it will be drawn (or, for
    /// `None`, is off); false for a view that is not one (a gain or a resolution not above 0, a noise
    /// below it, a number that is not finite), which leaves it as it was, and false with the lit
    /// frame where nothing draws it: the Downlevel tier, a headless run, or an engine older than
    /// 1.57.
    pub fn set_thermal_view(&mut self, view: Option<ThermalView>) -> bool {
        if !self.has_thermal_view() {
            return false;
        }
        match view {
            Some(view) => {
                let raw = AckeeThermalView {
                    white_hot: u32::from(view.white_hot),
                    gain: view.gain,
                    noise: view.noise,
                    resolution: view.resolution,
                };
                host_call!(self, thermal_view_set, &raw)
            }
            None => host_call!(self, thermal_view_set, std::ptr::null()),
        }
    }
}

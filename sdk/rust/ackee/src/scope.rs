//! A scope's lens (ABI 1.55, ADR 0154): the scene drawn a second time from the active camera,
//! along its own forward but through a narrower field of view, and shown in a circle over the
//! frame, under the game's interface. What a rifle scope needs when the world round the lens
//! stays at the player's own field of view.
//!
//! ```ignore
//! let shown = ctx.set_scope_view(Some(ScopeView {
//!     fov_degrees: 75.0 / 6.0, // a 6x scope on a 75 degree camera
//!     center: Vec2::new(0.5, 0.5),
//!     radius: 0.3,
//!     feather: 0.05,
//! }));
//! // ...and when the rifle is lowered:
//! ctx.set_scope_view(None);
//! ```
//!
//! The lens is drawn on the Full tier only. Where it is not drawn (the Downlevel tier, a
//! headless run, an engine older than 1.55) `set_scope_view` answers false, and a game can
//! zoom the camera itself instead.

use ackee_script_api::*;

use crate::{Context, Vec2};

/// A scope's lens: a second view of the scene from the active camera, at a narrower field of view, shown in a circle over the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScopeView {
    /// Vertical field of view inside the lens, degrees (e.g. 75/6 for a 6x scope).
    pub fov_degrees: f32,
    /// Centre of the lens on screen, 0..1 from the window's left and top.
    pub center: Vec2,
    /// Radius of the lens, as a share of the window's height.
    pub radius: f32,
    /// Width of the soft edge, as a share of the radius (0 = hard edge).
    pub feather: f32,
}

impl ScopeView {
    fn to_raw(self) -> AckeeScopeView {
        AckeeScopeView {
            fov_degrees: self.fov_degrees,
            center: AckeeVec2 {
                x: self.center.x,
                y: self.center.y,
            },
            radius: self.radius,
            feather: self.feather,
        }
    }
}

/// A scope's lens (ABI 1.55).
impl Context<'_> {
    /// Whether the engine has a scope's lens (ABI 1.55). Whether this machine draws it is
    /// [`Context::set_scope_view`]'s answer.
    pub fn has_scope_view(&self) -> bool {
        self.api().abi_minor >= ACKEE_SCOPE_VIEW_MINOR
    }

    /// Shows a scope's lens, or with `None` takes it away. It stays as set, across frames and
    /// scene loads, until it is set again. True when the lens will be drawn (or, for `None`, is
    /// off); false for a view that is not one (a field of view not above 0 and below 180, a
    /// radius not above 0, a number that is not finite), which leaves the lens as it was, and
    /// false with no lens where nothing draws it: the Downlevel tier, a headless run, or an
    /// engine older than 1.55.
    pub fn set_scope_view(&mut self, view: Option<ScopeView>) -> bool {
        if !self.has_scope_view() {
            return false;
        }
        match view {
            Some(view) => {
                let raw = view.to_raw();
                host_call!(self, scope_view_set, &raw)
            }
            None => host_call!(self, scope_view_set, std::ptr::null()),
        }
    }
}

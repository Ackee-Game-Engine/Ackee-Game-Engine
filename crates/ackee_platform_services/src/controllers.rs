//! A platform's controller layer (Phase 60b): Steam Input, where the game runs under Steam.
//!
//! Steam Input reads controllers itself and hands the game named actions rather than buttons:
//! the player (or Steam's community) binds them per controller, the Steam Deck's own controls
//! included, and Steam draws the glyphs. A game's actions are the input map's, by the same
//! names; its action sets are the input map's contexts (Phase 54d), the topmost active one
//! active, `Default` without one. The engine turns each controller into a pad slot whose actions
//! come from here, so gameplay reads `action_down("Jump")` as it always has.
//!
//! Where there is no such layer (no Steam, or Steam Input off for the game), pads come through
//! gilrs as before.

use std::collections::BTreeMap;
use std::fmt::Debug;

/// What kind of controller it is, for its family and its prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ControllerKind {
    Xbox,
    PlayStation,
    Switch,
    SteamController,
    /// The Steam Deck's own controls.
    SteamDeck,
    #[default]
    Other,
}

/// A controller the layer has: its handle, stable while it is connected, and its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Controller {
    pub handle: u64,
    pub kind: ControllerKind,
}

/// What a controller has beyond buttons and sticks, as `PadCapabilities::bits`: motion (1),
/// adaptive triggers (2) and HD haptics (4).
pub type CapabilityBits = u32;

/// How an adaptive trigger pushes back. Positions and strengths run 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum TriggerFeel {
    #[default]
    Off,
    Feedback {
        start: f32,
        strength: f32,
    },
    Weapon {
        start: f32,
        end: f32,
        strength: f32,
    },
    Vibration {
        start: f32,
        strength: f32,
        frequency: f32,
    },
}

/// A controller layer. Every call is from the game's main thread, once a frame or less.
pub trait ControllerInput: Send + Sync + Debug {
    /// Reads the controllers: once a frame, before anything asks.
    fn update(&mut self) {}
    /// The controllers connected now.
    fn controllers(&self) -> Vec<Controller>;
    /// Makes an action set (by name) the controller's. False for a set the game's
    /// configuration does not have.
    fn activate_action_set(&mut self, controller: u64, set: &str) -> bool;
    /// A digital action's state.
    fn digital(&self, controller: u64, action: &str) -> bool;
    /// An analog action's position: a stick's or a trackpad's two axes, a trigger's in `x`.
    fn analog(&self, controller: u64, action: &str) -> [f32; 2];
    /// The image the platform draws for what the action is bound to on the controller: a file
    /// path.
    fn glyph(&self, _controller: u64, _action: &str) -> Option<String> {
        None
    }
    /// Whether the game runs on a Steam Deck.
    fn on_deck(&self) -> bool {
        false
    }
    /// The controller's gyro (radians a second) and accelerometer (metres a second squared).
    fn motion(&self, _controller: u64) -> Option<([f32; 3], [f32; 3])> {
        None
    }
    fn capabilities(&self, _controller: u64) -> CapabilityBits {
        0
    }
    fn rumble(&mut self, _controller: u64, _strong: f32, _weak: f32) {}
    fn trigger_effect(&mut self, _controller: u64, _right: bool, _feel: TriggerFeel) {}
    fn haptic_pulse(&mut self, _controller: u64, _right: bool, _strength: f32, _seconds: f32) {}
}

/// Controllers in memory, every call written down: what tests and replays drive.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecordingControllers {
    pub controllers: Vec<Controller>,
    /// Digital actions held, by controller and name.
    pub digital: BTreeMap<(u64, String), bool>,
    pub analog: BTreeMap<(u64, String), [f32; 2]>,
    /// Glyph paths by action.
    pub glyphs: BTreeMap<String, String>,
    /// The action sets the game has; empty, every set is known.
    pub sets: Vec<String>,
    /// The set each controller has.
    pub active_sets: BTreeMap<u64, String>,
    pub deck: bool,
    pub motion: BTreeMap<u64, ([f32; 3], [f32; 3])>,
    pub capabilities: BTreeMap<u64, CapabilityBits>,
    /// Every output call: `rumble 1 0.5 0.25`, `trigger 1 right Weapon`, `haptic 1 left 0.8`.
    pub calls: Vec<String>,
}

impl ControllerInput for RecordingControllers {
    fn controllers(&self) -> Vec<Controller> {
        self.controllers.clone()
    }

    fn activate_action_set(&mut self, controller: u64, set: &str) -> bool {
        if !self.sets.is_empty() && !self.sets.iter().any(|s| s == set) {
            return false;
        }
        self.active_sets.insert(controller, set.to_owned());
        true
    }

    fn digital(&self, controller: u64, action: &str) -> bool {
        self.digital
            .get(&(controller, action.to_owned()))
            .copied()
            .unwrap_or(false)
    }

    fn analog(&self, controller: u64, action: &str) -> [f32; 2] {
        self.analog
            .get(&(controller, action.to_owned()))
            .copied()
            .unwrap_or_default()
    }

    fn glyph(&self, _controller: u64, action: &str) -> Option<String> {
        self.glyphs.get(action).cloned()
    }

    fn on_deck(&self) -> bool {
        self.deck
    }

    fn motion(&self, controller: u64) -> Option<([f32; 3], [f32; 3])> {
        self.motion.get(&controller).copied()
    }

    fn capabilities(&self, controller: u64) -> CapabilityBits {
        self.capabilities.get(&controller).copied().unwrap_or(0)
    }

    fn rumble(&mut self, controller: u64, strong: f32, weak: f32) {
        self.calls
            .push(format!("rumble {controller} {strong} {weak}"));
    }

    fn trigger_effect(&mut self, controller: u64, right: bool, feel: TriggerFeel) {
        let side = if right { "right" } else { "left" };
        self.calls
            .push(format!("trigger {controller} {side} {feel:?}"));
    }

    fn haptic_pulse(&mut self, controller: u64, right: bool, strength: f32, seconds: f32) {
        let side = if right { "right" } else { "left" };
        self.calls
            .push(format!("haptic {controller} {side} {strength} {seconds}"));
    }
}

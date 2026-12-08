//! Input contexts (Phase 54d): sets of actions and axes that stack by priority — on foot, in a
//! vehicle, in a menu — with triggers that turn a binding into an action (hold, tap, double tap,
//! chord, combo), modifiers that shape an axis (dead zone, invert, swizzle, scale, curve), and
//! bindings a player changes at run time, kept in an override file.
//!
//! An input map without `contexts` reads exactly as it did. With them, asking for an action
//! walks the active contexts from the highest priority down (the latest pushed of equals): the
//! first that declares the action answers, and a context that `blocks_lower` hides everything
//! beneath it, the map's own actions and axes included. Triggers keep time, so
//! [`InputMap::update_contexts`] runs once a frame, before gameplay reads input; a replay runs
//! it with the recording's frames and so fires a hold on the same frame it fired live.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_core::math::Vec2;
use serde::{Deserialize, Serialize};

use crate::Input;
use crate::actions::{AxisBinding, Binding, InputMap};
use crate::gamepad::PadButton;

/// What turns a context action's bindings into the action.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum Trigger {
    /// Down while a binding is held; pressed on the frame one goes down. How the map's own
    /// actions behave.
    #[default]
    Down,
    /// Pressed once a binding has been held this long; down from then until it is let go.
    Hold { seconds: f32 },
    /// Pressed on the frame a binding is let go, if it was held no longer than this.
    Tap {
        #[serde(default = "default_tap")]
        max_seconds: f32,
    },
    /// Pressed on the second press of a binding within this long of the first.
    DoubleTap {
        #[serde(default = "default_double_tap")]
        within: f32,
    },
    /// As `Down`, but only while another action is held too (a modifier key: `Shift` + `E`).
    Chord { with: String },
    /// Pressed when these actions are pressed in order, each within `within` seconds of the
    /// one before. The action's own bindings are not used.
    Combo {
        steps: Vec<String>,
        #[serde(default = "default_combo")]
        within: f32,
    },
}

fn default_tap() -> f32 {
    0.25
}

fn default_double_tap() -> f32 {
    0.3
}

fn default_combo() -> f32 {
    0.5
}

/// A context's action: its bindings and the trigger that reads them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextAction {
    pub bindings: Vec<Binding>,
    pub trigger: Trigger,
}

/// A change to an axis or a vector, in the order they are listed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum AxisModifier {
    /// Below `lower` is nothing, above `upper` is everything, and between is rescaled to fill
    /// `[0, 1]`. Along the axis for an axis; along the length for a vector, so a diagonal is
    /// treated as a cardinal is.
    DeadZone {
        #[serde(default)]
        lower: f32,
        #[serde(default = "one")]
        upper: f32,
    },
    /// Flips the axis, or the whole vector.
    Invert,
    /// Flips a vector's x (an axis's value).
    InvertX,
    /// Flips a vector's y (nothing, for an axis).
    InvertY,
    /// Swaps a vector's x and y (nothing, for an axis).
    Swizzle,
    Scale(f32),
    /// Raises the magnitude to this power, keeping its sign or direction: above 1 gives fine
    /// control near the centre.
    Curve(f32),
}

fn one() -> f32 {
    1.0
}

impl AxisModifier {
    fn apply(self, v: Vec2) -> Vec2 {
        match self {
            Self::DeadZone { lower, upper } => {
                let length = v.length();
                if length <= lower || length <= 0.0 {
                    return Vec2::ZERO;
                }
                let span = (upper - lower).max(f32::EPSILON);
                v / length * ((length - lower) / span).min(1.0)
            }
            Self::Invert => -v,
            Self::InvertX => Vec2::new(-v.x, v.y),
            Self::InvertY => Vec2::new(v.x, -v.y),
            Self::Swizzle => Vec2::new(v.y, v.x),
            Self::Scale(s) => v * s,
            Self::Curve(power) => {
                let length = v.length();
                if length <= 0.0 {
                    v
                } else {
                    v / length * length.powf(power)
                }
            }
        }
    }

    /// The modifier on an axis's value, which is a vector's x.
    fn apply_scalar(self, value: f32) -> f32 {
        match self {
            // On an axis these mean nothing.
            Self::InvertY | Self::Swizzle => value,
            other => other.apply(Vec2::new(value, 0.0)).x,
        }
    }
}

/// A context's axis: its bindings and modifiers.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextAxis {
    pub binding: AxisBinding,
    pub modifiers: Vec<AxisModifier>,
}

/// A context's two-axis input (a stick, or WASD): x and y, then modifiers on the pair.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextVector {
    pub x: AxisBinding,
    pub y: AxisBinding,
    pub modifiers: Vec<AxisModifier>,
}

/// One input context.
///
/// ```ron
/// "Vehicle": (
///     priority: 10,
///     actions: {
///         "Horn": (bindings: [Key(KeyH)]),
///         "Exit": (bindings: [Key(KeyF), PadButton(North)], trigger: Hold(seconds: 0.5)),
///     },
///     vectors: {
///         "Steer": (x: (negative: [Key(KeyA)], positive: [Key(KeyD)], analog: [(axis: LeftStickX)]),
///                   modifiers: [DeadZone(lower: 0.15)]),
///     },
/// ),
/// ```
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextDesc {
    /// Higher answers first.
    pub priority: i32,
    /// Hides every action and axis of the contexts beneath it, and the map's own: a menu.
    pub blocks_lower: bool,
    /// Active from the start.
    pub active: bool,
    pub actions: BTreeMap<String, ContextAction>,
    pub axes: BTreeMap<String, ContextAxis>,
    pub vectors: BTreeMap<String, ContextVector>,
}

/// Bindings a player has changed, by `action` for the map's own actions and axes and
/// `context/action` for a context's. Saved per player (see [`override_file_name`]) and recorded
/// with a replay, so the replay presses what the player pressed.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InputOverrides {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub actions: BTreeMap<String, Vec<Binding>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub axes: BTreeMap<String, AxisBinding>,
}

impl InputOverrides {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.axes.is_empty()
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        ron::from_str(&text).map_err(|e| format!("invalid bindings `{}`: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, text).map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }
}

/// The file a player's bindings are kept in, under the game's save directory: player 0's is
/// `bindings.ron`, player 1's `bindings.1.ron`.
pub fn override_file_name(player: u32) -> String {
    if player == 0 {
        "bindings.ron".to_owned()
    } else {
        format!("bindings.{player}.ron")
    }
}

/// The key an override is filed under.
pub fn override_key(context: Option<&str>, name: &str) -> String {
    match context {
        Some(context) => format!("{context}/{name}"),
        None => name.to_owned(),
    }
}

/// What a trigger remembers between frames.
#[derive(Debug, Clone, Default, PartialEq)]
struct TriggerState {
    was_down: bool,
    held: f32,
    /// A hold has fired and the binding is still down.
    holding: bool,
    /// Seconds since the last press, for a double tap.
    since_press: Option<f32>,
    /// A combo's next step, and how long since the one before.
    step: usize,
    since_step: f32,
    /// Down and pressed, as of the last update.
    down: bool,
    pressed: bool,
}

/// The contexts' state in a running game: which are active and what each trigger remembers.
/// Not saved with the map.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContextRuntime {
    /// Active contexts, in the order they were pushed.
    active: Vec<String>,
    started: bool,
    triggers: BTreeMap<(String, String), TriggerState>,
    /// The player's changed bindings.
    pub(crate) overrides: InputOverrides,
    /// Changed since they were last saved.
    dirty: bool,
}

/// Where an action or axis is answered from.
enum Source<'a> {
    Context(&'a str, &'a ContextDesc),
    Map,
    Blocked,
}

impl InputMap {
    fn start_contexts(&mut self) {
        if self.runtime.started {
            return;
        }
        self.runtime.started = true;
        let mut start: Vec<(&String, &ContextDesc)> =
            self.contexts.iter().filter(|(_, c)| c.active).collect();
        start.sort_by_key(|(_, c)| c.priority);
        self.runtime.active = start.into_iter().map(|(n, _)| n.clone()).collect();
    }

    /// Makes a context active (again, if it was: it moves to the top of its priority).
    /// Whether the map declares it.
    pub fn push_context(&mut self, name: &str) -> bool {
        self.start_contexts();
        if !self.contexts.contains_key(name) {
            return false;
        }
        self.runtime.active.retain(|n| n != name);
        self.runtime.active.push(name.to_owned());
        true
    }

    /// Makes a context inactive. Whether it was active.
    pub fn pop_context(&mut self, name: &str) -> bool {
        self.start_contexts();
        let before = self.runtime.active.len();
        self.runtime.active.retain(|n| n != name);
        self.runtime.triggers.retain(|(c, _), _| c != name);
        before != self.runtime.active.len()
    }

    /// The active contexts, highest priority first.
    pub fn active_contexts(&self) -> Vec<&str> {
        let mut active: Vec<(usize, &String)> = if self.runtime.started {
            self.runtime.active.iter().enumerate().collect()
        } else {
            let mut start: Vec<(&String, &ContextDesc)> =
                self.contexts.iter().filter(|(_, c)| c.active).collect();
            start.sort_by_key(|(_, c)| c.priority);
            start.into_iter().map(|(n, _)| n).enumerate().collect()
        };
        active.sort_by(|(ia, a), (ib, b)| {
            let pa = self.contexts.get(*a).map_or(0, |c| c.priority);
            let pb = self.contexts.get(*b).map_or(0, |c| c.priority);
            pb.cmp(&pa).then(ib.cmp(ia))
        });
        active.into_iter().map(|(_, n)| n.as_str()).collect()
    }

    /// The active context, if any, that answers (`wants` says which declare the name).
    fn source(&self, wants: impl Fn(&ContextDesc) -> bool) -> Source<'_> {
        for context in self.active_contexts() {
            let Some((key, desc)) = self.contexts.get_key_value(context) else {
                continue;
            };
            if wants(desc) {
                return Source::Context(key, desc);
            }
            if desc.blocks_lower {
                return Source::Blocked;
            }
        }
        Source::Map
    }

    /// An action's bindings, with the player's overrides.
    pub fn action_bindings(&self, context: Option<&str>, name: &str) -> Vec<Binding> {
        if let Some(bindings) = self
            .runtime
            .overrides
            .actions
            .get(&override_key(context, name))
        {
            return bindings.clone();
        }
        match context {
            Some(context) => self
                .contexts
                .get(context)
                .and_then(|c| c.actions.get(name))
                .map(|a| a.bindings.clone())
                .unwrap_or_default(),
            None => self.actions.get(name).cloned().unwrap_or_default(),
        }
    }

    /// An axis's bindings, with the player's overrides.
    pub fn axis_binding(&self, context: Option<&str>, name: &str) -> Option<AxisBinding> {
        if let Some(binding) = self
            .runtime
            .overrides
            .axes
            .get(&override_key(context, name))
        {
            return Some(binding.clone());
        }
        match context {
            Some(context) => self
                .contexts
                .get(context)?
                .axes
                .get(name)
                .map(|a| a.binding.clone()),
            None => self.axes.get(name).cloned(),
        }
    }

    /// Rebinds an action (`context` `None` for the map's own). It holds until reset, and is
    /// what [`InputMap::overrides`] saves.
    pub fn rebind_action(&mut self, context: Option<&str>, name: &str, bindings: Vec<Binding>) {
        self.runtime
            .overrides
            .actions
            .insert(override_key(context, name), bindings);
        self.runtime.dirty = true;
    }

    pub fn rebind_axis(&mut self, context: Option<&str>, name: &str, binding: AxisBinding) {
        self.runtime
            .overrides
            .axes
            .insert(override_key(context, name), binding);
        self.runtime.dirty = true;
    }

    /// Puts an action or axis back to the map's bindings. Whether it had been changed.
    pub fn reset_binding(&mut self, context: Option<&str>, name: &str) -> bool {
        let key = override_key(context, name);
        let action = self.runtime.overrides.actions.remove(&key).is_some();
        let changed = self.runtime.overrides.axes.remove(&key).is_some() || action;
        self.runtime.dirty |= changed;
        changed
    }

    /// Whether the player's bindings changed since this was last asked, for the engine to
    /// save them.
    pub fn take_bindings_changed(&mut self) -> bool {
        std::mem::take(&mut self.runtime.dirty)
    }

    /// The player's changed bindings.
    pub fn overrides(&self) -> &InputOverrides {
        &self.runtime.overrides
    }

    /// Replaces the player's changed bindings (from their file, or a replay's).
    pub fn set_overrides(&mut self, overrides: InputOverrides) {
        self.runtime.overrides = overrides;
    }

    /// Moves the contexts' triggers on by a frame of `seconds`. Once a frame, before gameplay
    /// reads input.
    pub fn update_contexts(&mut self, input: &Input, seconds: f32) {
        self.start_contexts();
        if self.contexts.is_empty() {
            return;
        }
        let active: Vec<String> = self.runtime.active.clone();
        // Everything but combos first: a combo's steps are other actions.
        for pass in 0..2 {
            for context in &active {
                let Some(desc) = self.contexts.get(context) else {
                    continue;
                };
                for (name, action) in &desc.actions {
                    let combo = matches!(action.trigger, Trigger::Combo { .. });
                    if combo != (pass == 1) || action.trigger == Trigger::Down {
                        continue;
                    }
                    let bindings = self.action_bindings(Some(context), name);
                    let (platform_down, platform_pressed) = input.platform_action(name);
                    let raw_down = platform_down || bindings.iter().any(|b| b.down(input));
                    let raw_pressed = platform_pressed || bindings.iter().any(|b| b.pressed(input));
                    let chord_down = match &action.trigger {
                        Trigger::Chord { with } => self.action_down(input, with),
                        _ => false,
                    };
                    let steps_pressed: Vec<bool> = match &action.trigger {
                        Trigger::Combo { steps, .. } => steps
                            .iter()
                            .map(|s| self.action_pressed(input, s))
                            .collect(),
                        _ => Vec::new(),
                    };
                    let key = (context.clone(), name.clone());
                    let state = self.runtime.triggers.entry(key).or_default();
                    step_trigger(
                        state,
                        &action.trigger,
                        raw_down,
                        raw_pressed,
                        chord_down,
                        &steps_pressed,
                        seconds,
                    );
                }
            }
        }
    }

    /// A context action's state: (down, pressed).
    fn context_action(
        &self,
        context: &str,
        name: &str,
        action: &ContextAction,
        input: &Input,
    ) -> (bool, bool) {
        if action.trigger == Trigger::Down {
            let bindings = self.action_bindings(Some(context), name);
            let (down, pressed) = input.platform_action(name);
            return (
                down || bindings.iter().any(|b| b.down(input)),
                pressed || bindings.iter().any(|b| b.pressed(input)),
            );
        }
        self.runtime
            .triggers
            .get(&(context.to_owned(), name.to_owned()))
            .map_or((false, false), |s| (s.down, s.pressed))
    }

    /// The action, as the contexts and the map answer for it: (down, pressed).
    pub(crate) fn resolve_action(&self, input: &Input, name: &str) -> (bool, bool) {
        match self.source(|c| c.actions.contains_key(name)) {
            Source::Context(context, desc) => {
                self.context_action(context, name, &desc.actions[name], input)
            }
            Source::Blocked => (false, false),
            Source::Map => {
                let bindings = self.action_bindings(None, name);
                let (down, pressed) = input.platform_action(name);
                (
                    down || bindings.iter().any(|b| b.down(input)),
                    pressed || bindings.iter().any(|b| b.pressed(input)),
                )
            }
        }
    }

    /// The axis, as the contexts and the map answer for it.
    pub(crate) fn resolve_axis(&self, input: &Input, name: &str) -> f32 {
        // A platform's analog action of the axis's name adds to it (its x), as a stick does.
        let platform = input.platform_analog(name).map_or(0.0, |[x, _]| x);
        let value = self.resolve_axis_bindings(input, name);
        if platform == 0.0 {
            value
        } else {
            (value + platform).clamp(-1.0, 1.0)
        }
    }

    fn resolve_axis_bindings(&self, input: &Input, name: &str) -> f32 {
        match self.source(|c| c.axes.contains_key(name)) {
            Source::Context(context, desc) => {
                let Some(binding) = self.axis_binding(Some(context), name) else {
                    return 0.0;
                };
                let mut value = binding.value(input);
                for modifier in &desc.axes[name].modifiers {
                    value = modifier.apply_scalar(value);
                }
                value
            }
            Source::Blocked => 0.0,
            Source::Map => self
                .axis_binding(None, name)
                .map_or(0.0, |b| b.value(input)),
        }
    }

    /// A context's two-axis input, after its modifiers. Zero when no active context declares
    /// it.
    pub fn vector(&self, input: &Input, name: &str) -> Vec2 {
        let Source::Context(context, desc) = self.source(|c| c.vectors.contains_key(name)) else {
            return Vec2::ZERO;
        };
        let vector = &desc.vectors[name];
        let x = self
            .runtime
            .overrides
            .axes
            .get(&override_key(Some(context), &format!("{name}.x")))
            .unwrap_or(&vector.x)
            .value(input);
        let y = self
            .runtime
            .overrides
            .axes
            .get(&override_key(Some(context), &format!("{name}.y")))
            .unwrap_or(&vector.y)
            .value(input);
        let mut v = Vec2::new(x, y);
        // A platform's analog action of the vector's name adds to it.
        if let Some([px, py]) = input.platform_analog(name) {
            v += Vec2::new(px, py);
        }
        for modifier in &vector.modifiers {
            v = modifier.apply(v);
        }
        v
    }

    /// Checks the contexts: chords and combos name actions there are.
    pub fn validate_contexts(&self) -> Result<(), String> {
        let known = |name: &str| {
            self.actions.contains_key(name)
                || self.contexts.values().any(|c| c.actions.contains_key(name))
        };
        for (context, desc) in &self.contexts {
            for (name, action) in &desc.actions {
                let named: Vec<&String> = match &action.trigger {
                    Trigger::Chord { with } => vec![with],
                    Trigger::Combo { steps, .. } => steps.iter().collect(),
                    _ => Vec::new(),
                };
                for other in named {
                    if other == name || !known(other) {
                        return Err(format!(
                            "context `{context}`, action `{name}`: its trigger names `{other}`, \
                             which is not another action"
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// One frame of a trigger.
fn step_trigger(
    state: &mut TriggerState,
    trigger: &Trigger,
    raw_down: bool,
    raw_pressed: bool,
    chord_down: bool,
    steps_pressed: &[bool],
    seconds: f32,
) {
    let released = state.was_down && !raw_down;
    state.pressed = false;
    match trigger {
        Trigger::Down => {
            state.down = raw_down;
            state.pressed = raw_pressed;
        }
        Trigger::Hold { seconds: needed } => {
            if raw_down {
                state.held = if state.was_down {
                    state.held + seconds
                } else {
                    0.0
                };
                // The frame it goes down counts as no time held; a hold of one frame's length
                // fires on the next frame, as a timer started then would.
                if !state.holding && state.held + 1e-4 >= *needed {
                    state.holding = true;
                    state.pressed = true;
                }
            } else {
                state.held = 0.0;
                state.holding = false;
            }
            state.down = state.holding;
        }
        Trigger::Tap { max_seconds } => {
            if raw_down {
                state.held = if state.was_down {
                    state.held + seconds
                } else {
                    0.0
                };
            } else if released {
                state.pressed = state.held + seconds <= *max_seconds + 1e-4;
                state.held = 0.0;
            }
            state.down = state.pressed;
        }
        Trigger::DoubleTap { within } => {
            if let Some(since) = &mut state.since_press {
                *since += seconds;
            }
            if raw_pressed {
                match state.since_press {
                    Some(since) if since <= *within + 1e-4 => {
                        state.pressed = true;
                        state.since_press = None;
                    }
                    _ => state.since_press = Some(0.0),
                }
            }
            state.down = state.pressed;
        }
        Trigger::Chord { .. } => {
            state.down = raw_down && chord_down;
            state.pressed = raw_pressed && chord_down;
        }
        Trigger::Combo { within, .. } => {
            state.since_step += seconds;
            if state.step > 0 && state.since_step > *within + 1e-4 {
                state.step = 0;
            }
            if let Some(&next) = steps_pressed.get(state.step) {
                if next {
                    state.step += 1;
                    state.since_step = 0.0;
                    if state.step == steps_pressed.len() {
                        state.pressed = true;
                        state.step = 0;
                    }
                } else if state.step > 0 && steps_pressed.first() == Some(&true) {
                    // A wrong step that is the first starts the combo again.
                    state.step = 1;
                    state.since_step = 0.0;
                }
            }
            state.down = state.pressed;
        }
    }
    state.was_down = raw_down;
}

impl AxisBinding {
    /// The axis's value from its bindings: `-1`, `0` or `1` from the side held, plus its analog
    /// pad axes, clamped.
    pub(crate) fn value(&self, input: &Input) -> f32 {
        let side = |bindings: &[Binding]| {
            if bindings.iter().any(|b| b.down(input)) {
                1.0
            } else {
                0.0
            }
        };
        let digital = side(&self.positive) - side(&self.negative);
        if self.analog.is_empty() {
            return digital;
        }
        let analog: f32 = input.active_pad_state().map_or(0.0, |pad| {
            self.analog.iter().map(|a| pad.axis(a.axis) * a.scale).sum()
        });
        // The on-screen controls' sticks move it as a pad's do.
        let touch: f32 = self
            .analog
            .iter()
            .map(|a| input.touch_pad().axis(a.axis) * a.scale)
            .sum();
        let analog = analog + touch;
        (digital + analog).clamp(-1.0, 1.0)
    }
}

/// A key, mouse button or pad button pressed this frame, for a rebinding screen's "press the
/// new key": keys first, then mouse buttons, then pad buttons, and of two pressed on one frame
/// the first in the input's stable order, so a replay picks the same.
pub fn first_pressed_binding(input: &Input) -> Option<Binding> {
    if let Some(key) = input.pressed_keys().into_iter().next() {
        return Some(Binding::Key(key));
    }
    if let Some(button) = input.pressed_buttons().into_iter().next() {
        return Some(Binding::Mouse(button));
    }
    PadButton::ALL
        .into_iter()
        .find(|b| input.pad_pressed(*b))
        .map(Binding::PadButton)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::KeyCode;
    use crate::actions::{InputRecording, KeyEvent};

    const FRAME: f32 = 1.0 / 60.0;

    fn map() -> InputMap {
        ron::from_str(
            r#"(
                actions: { "Jump": [Key(Space)], "Use": [Key(KeyE)] },
                axes: { "Throttle": (negative: [Key(KeyS)], positive: [Key(KeyW)]) },
                contexts: {
                    "OnFoot": (
                        active: true,
                        actions: {
                            "Interact": (bindings: [Key(KeyF)], trigger: Hold(seconds: 0.5)),
                            "Dodge": (bindings: [Key(KeyQ)], trigger: DoubleTap(within: 0.3)),
                            "Kick": (bindings: [Key(KeyR)], trigger: Tap(max_seconds: 0.2)),
                            "Shift": (bindings: [Key(ShiftLeft)]),
                            "Drop": (bindings: [Key(KeyG)], trigger: Chord(with: "Shift")),
                            "Special": (trigger: Combo(steps: ["Jump", "Use"], within: 0.5)),
                        },
                        vectors: {
                            "Move": (
                                x: (negative: [Key(KeyA)], positive: [Key(KeyD)]),
                                y: (negative: [Key(KeyS)], positive: [Key(KeyW)]),
                                modifiers: [Swizzle, InvertX, Scale(0.5)],
                            ),
                        },
                    ),
                    "Menu": (priority: 100, blocks_lower: true, actions: { "Back": (bindings: [Key(Escape)]) }),
                    "Vehicle": (priority: 10, axes: { "Throttle": (binding: (positive: [Key(KeyW)]), modifiers: [Scale(0.5)]) }),
                },
            )"#,
        )
        .unwrap()
    }

    /// Runs a recording through the map, a frame at a time; on which frames `action` was
    /// pressed.
    fn fired(
        map: &mut InputMap,
        recording: &InputRecording,
        frames: u64,
        action: &str,
    ) -> Vec<u64> {
        let mut input = Input::default();
        let mut fired = Vec::new();
        for frame in 0..frames {
            recording.apply(frame, &mut input);
            map.update_contexts(&input, FRAME);
            if map.action_pressed(&input, action) {
                fired.push(frame);
            }
            input.end_frame();
        }
        fired
    }

    fn keys(events: &[(u64, KeyCode, bool)]) -> InputRecording {
        InputRecording {
            events: events
                .iter()
                .map(|&(frame, key, down)| KeyEvent { frame, key, down })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_hold_trigger_fires_at_its_duration_in_a_replay() {
        let mut map = map();
        let recording = keys(&[(10, KeyCode::KeyF, true), (100, KeyCode::KeyF, false)]);
        // Held from frame 10, half a second (30 frames) later.
        assert_eq!(fired(&mut map, &recording, 120, "Interact"), [40]);
        // Let go too soon, never.
        let short = keys(&[(10, KeyCode::KeyF, true), (30, KeyCode::KeyF, false)]);
        assert!(fired(&mut map, &short, 60, "Interact").is_empty());
    }

    #[test]
    fn taps_double_taps_chords_and_combos() {
        let mut map = map();
        let taps = keys(&[
            (5, KeyCode::KeyR, true),
            (8, KeyCode::KeyR, false),
            (20, KeyCode::KeyR, true),
            (50, KeyCode::KeyR, false),
        ]);
        assert_eq!(
            fired(&mut map, &taps, 60, "Kick"),
            [8],
            "the long press is not a tap"
        );
        let double = keys(&[
            (5, KeyCode::KeyQ, true),
            (7, KeyCode::KeyQ, false),
            (15, KeyCode::KeyQ, true),
            (17, KeyCode::KeyQ, false),
            (60, KeyCode::KeyQ, true),
        ]);
        assert_eq!(fired(&mut map, &double, 70, "Dodge"), [15]);
        let chord = keys(&[
            (5, KeyCode::KeyG, true),
            (6, KeyCode::KeyG, false),
            (10, KeyCode::ShiftLeft, true),
            (12, KeyCode::KeyG, true),
        ]);
        assert_eq!(fired(&mut map, &chord, 20, "Drop"), [12]);
        let combo = keys(&[
            (5, KeyCode::Space, true),
            (6, KeyCode::Space, false),
            (20, KeyCode::KeyE, true),
            (21, KeyCode::KeyE, false),
            (40, KeyCode::Space, true),
            (41, KeyCode::Space, false),
            (90, KeyCode::KeyE, true),
        ]);
        assert_eq!(
            fired(&mut map, &combo, 100, "Special"),
            [20],
            "the second is too slow"
        );
    }

    #[test]
    fn contexts_stack_by_priority_and_modifiers_shape_axes() {
        let mut map = map();
        let mut input = Input::default();
        input.set_key(KeyCode::KeyW, true);
        input.set_key(KeyCode::KeyD, true);
        assert_eq!(map.axis(&input, "Throttle"), 1.0, "the map's own");
        assert!(map.push_context("Vehicle"));
        assert_eq!(map.axis(&input, "Throttle"), 0.5, "the vehicle's, scaled");
        // W and D, swizzled to (1, 1) then x flipped and halved.
        assert_eq!(map.vector(&input, "Move"), Vec2::new(-0.5, 0.5));
        input.set_key(KeyCode::Space, true);
        assert!(map.action_down(&input, "Jump"));
        assert!(map.push_context("Menu"));
        assert!(
            !map.action_down(&input, "Jump"),
            "the menu blocks what is beneath"
        );
        assert_eq!(map.axis(&input, "Throttle"), 0.0);
        assert_eq!(map.active_contexts(), ["Menu", "Vehicle", "OnFoot"]);
        assert!(map.pop_context("Menu"));
        assert!(map.action_down(&input, "Jump"));
        let dead = AxisModifier::DeadZone {
            lower: 0.2,
            upper: 1.0,
        };
        assert_eq!(dead.apply(Vec2::new(0.1, 0.1)), Vec2::ZERO);
        assert!((dead.apply(Vec2::new(0.6, 0.0)).x - 0.5).abs() < 1e-6);
        map.validate_contexts().unwrap();
    }

    #[test]
    fn a_rebinding_survives_a_restart_and_replays_with_the_recording() {
        let mut map = map();
        map.rebind_action(None, "Jump", vec![Binding::Key(KeyCode::KeyJ)]);
        map.rebind_action(
            Some("OnFoot"),
            "Interact",
            vec![Binding::Key(KeyCode::KeyT)],
        );
        let dir = std::env::temp_dir().join(format!("ackee-bindings-{}", std::process::id()));
        let path = dir.join(override_file_name(0));
        map.overrides().save(&path).unwrap();
        // A restart: a fresh map, the player's file.
        let mut again = self::map();
        again.set_overrides(InputOverrides::load(&path).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
        let mut input = Input::default();
        input.set_key(KeyCode::KeyJ, true);
        assert!(again.action_down(&input, "Jump"));
        input.set_key(KeyCode::KeyJ, false);
        input.set_key(KeyCode::Space, true);
        assert!(
            !again.action_down(&input, "Jump"),
            "the old key no longer jumps"
        );
        // The recording carries the bindings it was made with.
        let mut recording = keys(&[(10, KeyCode::KeyT, true), (100, KeyCode::KeyT, false)]);
        recording.bindings = Some(again.overrides().clone());
        let text = ron::to_string(&recording).unwrap();
        let back: InputRecording = ron::from_str(&text).unwrap();
        assert_eq!(back, recording);
        let mut fresh = self::map();
        fresh.set_overrides(back.bindings.clone().unwrap());
        assert_eq!(fired(&mut fresh, &back, 60, "Interact"), [40]);
        assert!(fresh.reset_binding(None, "Jump"));
        assert_eq!(override_file_name(1), "bindings.1.ron");
    }
}

//! Gamepads: the standard layout, deadzones, which pad is the player's, what the player last
//! touched, and rumble requests.
//!
//! Every pad is read through one layout, named by position rather than by label: the face
//! buttons are [`PadButton::South`], `East`, `West` and `North` (A, B, X and Y on an Xbox pad;
//! cross, circle, square and triangle on a PlayStation one; B, A, Y and X on a Nintendo one).
//! A game that shows prompts asks [`Input::pad_family`] which labels to draw.
//!
//! The pad state here is what the backend (`gilrs`, see `backend.rs`) or a replay or a test put
//! there. Nothing in this file talks to a device, so everything a pad does can be recorded,
//! replayed and injected like a key.

use ackee_core::math::Vec2;
use serde::{Deserialize, Serialize};

use crate::Input;

/// How many pads are tracked at once. A ninth pad is ignored until one of the eight goes.
pub const MAX_PADS: usize = 8;

/// A pad button in the standard layout, named by where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PadButton {
    /// The bottom face button: A on Xbox, cross on PlayStation, B on Nintendo.
    South,
    /// The right face button: B on Xbox, circle on PlayStation, A on Nintendo.
    East,
    /// The left face button: X on Xbox, square on PlayStation, Y on Nintendo.
    West,
    /// The top face button: Y on Xbox, triangle on PlayStation, X on Nintendo.
    North,
    /// LB, L1, L.
    LeftBumper,
    /// RB, R1, R.
    RightBumper,
    /// LT, L2, ZL, pressed past the trigger threshold ([`PadSettings::trigger_press`]).
    LeftTrigger,
    /// RT, R2, ZR, pressed past the trigger threshold.
    RightTrigger,
    /// View or Back, Share or Create, minus.
    Select,
    /// Menu or Start, Options, plus.
    Start,
    /// Clicking the left stick.
    LeftStick,
    /// Clicking the right stick.
    RightStick,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

impl PadButton {
    /// Every button, in the order of their ABI codes (`ACKEE_PAD_BUTTON_*`).
    pub const ALL: [Self; 16] = [
        Self::South,
        Self::East,
        Self::West,
        Self::North,
        Self::LeftBumper,
        Self::RightBumper,
        Self::LeftTrigger,
        Self::RightTrigger,
        Self::Select,
        Self::Start,
        Self::LeftStick,
        Self::RightStick,
        Self::DPadUp,
        Self::DPadDown,
        Self::DPadLeft,
        Self::DPadRight,
    ];

    /// The button's ABI code (`ACKEE_PAD_BUTTON_*`), which is also its bit in a pad's state.
    pub fn index(self) -> u32 {
        self as u32
    }

    /// The button with an ABI code, if there is one.
    pub fn from_index(index: u32) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    fn bit(self) -> u32 {
        1 << self.index()
    }

    /// The trigger's analog axis, for the two buttons that are a trigger past a threshold.
    pub fn trigger_axis(self) -> Option<PadAxis> {
        match self {
            Self::LeftTrigger => Some(PadAxis::LeftTrigger),
            Self::RightTrigger => Some(PadAxis::RightTrigger),
            _ => None,
        }
    }
}

/// An analog pad axis. Sticks run from -1 to 1 with **up and right positive**; triggers from
/// 0 (released) to 1 (fully pressed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PadAxis {
    LeftStickX,
    LeftStickY,
    RightStickX,
    RightStickY,
    LeftTrigger,
    RightTrigger,
}

impl PadAxis {
    /// Every axis, in the order of their ABI codes (`ACKEE_PAD_AXIS_*`).
    pub const ALL: [Self; 6] = [
        Self::LeftStickX,
        Self::LeftStickY,
        Self::RightStickX,
        Self::RightStickY,
        Self::LeftTrigger,
        Self::RightTrigger,
    ];

    /// The axis's ABI code (`ACKEE_PAD_AXIS_*`).
    pub fn index(self) -> u32 {
        self as u32
    }

    pub fn from_index(index: u32) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    /// The stick the axis belongs to, or `None` for a trigger.
    pub fn stick(self) -> Option<PadStick> {
        match self {
            Self::LeftStickX | Self::LeftStickY => Some(PadStick::Left),
            Self::RightStickX | Self::RightStickY => Some(PadStick::Right),
            Self::LeftTrigger | Self::RightTrigger => None,
        }
    }
}

/// One of the two sticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PadStick {
    Left,
    Right,
}

impl PadStick {
    /// The stick's `(x, y)` axes.
    pub fn axes(self) -> (PadAxis, PadAxis) {
        match self {
            Self::Left => (PadAxis::LeftStickX, PadAxis::LeftStickY),
            Self::Right => (PadAxis::RightStickX, PadAxis::RightStickY),
        }
    }
}

/// Which way along an axis a binding reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AxisDirection {
    /// Up, right, or a trigger being pressed.
    #[default]
    Positive,
    /// Down or left.
    Negative,
}

/// Whose labels a pad's buttons carry, for button prompts. Worked out from the device's USB
/// vendor and its name; a pad nobody recognises is [`PadFamily::Generic`] and is best shown
/// with Xbox-style labels, which is what most PC pads copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PadFamily {
    #[default]
    Generic,
    Xbox,
    PlayStation,
    Nintendo,
    /// A Steam Controller, or the Steam Deck's own controls, through Steam Input (Phase 60b).
    Steam,
}

impl PadFamily {
    /// The family's ABI code (`ACKEE_PAD_FAMILY_*`); 0 is "no pad".
    pub fn code(self) -> u32 {
        match self {
            Self::Generic => 1,
            Self::Xbox => 2,
            Self::PlayStation => 3,
            Self::Nintendo => 4,
            Self::Steam => 5,
        }
    }

    /// Recognises a pad from its USB vendor id and the name its driver gives it.
    ///
    /// Steam Input's virtual pads (vendor Valve) are Xbox pads: with Steam Input on, Steam
    /// hands a game every controller it has, PlayStation, Switch and Steam Deck included, as
    /// an Xbox 360 pad, and draws its own overlay prompts to match.
    pub fn recognise(name: &str, vendor: Option<u16>) -> Self {
        match vendor {
            Some(0x045E) | Some(0x28DE) => return Self::Xbox,
            Some(0x054C) => return Self::PlayStation,
            Some(0x057E) => return Self::Nintendo,
            _ => {}
        }
        let name = name.to_ascii_lowercase();
        let any = |words: &[&str]| words.iter().any(|w| name.contains(w));
        if any(&["xbox", "xinput", "x-box", "microsoft", "steam virtual"]) {
            Self::Xbox
        } else if any(&[
            "playstation",
            "dualsense",
            "dualshock",
            "ps3",
            "ps4",
            "ps5",
            "sony",
        ]) || name.trim() == "wireless controller"
        {
            // "Wireless Controller" is what a DualShock 4 and a DualSense call themselves.
            Self::PlayStation
        } else if any(&["nintendo", "switch", "joy-con", "joycon", "pro controller"]) {
            Self::Nintendo
        } else {
            Self::Generic
        }
    }
}

/// What the player last touched: a game switches its button prompts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum InputDevice {
    #[default]
    KeyboardMouse,
    Gamepad,
    /// A touchscreen (Phase 100A14): fingers, gestures and on-screen controls.
    Touch,
}

/// How raw pad values become the ones gameplay reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadSettings {
    /// A stick closer to its centre than this reads zero. The deadzone is **radial** — on the
    /// stick's distance from centre, not on each axis — so aiming diagonally is as smooth as
    /// aiming straight, and the value past it is rescaled to start from zero.
    pub stick_deadzone: f32,
    /// A stick this far out reads full deflection, which a worn stick may never quite reach.
    pub stick_outer: f32,
    /// A trigger pressed less than this reads zero (a resting trigger is rarely exactly zero).
    pub trigger_deadzone: f32,
    /// A trigger pressed this far is down as a button ([`PadButton::LeftTrigger`]). It lets go
    /// five hundredths lower, so a finger resting at the threshold does not chatter.
    pub trigger_press: f32,
}

impl Default for PadSettings {
    fn default() -> Self {
        Self {
            stick_deadzone: 0.15,
            stick_outer: 0.95,
            trigger_deadzone: 0.05,
            trigger_press: 0.3,
        }
    }
}

/// How far below the press threshold a trigger lets go.
const TRIGGER_HYSTERESIS: f32 = 0.05;
/// A stick past this, or a trigger past its threshold, makes its pad the player's.
const STICK_USE: f32 = 0.5;
/// Mouse motion in a frame, in device counts, that makes the keyboard and mouse the device
/// the player last touched: enough that a desk being bumped does not.
const MOUSE_USE: f32 = 4.0;

/// A radial deadzone: `v` with its length mapped from `[inner, outer]` to `[0, 1]`.
pub fn radial_deadzone(v: Vec2, inner: f32, outer: f32) -> Vec2 {
    let length = v.length();
    if !length.is_finite() || length <= inner {
        return Vec2::ZERO;
    }
    let span = (outer - inner).max(1e-6);
    let scaled = ((length - inner) / span).min(1.0);
    v * (scaled / length)
}

/// A trigger's value past its deadzone, rescaled to `[0, 1]`.
pub fn trigger_deadzone(raw: f32, deadzone: f32) -> f32 {
    if !raw.is_finite() || raw <= deadzone {
        return 0.0;
    }
    ((raw - deadzone) / (1.0 - deadzone).max(1e-6)).min(1.0)
}

/// A rumble a game asked for: the two motors from 0 to 1 for a while.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rumble {
    /// The low-frequency (left, heavy) motor.
    pub strong: f32,
    /// The high-frequency (right, light) motor.
    pub weak: f32,
    pub seconds: f32,
}

/// One pad's state this frame.
#[derive(Debug, Clone, Default)]
pub struct PadState {
    connected: bool,
    family: PadFamily,
    rumble: bool,
    down: u32,
    pressed: u32,
    released: u32,
    /// What the device reports, before the deadzones.
    raw: [f32; 6],
    /// What gameplay reads: the deadzones applied.
    values: [f32; 6],
    /// `values` at the end of the last frame, so a stick pushed past a threshold is "pressed"
    /// on the frame it crosses it.
    previous: [f32; 6],
    /// Which pad this is, as the backend knows it across a disconnect (Phase 60a): a hash of
    /// gilrs's or Steam Input's id. `None` from a replay or a test that did not say.
    identity: Option<u64>,
    /// What else the pad has (Phase 60c): [`PadCapabilities`].
    capabilities: PadCapabilities,
    /// Its motion sensors this frame, where it has them.
    motion: Option<PadMotion>,
}

/// What a pad can do beyond buttons, sticks and rumble (Phase 60c). The backend says; a pad
/// it knows nothing about has none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PadCapabilities {
    /// A gyroscope and an accelerometer: [`PadState::motion`].
    pub motion: bool,
    /// Triggers that push back (DualSense): [`Input::set_trigger_effect`].
    pub adaptive_triggers: bool,
    /// Voice-coil haptics (DualSense, Switch Pro, Steam Deck): [`Input::haptic_pulse`].
    pub hd_haptics: bool,
}

impl PadCapabilities {
    /// As the ABI's `ACKEE_PAD_CAP_*` bits.
    pub fn bits(self) -> u32 {
        u32::from(self.motion)
            | u32::from(self.adaptive_triggers) << 1
            | u32::from(self.hd_haptics) << 2
    }

    pub fn from_bits(bits: u32) -> Self {
        Self {
            motion: bits & 1 != 0,
            adaptive_triggers: bits & 2 != 0,
            hd_haptics: bits & 4 != 0,
        }
    }
}

/// A pad's motion sensors (Phase 60c), in the pad's frame: x right, y up, z towards the player.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct PadMotion {
    /// Turn rates in radians a second, about each axis.
    pub gyro: [f32; 3],
    /// Acceleration in metres a second squared, gravity included.
    pub accel: [f32; 3],
}

/// How an adaptive trigger pushes back (Phase 60c). Positions and strengths run 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub enum TriggerEffect {
    /// No effect: the trigger moves freely.
    #[default]
    Off,
    /// Resists from `start` on with `strength`.
    Feedback { start: f32, strength: f32 },
    /// A weapon's trigger: resists between `start` and `end`, then gives.
    Weapon { start: f32, end: f32, strength: f32 },
    /// Buzzes from `start` on, `frequency` times a second.
    Vibration {
        start: f32,
        strength: f32,
        frequency: f32,
    },
}

/// A short haptic pulse (Phase 60c): `strength` 0 to 1 for `seconds`, on the left or right
/// actuator.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HapticPulse {
    pub right: bool,
    pub strength: f32,
    pub seconds: f32,
}

impl PadState {
    pub fn connected(&self) -> bool {
        self.connected
    }

    pub fn family(&self) -> PadFamily {
        self.family
    }

    /// Whether the device can rumble, as far as its driver says.
    /// Which pad this is across a disconnect, where the backend knows.
    pub fn identity(&self) -> Option<u64> {
        self.identity
    }

    /// What the pad has beyond buttons, sticks and rumble.
    pub fn capabilities(&self) -> PadCapabilities {
        self.capabilities
    }

    /// The pad's motion sensors this frame; `None` for a pad without them.
    pub fn motion(&self) -> Option<PadMotion> {
        self.motion.filter(|_| self.capabilities.motion)
    }

    pub fn can_rumble(&self) -> bool {
        self.rumble
    }

    pub fn button_down(&self, button: PadButton) -> bool {
        self.down & button.bit() != 0
    }

    pub fn button_pressed(&self, button: PadButton) -> bool {
        self.pressed & button.bit() != 0
    }

    pub fn button_released(&self, button: PadButton) -> bool {
        self.released & button.bit() != 0
    }

    /// An axis with the deadzones applied: sticks in `[-1, 1]` (up and right positive),
    /// triggers in `[0, 1]`.
    pub fn axis(&self, axis: PadAxis) -> f32 {
        self.values[axis.index() as usize]
    }

    /// The axis as it was at the end of the last frame.
    pub fn previous_axis(&self, axis: PadAxis) -> f32 {
        self.previous[axis.index() as usize]
    }

    /// The axis as the device reports it, before any deadzone.
    pub fn raw_axis(&self, axis: PadAxis) -> f32 {
        self.raw[axis.index() as usize]
    }

    /// A stick's direction and deflection, with the radial deadzone applied and no curve:
    /// length 0 at rest, 1 at full deflection, up and right positive.
    pub fn stick(&self, stick: PadStick) -> Vec2 {
        let (x, y) = stick.axes();
        Vec2::new(self.axis(x), self.axis(y))
    }

    /// The buttons held, as a bit set in `ACKEE_PAD_BUTTON_*` order.
    pub fn buttons_down(&self) -> u32 {
        self.down
    }

    pub fn buttons_pressed(&self) -> u32 {
        self.pressed
    }

    pub fn buttons_released(&self) -> u32 {
        self.released
    }

    fn set_button(&mut self, button: PadButton, down: bool) {
        let bit = button.bit();
        if down {
            if self.down & bit == 0 {
                self.down |= bit;
                self.pressed |= bit;
            }
        } else if self.down & bit != 0 {
            self.down &= !bit;
            self.released |= bit;
        }
    }

    fn recompute(&mut self, settings: &PadSettings) {
        for stick in [PadStick::Left, PadStick::Right] {
            let (x, y) = stick.axes();
            let (xi, yi) = (x.index() as usize, y.index() as usize);
            let v = radial_deadzone(
                Vec2::new(self.raw[xi], self.raw[yi]),
                settings.stick_deadzone,
                settings.stick_outer,
            );
            self.values[xi] = v.x;
            self.values[yi] = v.y;
        }
        for (axis, button) in [
            (PadAxis::LeftTrigger, PadButton::LeftTrigger),
            (PadAxis::RightTrigger, PadButton::RightTrigger),
        ] {
            let i = axis.index() as usize;
            let value = trigger_deadzone(self.raw[i], settings.trigger_deadzone);
            self.values[i] = value;
            let held = self.button_down(button);
            if !held && value >= settings.trigger_press {
                self.set_button(button, true);
            } else if held && value < settings.trigger_press - TRIGGER_HYSTERESIS {
                self.set_button(button, false);
            }
        }
    }

    fn in_use(&self, settings: &PadSettings) -> bool {
        self.pressed != 0
            || self.stick(PadStick::Left).length() > STICK_USE
            || self.stick(PadStick::Right).length() > STICK_USE
            || self.axis(PadAxis::LeftTrigger) >= settings.trigger_press
            || self.axis(PadAxis::RightTrigger) >= settings.trigger_press
    }
}

/// Pad state kept in [`Input`].
#[derive(Debug, Clone, Default)]
pub(crate) struct Pads {
    pub(crate) slots: [PadState; MAX_PADS],
    /// The pad that was used last: the player's pad.
    pub(crate) active: Option<usize>,
    pub(crate) last_device: InputDevice,
    pub(crate) settings: PadSettings,
    /// The last rumble asked of each pad, until the backend takes it.
    pub(crate) rumble: [Option<Rumble>; MAX_PADS],
    /// Trigger effects asked of each pad, left and right, until the backend takes them.
    pub(crate) triggers: [[Option<TriggerEffect>; 2]; MAX_PADS],
    /// Haptic pulses asked of each pad this frame, until the backend takes them.
    pub(crate) haptics: [Vec<HapticPulse>; MAX_PADS],
    /// For a pad a platform's controller layer reads (Steam Input, Phase 60b): the actions it
    /// answered, by the input map's names.
    pub(crate) platform: [Option<PlatformActions>; MAX_PADS],
    /// The game runs on a Steam Deck (Phase 60b), as Steam says.
    pub(crate) steam_deck: bool,
}

/// What a platform's controller layer said of one controller's actions this frame (Phase 60b).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlatformActions {
    /// Digital actions held.
    pub digital: std::collections::BTreeMap<String, bool>,
    /// Analog actions' positions.
    pub analog: std::collections::BTreeMap<String, [f32; 2]>,
    /// Glyph images for actions, as paths.
    pub glyphs: std::collections::BTreeMap<String, String>,
    /// `digital` as the last frame ended, for presses.
    previous: std::collections::BTreeMap<String, bool>,
}

impl PlatformActions {
    pub fn down(&self, action: &str) -> bool {
        self.digital.get(action).copied().unwrap_or(false)
    }

    pub fn pressed(&self, action: &str) -> bool {
        self.down(action) && !self.previous.get(action).copied().unwrap_or(false)
    }
}

impl Input {
    /// A pad's state by slot (0 to 7), connected or not.
    pub fn pad(&self, slot: usize) -> Option<&PadState> {
        self.pads.slots.get(slot)
    }

    /// The slot of the player's pad: the one used last (a button pressed, a stick pushed well
    /// over, a trigger pulled), or the first connected if none has been used yet.
    pub fn active_pad(&self) -> Option<usize> {
        self.pads.active.filter(|&s| self.pads.slots[s].connected)
    }

    /// The player's pad, if one is connected.
    pub fn active_pad_state(&self) -> Option<&PadState> {
        self.active_pad().map(|s| &self.pads.slots[s])
    }

    /// Resolves an ABI pad number: 0 is the player's pad, 1 to 8 are slots 0 to 7.
    pub fn resolve_pad(&self, pad: u32) -> Option<usize> {
        match pad {
            0 => self.active_pad(),
            n => {
                let slot = n as usize - 1;
                (slot < MAX_PADS && self.pads.slots[slot].connected).then_some(slot)
            }
        }
    }

    /// How many pads are connected.
    pub fn pad_count(&self) -> usize {
        self.pads.slots.iter().filter(|p| p.connected).count()
    }

    /// Is a button of the player's pad held?
    pub fn pad_down(&self, button: PadButton) -> bool {
        self.active_pad_state()
            .is_some_and(|p| p.button_down(button))
    }

    /// Was a button of the player's pad pressed this frame?
    pub fn pad_pressed(&self, button: PadButton) -> bool {
        self.active_pad_state()
            .is_some_and(|p| p.button_pressed(button))
    }

    /// Was a button of the player's pad released this frame?
    pub fn pad_released(&self, button: PadButton) -> bool {
        self.active_pad_state()
            .is_some_and(|p| p.button_released(button))
    }

    /// An axis of the player's pad, with the deadzones applied (0 without a pad).
    pub fn pad_axis(&self, axis: PadAxis) -> f32 {
        self.active_pad_state().map_or(0.0, |p| p.axis(axis))
    }

    /// A stick of the player's pad, with the radial deadzone and no curve (zero without a
    /// pad). The right stick is what a game turns its camera with, through its own curve.
    pub fn pad_stick(&self, stick: PadStick) -> Vec2 {
        self.active_pad_state()
            .map_or(Vec2::ZERO, |p| p.stick(stick))
    }

    /// The family of the player's pad, for prompts; `None` without a pad.
    pub fn pad_family(&self) -> Option<PadFamily> {
        self.active_pad_state().map(PadState::family)
    }

    /// What the player last touched: the keyboard or mouse, or a pad.
    pub fn last_device(&self) -> InputDevice {
        self.pads.last_device
    }

    pub fn pad_settings(&self) -> PadSettings {
        self.pads.settings
    }

    /// Changes the deadzones; every pad's values are worked out again at once.
    pub fn set_pad_settings(&mut self, settings: PadSettings) {
        self.pads.settings = settings;
        for pad in &mut self.pads.slots {
            pad.recompute(&settings);
        }
    }

    /// A pad arrived in a slot (the backend, a replay or a test). A pad arriving when none is
    /// the player's becomes the player's.
    pub fn connect_pad(&mut self, slot: usize, family: PadFamily, rumble: bool) {
        self.connect_pad_identified(slot, family, rumble, None);
    }

    /// A pad arrived in a slot, and the backend knows which pad it is (Phase 60a): a local
    /// player whose pad this was gets it back, whichever slot it lands in.
    pub fn connect_pad_identified(
        &mut self,
        slot: usize,
        family: PadFamily,
        rumble: bool,
        identity: Option<u64>,
    ) {
        let Some(pad) = self.pads.slots.get_mut(slot) else {
            return;
        };
        if !pad.connected {
            *pad = PadState::default();
        }
        pad.connected = true;
        pad.family = family;
        pad.rumble = rumble;
        pad.identity = identity;
        if self.active_pad().is_none() {
            self.pads.active = Some(slot);
        }
    }

    /// A pad went. Whatever it held is released this frame, and the player's pad becomes the
    /// first one left, if any.
    pub fn disconnect_pad(&mut self, slot: usize) {
        let Some(pad) = self.pads.slots.get_mut(slot) else {
            return;
        };
        if !pad.connected {
            return;
        }
        self.release_pad(slot);
        self.pads.slots[slot].connected = false;
        self.pads.slots[slot].motion = None;
        self.pads.rumble[slot] = None;
        self.pads.triggers[slot] = [None; 2];
        self.pads.haptics[slot].clear();
        self.pads.platform[slot] = None;
        if self.pads.active == Some(slot) {
            self.pads.active = self.pads.slots.iter().position(|p| p.connected);
        }
    }

    /// Releases every button of a pad and centres its axes, as if the player let go.
    pub(crate) fn release_pad(&mut self, slot: usize) {
        let settings = self.pads.settings;
        let pad = &mut self.pads.slots[slot];
        for button in PadButton::ALL {
            pad.set_button(button, false);
        }
        pad.raw = [0.0; 6];
        pad.recompute(&settings);
    }

    /// Releases every pad (the window lost focus).
    pub fn release_pads(&mut self) {
        for slot in 0..MAX_PADS {
            if self.pads.slots[slot].connected {
                self.release_pad(slot);
            }
        }
    }

    /// Presses or releases a pad button (the backend, a replay or a test). A trigger button
    /// moves the trigger's axis all the way, since that is what the button is read from.
    pub fn set_pad_button(&mut self, slot: usize, button: PadButton, down: bool) {
        if !self.pads.slots.get(slot).is_some_and(|p| p.connected) {
            return;
        }
        if let Some(axis) = button.trigger_axis() {
            self.set_pad_axis(slot, axis, if down { 1.0 } else { 0.0 });
            return;
        }
        self.pads.slots[slot].set_button(button, down);
        if down {
            self.pad_used(slot);
        }
    }

    /// Moves a pad axis to a raw value (the backend, a replay or a test): sticks in `[-1, 1]`,
    /// triggers in `[0, 1]`, clamped.
    pub fn set_pad_axis(&mut self, slot: usize, axis: PadAxis, value: f32) {
        let settings = self.pads.settings;
        let Some(pad) = self.pads.slots.get_mut(slot).filter(|p| p.connected) else {
            return;
        };
        let value = if !value.is_finite() {
            0.0
        } else if axis.stick().is_some() {
            value.clamp(-1.0, 1.0)
        } else {
            value.clamp(0.0, 1.0)
        };
        pad.raw[axis.index() as usize] = value;
        pad.recompute(&settings);
        if pad.in_use(&settings) {
            self.pad_used(slot);
        }
    }

    fn pad_used(&mut self, slot: usize) {
        self.pads.active = Some(slot);
        self.pads.last_device = InputDevice::Gamepad;
    }

    pub(crate) fn keyboard_mouse_used(&mut self) {
        self.pads.last_device = InputDevice::KeyboardMouse;
    }

    pub(crate) fn mouse_moved(&mut self) {
        if self.mouse_motion.length() >= MOUSE_USE {
            self.keyboard_mouse_used();
        }
    }

    /// Asks a pad to rumble: the heavy and light motors from 0 to 1 for `seconds`. It replaces
    /// whatever that pad was doing, so zero stops it. The backend plays it at the end of the
    /// frame; a pad that cannot rumble, and a run without a backend, ignore it.
    pub fn rumble(&mut self, slot: usize, strong: f32, weak: f32, seconds: f32) {
        if !self.pads.slots.get(slot).is_some_and(|p| p.connected) {
            return;
        }
        let clean = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        self.pads.rumble[slot] = Some(Rumble {
            strong: clean(strong),
            weak: clean(weak),
            seconds: if seconds.is_finite() {
                seconds.clamp(0.0, 10.0)
            } else {
                0.0
            },
        });
    }

    /// The rumble last asked of a pad and not yet played.
    pub fn pending_rumble(&self, slot: usize) -> Option<Rumble> {
        self.pads.rumble.get(slot).copied().flatten()
    }

    /// Takes the rumble last asked of a pad, to play it.
    pub fn take_rumble(&mut self, slot: usize) -> Option<Rumble> {
        self.pads.rumble.get_mut(slot).and_then(Option::take)
    }

    /// Whether the game runs on a Steam Deck, as Steam says.
    pub fn steam_deck(&self) -> bool {
        self.pads.steam_deck
    }

    pub fn set_steam_deck(&mut self, on_deck: bool) {
        self.pads.steam_deck = on_deck;
    }

    /// Makes the pad in `slot` the player's pad, as pressing a button on it would: for a pad a
    /// platform reads, whose presses are actions rather than buttons.
    pub fn use_pad(&mut self, slot: usize) {
        if self.pads.slots.get(slot).is_some_and(|p| p.connected) {
            self.pads.active = Some(slot);
            self.pads.last_device = InputDevice::Gamepad;
        }
    }

    /// What a pad has beyond buttons, sticks and rumble (the backend, a replay or a test).
    pub fn set_pad_capabilities(&mut self, slot: usize, capabilities: PadCapabilities) {
        if let Some(pad) = self.pads.slots.get_mut(slot) {
            pad.capabilities = capabilities;
        }
    }

    /// A pad's motion sensors this frame (the backend, a replay or a test).
    pub fn set_pad_motion(&mut self, slot: usize, motion: Option<PadMotion>) {
        if let Some(pad) = self.pads.slots.get_mut(slot) {
            pad.motion = motion;
        }
    }

    /// Asks a pad's left (`right` false) or right trigger to push back. False, and nothing
    /// asked, for a pad without adaptive triggers: absent hardware changes nothing.
    pub fn set_trigger_effect(&mut self, slot: usize, right: bool, effect: TriggerEffect) -> bool {
        if !self
            .pads
            .slots
            .get(slot)
            .is_some_and(|p| p.connected && p.capabilities.adaptive_triggers)
        {
            return false;
        }
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let effect = match effect {
            TriggerEffect::Off => TriggerEffect::Off,
            TriggerEffect::Feedback { start, strength } => TriggerEffect::Feedback {
                start: unit(start),
                strength: unit(strength),
            },
            TriggerEffect::Weapon {
                start,
                end,
                strength,
            } => TriggerEffect::Weapon {
                start: unit(start),
                end: unit(end).max(unit(start)),
                strength: unit(strength),
            },
            TriggerEffect::Vibration {
                start,
                strength,
                frequency,
            } => TriggerEffect::Vibration {
                start: unit(start),
                strength: unit(strength),
                frequency: if frequency.is_finite() {
                    frequency.clamp(0.0, 255.0)
                } else {
                    0.0
                },
            },
        };
        self.pads.triggers[slot][usize::from(right)] = Some(effect);
        true
    }

    /// Takes the trigger effects asked of a pad, left and right, to play them.
    pub fn take_trigger_effects(&mut self, slot: usize) -> [Option<TriggerEffect>; 2] {
        self.pads
            .triggers
            .get_mut(slot)
            .map_or([None; 2], std::mem::take)
    }

    /// Asks a pad for a short haptic pulse. False, and nothing asked, for a pad without HD
    /// haptics.
    pub fn haptic_pulse(&mut self, slot: usize, pulse: HapticPulse) -> bool {
        if !self
            .pads
            .slots
            .get(slot)
            .is_some_and(|p| p.connected && p.capabilities.hd_haptics)
        {
            return false;
        }
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        self.pads.haptics[slot].push(HapticPulse {
            right: pulse.right,
            strength: unit(pulse.strength),
            seconds: if pulse.seconds.is_finite() {
                pulse.seconds.clamp(0.0, 2.0)
            } else {
                0.0
            },
        });
        true
    }

    /// Takes the haptic pulses asked of a pad, to play them.
    pub fn take_haptics(&mut self, slot: usize) -> Vec<HapticPulse> {
        self.pads
            .haptics
            .get_mut(slot)
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// What a platform's controller layer said of the pad in `slot` this frame (Steam Input):
    /// its digital actions held and its analog actions' positions, by the input map's names.
    /// Actions it does not mention are up.
    #[doc(hidden)]
    pub fn platform_actions_mut(&mut self, slot: usize) -> Option<&mut PlatformActions> {
        self.pads
            .platform
            .get_mut(slot)
            .map(|entry| entry.get_or_insert_with(Default::default))
    }

    pub fn set_platform_actions(
        &mut self,
        slot: usize,
        digital: std::collections::BTreeMap<String, bool>,
        analog: std::collections::BTreeMap<String, [f32; 2]>,
    ) {
        let Some(entry) = self.pads.platform.get_mut(slot) else {
            return;
        };
        let actions = entry.get_or_insert_with(Default::default);
        actions.digital = digital;
        actions.analog = analog;
    }

    /// A glyph image the platform draws for an action on the pad in `slot`.
    pub fn set_platform_glyph(&mut self, slot: usize, action: &str, path: &str) {
        if let Some(Some(actions)) = self.pads.platform.get_mut(slot) {
            actions.glyphs.insert(action.to_owned(), path.to_owned());
        }
    }

    /// The platform's actions for the pad in `slot`, if a platform reads it.
    pub fn platform_actions(&self, slot: usize) -> Option<&PlatformActions> {
        self.pads.platform.get(slot)?.as_ref()
    }

    /// Whether Steam Input reads the pad in `slot` (Phase 60b): it is connected and its
    /// presses reach the game as the input map's actions, by Steam's bindings, rather than as
    /// buttons. True from the frame the pad connects, before anything on it is pressed. Steam
    /// Input is the only platform controller layer there is, so this is whether a platform
    /// reads the pad.
    pub fn pad_steam_input(&self, slot: usize) -> bool {
        self.pad(slot).is_some_and(PadState::connected) && self.platform_actions(slot).is_some()
    }

    /// The player's pad's platform actions, if a platform reads it.
    pub fn active_platform_actions(&self) -> Option<&PlatformActions> {
        self.platform_actions(self.active_pad()?)
    }

    /// A platform action on the player's pad: (down, pressed).
    pub fn platform_action(&self, action: &str) -> (bool, bool) {
        self.active_platform_actions()
            .map_or((false, false), |a| (a.down(action), a.pressed(action)))
    }

    /// A platform analog action on the player's pad.
    pub fn platform_analog(&self, action: &str) -> Option<[f32; 2]> {
        self.active_platform_actions()?.analog.get(action).copied()
    }

    pub(crate) fn end_pad_frame(&mut self) {
        for pad in &mut self.pads.slots {
            pad.pressed = 0;
            pad.released = 0;
            pad.previous = pad.values;
        }
        for actions in self.pads.platform.iter_mut().flatten() {
            actions.previous = actions.digital.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn the_stick_deadzone_is_radial_and_rescaled() {
        let (inner, outer) = (0.15, 0.95);
        assert_eq!(
            radial_deadzone(Vec2::new(0.1, 0.1), inner, outer),
            Vec2::ZERO
        );
        // Just past the deadzone reads close to zero, not 0.15.
        let v = radial_deadzone(Vec2::new(0.16, 0.0), inner, outer);
        assert!(v.x > 0.0 && v.x < 0.02, "{v:?}");
        // Full deflection reads one even when the stick stops short of it.
        let v = radial_deadzone(Vec2::new(0.0, -0.96), inner, outer);
        assert!(close(v.y, -1.0), "{v:?}");
        // A diagonal keeps its direction: an axis-wise deadzone would snap it to the axes.
        let v = radial_deadzone(Vec2::new(0.5, 0.12), inner, outer);
        assert!(close(v.y / v.x, 0.12 / 0.5), "{v:?}");
        assert_eq!(
            radial_deadzone(Vec2::new(f32::NAN, 0.0), inner, outer),
            Vec2::ZERO
        );
    }

    #[test]
    fn triggers_have_a_deadzone_and_a_threshold_with_hysteresis() {
        assert_eq!(trigger_deadzone(0.04, 0.05), 0.0);
        assert!(close(trigger_deadzone(1.0, 0.05), 1.0));
        let mut input = Input::default();
        input.connect_pad(0, PadFamily::Xbox, true);
        let pad = |input: &Input| input.pad(0).unwrap().clone();
        input.set_pad_axis(0, PadAxis::RightTrigger, 0.2);
        assert!(!pad(&input).button_down(PadButton::RightTrigger));
        input.set_pad_axis(0, PadAxis::RightTrigger, 0.4);
        assert!(pad(&input).button_pressed(PadButton::RightTrigger));
        input.end_frame();
        // Slightly under the threshold is still held; well under lets go.
        input.set_pad_axis(0, PadAxis::RightTrigger, 0.31);
        assert!(pad(&input).button_down(PadButton::RightTrigger));
        input.set_pad_axis(0, PadAxis::RightTrigger, 0.1);
        assert!(pad(&input).button_released(PadButton::RightTrigger));
        assert!(!pad(&input).button_down(PadButton::RightTrigger));
    }

    #[test]
    fn the_player_pad_is_the_one_used_last() {
        let mut input = Input::default();
        assert_eq!(input.active_pad(), None);
        assert_eq!(input.last_device(), InputDevice::KeyboardMouse);
        input.connect_pad(2, PadFamily::PlayStation, false);
        input.connect_pad(5, PadFamily::Xbox, true);
        assert_eq!(
            input.active_pad(),
            Some(2),
            "the first to arrive until one is used"
        );
        assert_eq!(input.resolve_pad(0), Some(2));
        assert_eq!(input.resolve_pad(6), Some(5));
        assert_eq!(input.resolve_pad(1), None, "slot 0 is empty");
        assert_eq!(input.resolve_pad(99), None);
        input.set_pad_button(5, PadButton::South, true);
        assert_eq!(input.active_pad(), Some(5));
        assert_eq!(input.pad_family(), Some(PadFamily::Xbox));
        assert_eq!(input.last_device(), InputDevice::Gamepad);
        assert!(input.pad_pressed(PadButton::South));
        // A little stick drift on the other pad does not take over.
        input.set_pad_axis(2, PadAxis::LeftStickX, 0.3);
        assert_eq!(input.active_pad(), Some(5));
        input.set_pad_axis(2, PadAxis::LeftStickX, 0.9);
        assert_eq!(input.active_pad(), Some(2));
        // Keys make the keyboard the last device, and leave the player's pad as it was.
        input.set_key(crate::KeyCode::KeyW, true);
        assert_eq!(input.last_device(), InputDevice::KeyboardMouse);
        assert_eq!(input.active_pad(), Some(2));
        // Unplugging the player's pad releases what it held and hands over.
        input.set_pad_button(2, PadButton::North, true);
        input.end_frame();
        input.disconnect_pad(2);
        assert!(input.pad(2).unwrap().button_released(PadButton::North));
        assert_eq!(input.active_pad(), Some(5));
        assert_eq!(input.pad_count(), 1);
    }

    #[test]
    fn a_pad_steam_input_reads_is_known_before_anything_is_pressed() {
        let mut input = Input::default();
        // A pad the engine reads itself (gilrs) in slot 0, a Steam Input one in slot 7.
        input.connect_pad(0, PadFamily::PlayStation, true);
        input.connect_pad_identified(7, PadFamily::Xbox, true, Some(42));
        input.set_platform_actions(7, Default::default(), Default::default());
        assert!(!input.pad_steam_input(0));
        assert!(input.pad_steam_input(7), "nothing pressed yet");
        assert!(!input.pad_steam_input(3), "no pad there");
        assert!(!input.pad_steam_input(99));
        // Gone, it is no longer Steam's; a pad the engine reads that lands in the slot isn't.
        input.disconnect_pad(7);
        assert!(!input.pad_steam_input(7));
        input.connect_pad(7, PadFamily::Xbox, true);
        assert!(!input.pad_steam_input(7));
    }

    #[test]
    fn a_tap_inside_one_frame_is_still_a_press() {
        let mut input = Input::default();
        input.connect_pad(0, PadFamily::Generic, false);
        input.set_pad_button(0, PadButton::East, true);
        input.set_pad_button(0, PadButton::East, false);
        assert!(input.pad_pressed(PadButton::East) && input.pad_released(PadButton::East));
        assert!(!input.pad_down(PadButton::East));
        input.end_frame();
        assert!(!input.pad_pressed(PadButton::East));
    }

    #[test]
    fn rumble_waits_for_the_backend_and_needs_a_pad() {
        let mut input = Input::default();
        input.rumble(0, 1.0, 1.0, 0.2);
        assert_eq!(input.pending_rumble(0), None, "no pad, no rumble");
        input.connect_pad(0, PadFamily::Xbox, true);
        input.rumble(0, 2.0, 0.5, 0.2);
        input.end_frame();
        let rumble = input.take_rumble(0).unwrap();
        assert_eq!((rumble.strong, rumble.weak), (1.0, 0.5));
        assert_eq!(input.take_rumble(0), None);
    }

    #[test]
    fn families_are_recognised() {
        use PadFamily::*;
        assert_eq!(PadFamily::recognise("Xbox Wireless Controller", None), Xbox);
        assert_eq!(PadFamily::recognise("Controller", Some(0x045E)), Xbox);
        assert_eq!(
            PadFamily::recognise("Wireless Controller", None),
            PlayStation
        );
        assert_eq!(
            PadFamily::recognise("DualSense Wireless Controller", None),
            PlayStation
        );
        assert_eq!(PadFamily::recognise("Pro Controller", None), Nintendo);
        assert_eq!(PadFamily::recognise("Anything", Some(0x057E)), Nintendo);
        assert_eq!(
            PadFamily::recognise("Steam Virtual Gamepad", Some(0x28DE)),
            Xbox
        );
        assert_eq!(PadFamily::recognise("8BitDo Ultimate", None), Generic);
    }
}

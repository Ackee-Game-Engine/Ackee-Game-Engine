//! Named input actions and axes, and input recordings for deterministic replays.
//!
//! Bindings name keys, mouse buttons, pad buttons and pad axes. Pad bindings read the
//! player's pad ([`Input::active_pad`]): the one used last.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_core::math::Vec2;
use serde::{Deserialize, Serialize};

use crate::gamepad::{AxisDirection, InputDevice, PadAxis, PadButton, PadFamily, PadStick};
use crate::{Input, KeyCode, MouseButton};

/// The height gameplay's UI units are measured against (`ackee_scene::ui::UI_HEIGHT`, which
/// this crate is below and cannot name). A recorded cursor is kept in the same units.
pub(crate) const UI_HEIGHT: f32 = 720.0;

/// A physical input an action can be bound to.
///
/// ```ron
/// "Fire": [Mouse(Left), PadAxis(axis: RightTrigger)],
/// "Jump": [Key(Space), PadButton(South)],
/// "Lean": [PadAxis(axis: LeftStickX, direction: Negative, threshold: 0.7)],
/// "Dodge": [Key(ShiftLeft), Gesture(SwipeLeft)],
/// ```
///
/// A pad binding also reads the game's on-screen controls ([`Input::touch_pad`]), so a map
/// written for a pad plays by touch.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Binding {
    Key(KeyCode),
    Mouse(MouseButton),
    /// The mouse wheel turned one way this frame: pressed on every frame it turns, never
    /// held. Weapon cycling is `[MouseWheel(Up)]` and `[MouseWheel(Down)]`.
    MouseWheel(WheelDirection),
    /// A button of the player's pad.
    PadButton(PadButton),
    /// An axis of the player's pad pushed past `threshold` one way: a trigger, or a stick
    /// direction. The axis is read with its deadzone applied, and the binding is pressed on
    /// the frame it crosses the threshold.
    PadAxis {
        axis: PadAxis,
        #[serde(default)]
        direction: AxisDirection,
        #[serde(default = "default_threshold")]
        threshold: f32,
    },
    /// A touch gesture (Phase 100A14), pressed on the frame it is recognized and never held.
    Gesture(crate::touch::GestureKind),
}

/// Which way the mouse wheel turned. Up is the wheel turned away from the player; left and
/// right are a tilting wheel's or a touchpad's sideways scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WheelDirection {
    Up,
    Down,
    Left,
    Right,
}

impl WheelDirection {
    /// Did the wheel turn this way this frame?
    fn turned(self, input: &Input) -> bool {
        let wheel = input.scroll_delta();
        match self {
            Self::Up => wheel.y > 0.0,
            Self::Down => wheel.y < 0.0,
            Self::Left => wheel.x < 0.0,
            Self::Right => wheel.x > 0.0,
        }
    }
}

fn default_threshold() -> f32 {
    0.5
}

fn default_scale() -> f32 {
    1.0
}

impl Binding {
    pub(crate) fn down(self, input: &Input) -> bool {
        match self {
            Self::Key(key) => input.key_down(key),
            Self::Mouse(button) => input.mouse_down(button),
            // A wheel is never held: it is down on the frames it turns.
            Self::MouseWheel(direction) => direction.turned(input),
            Self::PadButton(button) => {
                input.pad_down(button) || input.touch_pad().button_down(button)
            }
            Self::PadAxis {
                axis,
                direction,
                threshold,
            } => {
                input
                    .active_pad_state()
                    .is_some_and(|p| along(p.axis(axis), direction) >= threshold)
                    || along(input.touch_pad().axis(axis), direction) >= threshold
            }
            Self::Gesture(kind) => input.touches().gestured(kind),
        }
    }

    pub(crate) fn pressed(self, input: &Input) -> bool {
        match self {
            Self::Key(key) => input.key_pressed(key),
            Self::Mouse(button) => input.mouse_pressed(button),
            Self::MouseWheel(direction) => direction.turned(input),
            Self::PadButton(button) => {
                input.pad_pressed(button) || input.touch_pad().button_pressed(button)
            }
            Self::PadAxis {
                axis,
                direction,
                threshold,
            } => {
                let touch = input.touch_pad();
                input.active_pad_state().is_some_and(|p| {
                    along(p.axis(axis), direction) >= threshold
                        && along(p.previous_axis(axis), direction) < threshold
                }) || (along(touch.axis(axis), direction) >= threshold
                    && along(touch.previous_axis(axis), direction) < threshold)
            }
            Self::Gesture(kind) => input.touches().gestured(kind),
        }
    }

    /// The device the binding belongs to.
    pub fn device(self) -> InputDevice {
        match self {
            Self::Key(_) | Self::Mouse(_) | Self::MouseWheel(_) => InputDevice::KeyboardMouse,
            Self::PadButton(_) | Self::PadAxis { .. } => InputDevice::Gamepad,
            Self::Gesture(_) => InputDevice::Touch,
        }
    }

    /// A stable name for the binding, for button prompts: a key's code (`Space`, `KeyW`),
    /// `Mouse` and the button (`MouseLeft`), or `Pad` and the button or the direction of an
    /// axis (`PadSouth`, `PadRightTrigger`, `PadLeftStickUp`). A game maps these to its
    /// glyphs, per pad family.
    pub fn name(self) -> String {
        match self {
            Self::Key(key) => format!("{key:?}"),
            Self::Mouse(button) => format!("Mouse{button:?}"),
            Self::MouseWheel(direction) => format!("MouseWheel{direction:?}"),
            Self::PadButton(button) => format!("Pad{button:?}"),
            Self::Gesture(kind) => format!("Touch{kind:?}"),
            Self::PadAxis {
                axis, direction, ..
            } => {
                let positive = direction == AxisDirection::Positive;
                let (stick, way) = match axis {
                    PadAxis::LeftTrigger | PadAxis::RightTrigger => {
                        return format!("Pad{axis:?}");
                    }
                    PadAxis::LeftStickX => ("Left", if positive { "Right" } else { "Left" }),
                    PadAxis::LeftStickY => ("Left", if positive { "Up" } else { "Down" }),
                    PadAxis::RightStickX => ("Right", if positive { "Right" } else { "Left" }),
                    PadAxis::RightStickY => ("Right", if positive { "Up" } else { "Down" }),
                };
                format!("Pad{stick}Stick{way}")
            }
        }
    }
}

/// A value read along a direction: positive as it is, negative flipped.
fn along(value: f32, direction: AxisDirection) -> f32 {
    match direction {
        AxisDirection::Positive => value,
        AxisDirection::Negative => -value,
    }
}

/// An analog pad axis that drives an [`AxisBinding`], scaled (-1 inverts it).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnalogBinding {
    pub axis: PadAxis,
    #[serde(default = "default_scale")]
    pub scale: f32,
}

/// An axis in `[-1, 1]` driven by two sets of bindings, and by analog pad axes.
///
/// The keys and buttons give -1, 0 or 1 as before; each analog axis adds its value (with its
/// deadzone, times its scale) and the sum is clamped, so a keyboard and a stick both move the
/// player and neither moves them faster than full speed.
///
/// ```ron
/// "MoveForward": (negative: [Key(KeyS)], positive: [Key(KeyW)], analog: [(axis: LeftStickY)]),
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AxisBinding {
    pub negative: Vec<Binding>,
    pub positive: Vec<Binding>,
    /// Left out of a file, the axis has no analog input: maps from before there were pads
    /// load, and are written, as they were.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub analog: Vec<AnalogBinding>,
}

/// The actions and axes a client sends to the server every tick in networked play (the
/// map's "network = true" marking), by name. Everything else stays local.
///
/// ```ron
/// networked: (actions: ["Jump", "Fire"], axes: ["MoveForward", "MoveRight"]),
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkedInputs {
    pub actions: Vec<String>,
    pub axes: Vec<String>,
}

impl NetworkedInputs {
    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.axes.is_empty()
    }
}

/// Maps action and axis names to bindings, so gameplay code asks for "Jump" rather than
/// the space bar. Loaded from RON, e.g. `samples/demo_assets/input.ron`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputMap {
    pub actions: BTreeMap<String, Vec<Binding>>,
    pub axes: BTreeMap<String, AxisBinding>,
    /// What travels to the server in networked play.
    #[serde(skip_serializing_if = "NetworkedInputs::is_empty")]
    pub networked: NetworkedInputs,
    /// Input contexts (Phase 54d), by name: see [`crate::contexts`]. Left out of a file, there
    /// are none and the map reads as it always has.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub contexts: BTreeMap<String, crate::contexts::ContextDesc>,
    /// The on-screen controls a touch device plays the game with (Phase 100A15): sticks and
    /// buttons standing for a pad's, which the pad bindings above read. Left out, there are
    /// none.
    #[serde(skip_serializing_if = "crate::onscreen::TouchLayout::is_empty")]
    pub touch_controls: crate::onscreen::TouchLayout,
    /// Which contexts are active, what their triggers remember and the player's rebindings.
    #[serde(skip)]
    pub(crate) runtime: crate::contexts::ContextRuntime,
}

impl InputMap {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let map: Self = ron::from_str(&text)
            .map_err(|e| format!("invalid input map `{}`: {e}", path.display()))?;
        map.validate_contexts()
            .map_err(|e| format!("invalid input map `{}`: {e}", path.display()))?;
        Ok(map)
    }

    /// Is any binding of the action held? With contexts, as the active context that declares
    /// it says (its trigger's idea of held).
    pub fn action_down(&self, input: &Input, action: &str) -> bool {
        self.resolve_action(input, action).0
    }

    /// Was any binding of the action pressed this frame? With contexts, did its trigger fire.
    pub fn action_pressed(&self, input: &Input, action: &str) -> bool {
        self.resolve_action(input, action).1
    }

    /// The axis's value in `[-1, 1]`: `-1`, `0` or `1` from the side whose keys or buttons are
    /// held (both cancel out), plus its analog pad axes, clamped.
    pub fn axis(&self, input: &Input, axis: &str) -> f32 {
        self.resolve_axis(input, axis)
    }

    /// The names ([`Binding::name`]) of what an action is bound to on one device, in the
    /// map's order, for button prompts. For an axis: its positive bindings, then its negative
    /// ones, then its analog axes as their stick (`PadLeftStick`) or trigger.
    pub fn binding_names(&self, name: &str, device: InputDevice) -> Vec<String> {
        let of_device = |bindings: &[Binding]| -> Vec<String> {
            bindings
                .iter()
                .filter(|b| b.device() == device)
                .map(|b| b.name())
                .collect()
        };
        if self.actions.contains_key(name) {
            return of_device(&self.action_bindings(None, name));
        }
        let Some(axis) = self.axis_binding(None, name) else {
            return Vec::new();
        };
        let mut names = of_device(&axis.positive);
        names.extend(of_device(&axis.negative));
        if device == InputDevice::Gamepad {
            for analog in &axis.analog {
                let name = match analog.axis.stick() {
                    Some(PadStick::Left) => "PadLeftStick".to_owned(),
                    Some(PadStick::Right) => "PadRightStick".to_owned(),
                    None => format!("Pad{:?}", analog.axis),
                };
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names
    }
}

/// A key press or release at a given frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyEvent {
    pub frame: u64,
    pub key: KeyCode,
    pub down: bool,
}

/// Something the mouse did.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MouseInput {
    /// The cursor came to be here, in UI units: 720 tall whatever the window is, (0, 0) at the
    /// top left, which is what gameplay's `mouse_position` reads. Pixels would tie a recording
    /// to the window it was made in; these play back in any window of the same shape.
    Move {
        x: f32,
        y: f32,
    },
    /// The cursor left the window.
    Leave,
    /// The mouse itself moved this far, in the device's own counts: what `mouse_delta` reads,
    /// and what turns a first-person view while the cursor is captured and going nowhere.
    Motion {
        dx: f32,
        dy: f32,
    },
    Button {
        button: MouseButton,
        down: bool,
    },
    /// The wheel turned this far this frame, in lines: `dy` positive up, `dx` positive right.
    Wheel {
        dx: f32,
        dy: f32,
    },
}

/// Something the mouse did at a given frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MouseEvent {
    pub frame: u64,
    pub input: MouseInput,
}

/// Something a pad did.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PadInput {
    /// A pad arrived in the slot.
    Connected {
        #[serde(default)]
        family: PadFamily,
        /// It can rumble.
        #[serde(default)]
        rumble: bool,
        /// Which pad it is across a disconnect (Phase 60a), where the backend knew.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<u64>,
    },
    /// What the pad has beyond buttons and sticks (Phase 60c), as `PadCapabilities::bits`.
    Capabilities { bits: u32 },
    /// Its motion sensors' readings (Phase 60c).
    Motion { gyro: [f32; 3], accel: [f32; 3] },
    /// The pad in the slot went.
    Disconnected,
    /// A button went down or up. The triggers are recorded as their axes, not as buttons.
    Button { button: PadButton, down: bool },
    /// An axis came to this raw value (before the deadzones, which are applied as it plays).
    Axis { axis: PadAxis, value: f32 },
}

/// Something a pad did at a given frame, in a slot (0 to 7).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PadEvent {
    pub frame: u64,
    pub pad: u8,
    pub input: PadInput,
}

/// Text the player typed in a frame (format 3): what `input_text` reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEvent {
    pub frame: u64,
    pub text: String,
}

/// What the IME was composing from a frame on (format 6, Phase 70d): what `Input::composition`
/// reads, `None` once it committed or stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompositionEvent {
    pub frame: u64,
    pub composition: Option<crate::Composition>,
}

/// A finger's event at a frame (format 8, Phase 100A14). The position is in UI units, as the
/// cursor's is, so a replay lands on the same place in a window of another size.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TouchEvent {
    pub frame: u64,
    pub id: u64,
    pub phase: crate::touch::TouchPhase,
    pub x: f32,
    pub y: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure: Option<f32>,
}

/// What a platform's controller layer said of an action on a pad at a frame (format 5, Phase
/// 60b): Steam Input's actions, recorded so a replay presses what it pressed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformEvent {
    pub frame: u64,
    pub pad: u8,
    pub action: String,
    pub value: PlatformValue,
}

/// What the wall clock said from a frame on (format 7, ADR 0153): what `clock_now` answered
/// while the recording was made, each time the answer changed, so a replay answers the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockEvent {
    pub frame: u64,
    /// Seconds since 1970-01-01 00:00:00 UTC.
    pub unix_seconds: i64,
    /// Local time less UTC, in seconds.
    pub utc_offset_seconds: i32,
}

/// A platform action's new state.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PlatformValue {
    Digital(bool),
    Analog([f32; 2]),
}

/// The newest recording format; 2 added pads, 3 typed text, 4 the player's bindings, 5 a
/// platform's actions, 6 the IME's composition, 7 the wall clock a game read and 8 touches. A file names
/// its version only from 2 on,
/// and only when it has what that version added in it (2 for pads, 3 for text, 4 for
/// bindings, and so on), so that a recording without any is written exactly as version 1 wrote
/// it, one with pads and no text exactly as version 2 did, and so on.
pub const INPUT_RECORDING_VERSION: u32 = 8;

/// What a recording file holds: the fields of [`InputRecording`] that are saved.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct RecordingFile {
    /// 0 when the file does not say, which is version 1.
    #[serde(skip_serializing_if = "is_zero")]
    version: u32,
    events: Vec<KeyEvent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    mouse: Vec<MouseEvent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pads: Vec<PadEvent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    text: Vec<TextEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bindings: Option<crate::contexts::InputOverrides>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    platform: Vec<PlatformEvent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    composition: Vec<CompositionEvent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    clock: Vec<ClockEvent>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    touches: Vec<TouchEvent>,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl From<InputRecording> for RecordingFile {
    fn from(recording: InputRecording) -> Self {
        Self {
            version: if !recording.touches.is_empty() {
                8
            } else if !recording.clock.is_empty() {
                7
            } else if !recording.composition.is_empty() {
                6
            } else if !recording.platform.is_empty() {
                5
            } else if recording.bindings.is_some() {
                4
            } else if !recording.text.is_empty() {
                3
            } else if !recording.pads.is_empty() {
                2
            } else {
                0
            },
            events: recording.events,
            mouse: recording.mouse,
            pads: recording.pads,
            text: recording.text,
            bindings: recording.bindings,
            platform: recording.platform,
            composition: recording.composition,
            clock: recording.clock,
            touches: recording.touches,
        }
    }
}

impl TryFrom<RecordingFile> for InputRecording {
    type Error = String;

    fn try_from(file: RecordingFile) -> Result<Self, String> {
        if file.version > INPUT_RECORDING_VERSION {
            return Err(format!(
                "the recording is format version {}; this engine reads up to \
                 {INPUT_RECORDING_VERSION}",
                file.version
            ));
        }
        Ok(Self {
            events: file.events,
            mouse: file.mouse,
            pads: file.pads,
            text: file.text,
            bindings: file.bindings,
            platform: file.platform,
            composition: file.composition,
            clock: file.clock,
            touches: file.touches,
            ..Default::default()
        })
    }
}

/// Keyboard, mouse and pad input over time, recorded from a session or written by hand for
/// tests.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(into = "RecordingFile", try_from = "RecordingFile")]
pub struct InputRecording {
    pub events: Vec<KeyEvent>,
    /// Left out of a file, there is no mouse in it: recordings from before there was one still
    /// load, and still say the same thing.
    pub mouse: Vec<MouseEvent>,
    /// Left out of a file, there are no pads in it (format version 1). A file with pads in it
    /// says `version: 2`.
    pub pads: Vec<PadEvent>,
    /// Text typed, by frame (format 3): left out of a file, nothing was typed. A file with text
    /// in it says `version: 3`.
    pub text: Vec<TextEvent>,
    /// The player's changed bindings when it was recorded (format 4), which a replay puts in
    /// force so that it presses what the player pressed.
    pub bindings: Option<crate::contexts::InputOverrides>,
    /// What a platform's controller layer said of actions (format 5): left out of a file, there
    /// was none.
    pub platform: Vec<PlatformEvent>,
    /// What the IME composed, each time it changed (format 6): left out of a file, there was
    /// no composing.
    pub composition: Vec<CompositionEvent>,
    /// What the wall clock said, each time it changed, from the first frame the game read it
    /// (format 7): left out of a file, the game never read the clock. A file with a clock in
    /// it says `version: 7`.
    pub clock: Vec<ClockEvent>,
    /// The fingers' events (format 8): left out of a file, nothing touched the screen. A file
    /// with touches in it says `version: 8`.
    pub touches: Vec<TouchEvent>,
    /// What was last recorded of the IME's composition. Like `last_cursor`, not part of what
    /// the recording says.
    #[doc(hidden)]
    pub last_composition: Option<crate::Composition>,
    /// Where the cursor was when it was last recorded, so that only its moves are. Public so
    /// that a recording can still be written as a literal with `..Default::default()`; it is
    /// not part of what a recording says, and is neither saved nor compared.
    #[doc(hidden)]
    pub last_cursor: Option<Vec2>,
    /// What was last recorded of each pad, so that only changes are. Like `last_cursor`, not
    /// part of what the recording says.
    #[doc(hidden)]
    pub last_pads: [Option<RecordedPad>; crate::MAX_PADS],
    /// What was last recorded of each pad's platform actions.
    #[doc(hidden)]
    pub last_platform: [Option<crate::gamepad::PlatformActions>; crate::MAX_PADS],
}

/// What a recording last said about a pad.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RecordedPad {
    family: PadFamily,
    identity: Option<u64>,
    capabilities: u32,
    motion: Option<crate::PadMotion>,
    axes: [f32; 6],
}

/// Two recordings are the same if they say the same thing happened: where one of them last
/// saw the cursor while it was being made is not part of what it says.
impl PartialEq for InputRecording {
    fn eq(&self, other: &Self) -> bool {
        self.events == other.events
            && self.mouse == other.mouse
            && self.pads == other.pads
            && self.text == other.text
            && self.bindings == other.bindings
            && self.platform == other.platform
            && self.composition == other.composition
            && self.clock == other.clock
            && self.touches == other.touches
    }
}

impl InputRecording {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let mut recording: Self = ron::from_str(&text)
            .map_err(|e| format!("invalid input recording `{}`: {e}", path.display()))?;
        recording.events.sort_by_key(|e| e.frame);
        // Stable, so that a press and a release written on the same frame stay in that order.
        recording.mouse.sort_by_key(|e| e.frame);
        recording.pads.sort_by_key(|e| e.frame);
        recording.text.sort_by_key(|e| e.frame);
        recording.platform.sort_by_key(|e| e.frame);
        recording.composition.sort_by_key(|e| e.frame);
        recording.clock.sort_by_key(|e| e.frame);
        recording.touches.sort_by_key(|e| e.frame);
        Ok(recording)
    }

    /// Records what the wall clock said on `frame`, if that is not what it last said: a clock
    /// is recorded each time it changes, which is once a second.
    pub fn record_clock(&mut self, frame: u64, unix_seconds: i64, utc_offset_seconds: i32) {
        let same = self.clock.last().is_some_and(|last| {
            (last.unix_seconds, last.utc_offset_seconds) == (unix_seconds, utc_offset_seconds)
        });
        if !same {
            self.clock.push(ClockEvent {
                frame,
                unix_seconds,
                utc_offset_seconds,
            });
        }
    }

    /// What the wall clock said on `frame` while the recording was made: the last change at
    /// or before it, or the first there is for a frame before any (the clock is recorded from
    /// the frame it was first read). `None` for a recording whose game never read the clock.
    pub fn clock_at(&self, frame: u64) -> Option<(i64, i32)> {
        let after = self.clock.partition_point(|event| event.frame <= frame);
        let event = self.clock.get(after.saturating_sub(1))?;
        Some((event.unix_seconds, event.utc_offset_seconds))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::new().depth_limit(2))
            .map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }

    /// Applies the events of `frame` to `input` (call at the start of the frame).
    pub fn apply(&self, frame: u64, input: &mut Input) {
        let start = self.events.partition_point(|e| e.frame < frame);
        for event in self.events[start..].iter().take_while(|e| e.frame == frame) {
            input.set_key(event.key, event.down);
        }
        let start = self.mouse.partition_point(|e| e.frame < frame);
        for event in self.mouse[start..].iter().take_while(|e| e.frame == frame) {
            match event.input {
                MouseInput::Move { x, y } => {
                    // Into the pixels of whatever window this is. A run without one has no
                    // size until somebody gives it one; UI units then are pixels.
                    let window = input.window_size().unwrap_or_else(|| {
                        let size = Vec2::new(UI_HEIGHT * 16.0 / 9.0, UI_HEIGHT);
                        input.set_window_size(size);
                        size
                    });
                    input.set_cursor_position(Some(Vec2::new(x, y) * (window.y / UI_HEIGHT)));
                }
                MouseInput::Leave => input.set_cursor_position(None),
                MouseInput::Motion { dx, dy } => input.add_mouse_motion(Vec2::new(dx, dy)),
                MouseInput::Button { button, down } => input.set_mouse_button(button, down),
                MouseInput::Wheel { dx, dy } => input.add_scroll(Vec2::new(dx, dy)),
            }
        }
        let start = self.pads.partition_point(|e| e.frame < frame);
        for event in self.pads[start..].iter().take_while(|e| e.frame == frame) {
            let slot = usize::from(event.pad);
            match event.input {
                PadInput::Connected {
                    family,
                    rumble,
                    identity,
                } => input.connect_pad_identified(slot, family, rumble, identity),
                PadInput::Capabilities { bits } => {
                    input.set_pad_capabilities(slot, crate::PadCapabilities::from_bits(bits));
                }
                PadInput::Motion { gyro, accel } => {
                    input.set_pad_motion(slot, Some(crate::PadMotion { gyro, accel }));
                }
                PadInput::Disconnected => input.disconnect_pad(slot),
                PadInput::Button { button, down } => input.set_pad_button(slot, button, down),
                PadInput::Axis { axis, value } => input.set_pad_axis(slot, axis, value),
            }
        }
        let start = self.text.partition_point(|e| e.frame < frame);
        for event in self.text[start..].iter().take_while(|e| e.frame == frame) {
            input.add_text(&event.text);
        }
        let start = self.touches.partition_point(|e| e.frame < frame);
        for event in self.touches[start..]
            .iter()
            .take_while(|e| e.frame == frame)
        {
            let window = input.window_size().unwrap_or_else(|| {
                let size = Vec2::new(UI_HEIGHT * 16.0 / 9.0, UI_HEIGHT);
                input.set_window_size(size);
                size
            });
            let at = Vec2::new(event.x, event.y) * (window.y / UI_HEIGHT);
            input.touch_event(event.id, event.phase, at, event.pressure);
        }
        let start = self.composition.partition_point(|e| e.frame < frame);
        for event in self.composition[start..]
            .iter()
            .take_while(|e| e.frame == frame)
        {
            input.set_composition(event.composition.clone());
        }
        let start = self.platform.partition_point(|e| e.frame < frame);
        for event in self.platform[start..]
            .iter()
            .take_while(|e| e.frame == frame)
        {
            let Some(actions) = input.platform_actions_mut(usize::from(event.pad)) else {
                continue;
            };
            match event.value {
                PlatformValue::Digital(down) => {
                    actions.digital.insert(event.action.clone(), down);
                }
                PlatformValue::Analog(value) => {
                    actions.analog.insert(event.action.clone(), value);
                }
            }
        }
    }

    /// Records the keys pressed and released in this frame's `input`.
    pub fn record(&mut self, frame: u64, input: &Input) {
        for key in input.pressed_keys() {
            self.events.push(KeyEvent {
                frame,
                key,
                down: true,
            });
        }
        for key in input.released_keys() {
            self.events.push(KeyEvent {
                frame,
                key,
                down: false,
            });
        }
        let mut mouse = |what| self.mouse.push(MouseEvent { frame, input: what });
        // The cursor before the buttons: a click lands where the cursor is.
        let cursor = input.cursor_position().map(|pixels| {
            let height = input
                .window_size()
                .map_or(UI_HEIGHT, |size| size.y.max(1.0));
            pixels * (UI_HEIGHT / height)
        });
        if cursor != self.last_cursor {
            mouse(match cursor {
                Some(at) => MouseInput::Move { x: at.x, y: at.y },
                None => MouseInput::Leave,
            });
        }
        let motion = input.mouse_motion();
        if motion != Vec2::ZERO {
            mouse(MouseInput::Motion {
                dx: motion.x,
                dy: motion.y,
            });
        }
        let wheel = input.scroll_delta();
        if wheel != Vec2::ZERO {
            mouse(MouseInput::Wheel {
                dx: wheel.x,
                dy: wheel.y,
            });
        }
        for button in input.pressed_buttons() {
            mouse(MouseInput::Button { button, down: true });
        }
        for button in input.released_buttons() {
            mouse(MouseInput::Button {
                button,
                down: false,
            });
        }
        self.last_cursor = cursor;
        let to_units = UI_HEIGHT
            / input
                .window_size()
                .map_or(UI_HEIGHT, |size| size.y.max(1.0));
        for event in input.touches().events() {
            self.touches.push(TouchEvent {
                frame,
                id: event.id,
                phase: event.phase,
                x: event.position.x * to_units,
                y: event.position.y * to_units,
                pressure: event.pressure,
            });
        }
        self.record_pads(frame, input);
        self.record_platform(frame, input);
        if !input.text().is_empty() {
            self.text.push(TextEvent {
                frame,
                text: input.text().to_owned(),
            });
        }
        if input.composition() != self.last_composition.as_ref() {
            self.last_composition = input.composition().cloned();
            self.composition.push(CompositionEvent {
                frame,
                composition: self.last_composition.clone(),
            });
        }
    }

    /// Records the platform actions that changed this frame, pad by pad.
    fn record_platform(&mut self, frame: u64, input: &Input) {
        for slot in 0..crate::MAX_PADS {
            let now = input.platform_actions(slot);
            let last = self.last_platform[slot].get_or_insert_with(Default::default);
            let Some(now) = now else {
                continue;
            };
            let mut push = |action: &str, value| {
                self.platform.push(PlatformEvent {
                    frame,
                    pad: slot as u8,
                    action: action.to_owned(),
                    value,
                });
            };
            let names: std::collections::BTreeSet<&String> =
                now.digital.keys().chain(last.digital.keys()).collect();
            for action in names {
                let was = last.digital.get(action).copied().unwrap_or(false);
                let is = now.digital.get(action).copied().unwrap_or(false);
                if was != is {
                    push(action, PlatformValue::Digital(is));
                }
            }
            for (action, value) in &now.analog {
                if last.analog.get(action) != Some(value) {
                    push(action, PlatformValue::Analog(*value));
                }
            }
            for action in last.analog.keys() {
                if !now.analog.contains_key(action) {
                    push(action, PlatformValue::Analog([0.0; 2]));
                }
            }
            last.digital = now.digital.clone();
            last.analog = now.analog.clone();
        }
    }

    /// Records what each pad did this frame: arrivals and departures, the axes that moved,
    /// and the buttons pressed and released (both, for a tap inside the frame).
    fn record_pads(&mut self, frame: u64, input: &Input) {
        for slot in 0..crate::MAX_PADS {
            let Some(pad) = input.pad(slot) else {
                continue;
            };
            let events = &mut self.pads;
            let mut push = |what| {
                events.push(PadEvent {
                    frame,
                    pad: slot as u8,
                    input: what,
                });
            };
            let last = &mut self.last_pads[slot];
            if !pad.connected() {
                if last.take().is_some() {
                    push(PadInput::Disconnected);
                }
                continue;
            }
            let recorded = match last {
                Some(recorded)
                    if recorded.family == pad.family() && recorded.identity == pad.identity() =>
                {
                    recorded
                }
                _ => {
                    push(PadInput::Connected {
                        family: pad.family(),
                        rumble: pad.can_rumble(),
                        identity: pad.identity(),
                    });
                    last.insert(RecordedPad {
                        family: pad.family(),
                        identity: pad.identity(),
                        ..Default::default()
                    })
                }
            };
            let bits = pad.capabilities().bits();
            if bits != recorded.capabilities {
                recorded.capabilities = bits;
                push(PadInput::Capabilities { bits });
            }
            if let Some(motion) = pad.motion()
                && recorded.motion != Some(motion)
            {
                recorded.motion = Some(motion);
                push(PadInput::Motion {
                    gyro: motion.gyro,
                    accel: motion.accel,
                });
            }
            // The axes before the buttons, so that a stick is where it was when a button was
            // pressed with it. The trigger buttons follow from the trigger axes.
            for axis in PadAxis::ALL {
                let value = pad.raw_axis(axis);
                let i = axis.index() as usize;
                if value != recorded.axes[i] {
                    recorded.axes[i] = value;
                    push(PadInput::Axis { axis, value });
                }
            }
            for button in PadButton::ALL {
                if button.trigger_axis().is_some() {
                    continue;
                }
                if pad.button_pressed(button) {
                    push(PadInput::Button { button, down: true });
                }
                if pad.button_released(button) {
                    push(PadInput::Button {
                        button,
                        down: false,
                    });
                }
            }
        }
    }

    /// The last frame with an event, if any.
    pub fn last_frame(&self) -> Option<u64> {
        let keys = self.events.iter().map(|e| e.frame);
        keys.chain(self.mouse.iter().map(|e| e.frame))
            .chain(self.pads.iter().map(|e| e.frame))
            .chain(self.text.iter().map(|e| e.frame))
            .chain(self.touches.iter().map(|e| e.frame))
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = r#"(
        actions: { "Jump": [Key(Space)], "Fire": [Mouse(Left), Key(KeyF)] },
        axes: { "MoveForward": (negative: [Key(KeyS), Key(ArrowDown)], positive: [Key(KeyW), Key(ArrowUp)]) },
    )"#;

    /// A scripted touch session: a tap fires a gesture-bound action, an on-screen button a
    /// pad-bound one and an on-screen stick a pad-bound axis; recorded, it plays back the same
    /// in a window of another size.
    #[test]
    fn touch_drives_the_action_map_and_replays() {
        use crate::onscreen::{StickMode, TouchControls, VirtualButton, VirtualStick};
        use crate::touch::{GestureKind, TouchPhase};
        let map: InputMap = ron::from_str(
            r#"(
                actions: {
                    "Jump": [Key(Space), PadButton(South)],
                    "Wave": [Gesture(Tap)],
                },
                axes: {
                    "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)], analog: [(axis: LeftStickX)]),
                },
            )"#,
        )
        .unwrap();
        let controls = || {
            TouchControls::custom(
                vec![(
                    VirtualStick::new([0.0, 300.0, 300.0, 300.0], StickMode::Fixed, 100.0),
                    PadStick::Left,
                )],
                vec![(
                    VirtualButton::new([1000.0, 500.0, 200.0, 200.0]),
                    PadButton::South,
                )],
                Vec::new(),
            )
        };
        // (frame, id, phase, x, y) in the 1280x720 window's pixels.
        let script: &[(u64, u64, TouchPhase, f32, f32)] = &[
            (1, 1, TouchPhase::Started, 640.0, 100.0),
            (3, 1, TouchPhase::Ended, 641.0, 100.0),
            (5, 2, TouchPhase::Started, 150.0, 450.0),
            (6, 2, TouchPhase::Moved, 250.0, 450.0),
            (7, 3, TouchPhase::Started, 1100.0, 600.0),
            (9, 3, TouchPhase::Ended, 1100.0, 600.0),
            (10, 2, TouchPhase::Ended, 250.0, 450.0),
        ];
        let run = |input: &mut Input, feed: &mut dyn FnMut(u64, &mut Input)| {
            let mut seen = Vec::new();
            for frame in 0..12 {
                feed(frame, input);
                input.advance_touch(1.0 / 60.0);
                seen.push((
                    map.action_pressed(input, "Wave"),
                    map.action_pressed(input, "Jump"),
                    map.action_down(input, "Jump"),
                    map.axis(input, "MoveRight"),
                ));
                input.end_frame();
            }
            seen
        };

        let mut input = Input::default();
        input.set_window_size(Vec2::new(1280.0, 720.0));
        input.set_touch_controls(Some(controls()));
        let mut recording = InputRecording::default();
        let live = run(&mut input, &mut |frame, input: &mut Input| {
            for &(_, id, phase, x, y) in script.iter().filter(|e| e.0 == frame) {
                input.touch_event(id, phase, Vec2::new(x, y), None);
            }
            recording.record(frame, input);
        });
        assert_eq!(input.last_device(), InputDevice::Touch);
        // The tap: Wave on the frame the finger lifted, and only then.
        assert!(live[3].0 && live.iter().filter(|f| f.0).count() == 1);
        // The button: Jump pressed once, held until the finger lifted.
        assert!(live[7].1 && live.iter().filter(|f| f.1).count() == 1);
        assert!(live[8].2 && !live[9].2);
        // The stick pushed right a full radius: the axis reads 1 until the thumb lifts.
        assert_eq!(live[6].3, 1.0);
        assert_eq!(live[10].3, 0.0);
        assert!(Binding::Gesture(GestureKind::Tap).device() == InputDevice::Touch);

        let text = ron::to_string(&recording).unwrap();
        assert!(text.contains("version:8"), "{text}");
        let loaded: InputRecording = ron::from_str(&text).unwrap();
        assert_eq!(loaded, recording);
        // Played back in a window twice the size: the same actions on the same frames.
        let mut input = Input::default();
        input.set_window_size(Vec2::new(2560.0, 1440.0));
        let mut controls = controls();
        for (stick, _) in &mut controls.sticks {
            stick.area = stick.area.map(|v| v * 2.0);
            stick.radius *= 2.0;
        }
        for (button, _) in &mut controls.buttons {
            button.area = button.area.map(|v| v * 2.0);
        }
        input.set_touch_controls(Some(controls));
        let replayed = run(&mut input, &mut |frame, input: &mut Input| {
            loaded.apply(frame, input);
        });
        assert_eq!(replayed, live);
    }

    #[test]
    fn actions_and_axes() {
        let map: InputMap = ron::from_str(MAP).unwrap();
        let mut input = Input::default();
        assert_eq!(map.axis(&input, "MoveForward"), 0.0);
        assert_eq!(map.axis(&input, "Missing"), 0.0);

        input.set_key(KeyCode::KeyW, true);
        input.set_key(KeyCode::Space, true);
        assert_eq!(map.axis(&input, "MoveForward"), 1.0);
        assert!(map.action_down(&input, "Jump") && map.action_pressed(&input, "Jump"));
        input.set_key(KeyCode::ArrowDown, true);
        assert_eq!(
            map.axis(&input, "MoveForward"),
            0.0,
            "opposite sides cancel"
        );

        input.end_frame();
        assert!(map.action_down(&input, "Jump") && !map.action_pressed(&input, "Jump"));
        input.set_mouse_button(MouseButton::Left, true);
        assert!(map.action_pressed(&input, "Fire"));
    }

    #[test]
    fn recordings_replay_and_round_trip() {
        let recording = InputRecording {
            events: vec![
                KeyEvent {
                    frame: 0,
                    key: KeyCode::KeyW,
                    down: true,
                },
                KeyEvent {
                    frame: 2,
                    key: KeyCode::Space,
                    down: true,
                },
                KeyEvent {
                    frame: 3,
                    key: KeyCode::Space,
                    down: false,
                },
                KeyEvent {
                    frame: 5,
                    key: KeyCode::KeyW,
                    down: false,
                },
            ],
            ..Default::default()
        };
        let mut input = Input::default();
        let mut rerecorded = InputRecording::default();
        let mut w_held = Vec::new();
        for frame in 0..8 {
            recording.apply(frame, &mut input);
            rerecorded.record(frame, &input);
            w_held.push(input.key_down(KeyCode::KeyW));
            input.end_frame();
        }
        assert_eq!(w_held, [true, true, true, true, true, false, false, false]);
        assert_eq!(rerecorded, recording, "recording the replay reproduces it");
        assert_eq!(recording.last_frame(), Some(5));

        let dir = std::env::temp_dir().join(format!("ackee-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("replay.ron");
        recording.save(&path).unwrap();
        assert_eq!(InputRecording::load(&path).unwrap(), recording);
    }

    #[test]
    fn the_wheel_click_is_recorded_bound_and_replayed() {
        let press = |frame, down| MouseEvent {
            frame,
            input: MouseInput::Button {
                button: MouseButton::Middle,
                down,
            },
        };
        let recording = InputRecording {
            mouse: vec![press(1, true), press(2, false)],
            ..Default::default()
        };
        // Through a file, so the button's name survives the text format.
        let text = ron::to_string(&recording).unwrap();
        let recording: InputRecording = ron::from_str(&text).unwrap();
        let mut map = InputMap::default();
        map.actions.insert(
            "Melee".to_owned(),
            vec![Binding::Mouse(MouseButton::Middle)],
        );

        let mut input = Input::default();
        let mut seen = Vec::new();
        for frame in 0..3 {
            recording.apply(frame, &mut input);
            seen.push((
                map.action_pressed(&input, "Melee"),
                map.action_down(&input, "Melee"),
            ));
            input.end_frame();
        }
        assert_eq!(seen, vec![(false, false), (true, true), (false, false)]);
    }

    #[test]
    fn a_mouse_is_recorded_in_ui_units_and_replays_in_any_window() {
        let event = |frame, input| MouseEvent { frame, input };
        let recording = InputRecording {
            mouse: vec![
                event(1, MouseInput::Move { x: 640.0, y: 360.0 }),
                event(
                    2,
                    MouseInput::Button {
                        button: MouseButton::Left,
                        down: true,
                    },
                ),
                event(2, MouseInput::Motion { dx: 3.0, dy: -2.0 }),
                event(
                    3,
                    MouseInput::Button {
                        button: MouseButton::Left,
                        down: false,
                    },
                ),
                event(4, MouseInput::Leave),
            ],
            ..Default::default()
        };

        // Played into a window twice the height the units are measured against: the middle of
        // the screen is still the middle of the screen.
        let mut input = Input::default();
        input.set_window_size(Vec2::new(2560.0, 1440.0));
        let mut rerecorded = InputRecording::default();
        let mut seen = Vec::new();
        for frame in 0..6 {
            recording.apply(frame, &mut input);
            rerecorded.record(frame, &input);
            seen.push((
                input.cursor_position(),
                input.mouse_pressed(MouseButton::Left),
                input.mouse_down(MouseButton::Left),
                input.mouse_motion(),
            ));
            input.end_frame();
        }
        let middle = Some(Vec2::new(1280.0, 720.0));
        assert_eq!(seen[0], (None, false, false, Vec2::ZERO));
        assert_eq!(seen[1], (middle, false, false, Vec2::ZERO));
        assert_eq!(seen[2], (middle, true, true, Vec2::new(3.0, -2.0)));
        assert_eq!(seen[3], (middle, false, false, Vec2::ZERO));
        assert_eq!(seen[4], (None, false, false, Vec2::ZERO));
        assert_eq!(rerecorded.mouse.len(), recording.mouse.len());
        assert_eq!(recording.last_frame(), Some(4));

        // A file from before recordings had a mouse still loads, with none in it, and one
        // without a mouse is written the way it always was.
        let old: InputRecording =
            ron::from_str("(events: [(frame: 0, key: KeyW, down: true)])").unwrap();
        assert!(old.mouse.is_empty() && old.events.len() == 1);
        assert!(!ron::to_string(&old).unwrap().contains("mouse"));

        let text = ron::to_string(&recording).unwrap();
        assert_eq!(ron::from_str::<InputRecording>(&text).unwrap(), recording);
    }

    const PAD_MAP: &str = r#"(
        actions: {
            "Jump": [Key(Space), PadButton(South)],
            "Fire": [Mouse(Left), PadAxis(axis: RightTrigger)],
            "LeanLeft": [PadAxis(axis: LeftStickX, direction: Negative, threshold: 0.7)],
        },
        axes: {
            "MoveForward": (negative: [Key(KeyS)], positive: [Key(KeyW)], analog: [(axis: LeftStickY)]),
            "Turn": (analog: [(axis: RightStickX, scale: -1.0)]),
        },
    )"#;

    #[test]
    fn pad_buttons_and_axes_drive_actions() {
        let map: InputMap = ron::from_str(PAD_MAP).unwrap();
        let mut input = Input::default();
        input.connect_pad(0, PadFamily::Xbox, true);
        input.set_pad_button(0, PadButton::South, true);
        assert!(map.action_pressed(&input, "Jump") && map.action_down(&input, "Jump"));
        // The trigger fires past the default threshold of one half, and is pressed once.
        input.set_pad_axis(0, PadAxis::RightTrigger, 0.4);
        assert!(!map.action_down(&input, "Fire"));
        input.set_pad_axis(0, PadAxis::RightTrigger, 0.9);
        assert!(map.action_down(&input, "Fire") && map.action_pressed(&input, "Fire"));
        input.end_frame();
        assert!(map.action_down(&input, "Fire") && !map.action_pressed(&input, "Fire"));
        // A stick direction with its own threshold, read past the deadzone.
        input.set_pad_axis(0, PadAxis::LeftStickX, -0.6);
        assert!(!map.action_down(&input, "LeanLeft"));
        input.set_pad_axis(0, PadAxis::LeftStickX, -0.9);
        assert!(map.action_pressed(&input, "LeanLeft"));
    }

    #[test]
    fn an_axis_sums_keys_and_sticks_and_clamps() {
        let map: InputMap = ron::from_str(PAD_MAP).unwrap();
        let mut input = Input::default();
        assert_eq!(map.axis(&input, "MoveForward"), 0.0, "no pad reads zero");
        input.connect_pad(3, PadFamily::PlayStation, false);
        input.set_pad_axis(3, PadAxis::LeftStickY, 0.1);
        assert_eq!(map.axis(&input, "MoveForward"), 0.0, "inside the deadzone");
        input.set_pad_axis(3, PadAxis::LeftStickY, 0.55);
        let half = map.axis(&input, "MoveForward");
        assert!((half - 0.5).abs() < 1e-5, "{half}");
        input.set_key(KeyCode::KeyW, true);
        assert_eq!(
            map.axis(&input, "MoveForward"),
            1.0,
            "clamped, never faster"
        );
        input.set_key(KeyCode::KeyS, true);
        assert!(
            (map.axis(&input, "MoveForward") - half).abs() < 1e-6,
            "keys cancel"
        );
        input.set_pad_axis(3, PadAxis::RightStickX, 1.0);
        assert_eq!(map.axis(&input, "Turn"), -1.0, "a scale of -1 inverts");
    }

    #[test]
    fn binding_names_for_prompts() {
        let map: InputMap = ron::from_str(PAD_MAP).unwrap();
        let names = |name, device| map.binding_names(name, device);
        assert_eq!(names("Jump", InputDevice::KeyboardMouse), ["Space"]);
        assert_eq!(names("Jump", InputDevice::Gamepad), ["PadSouth"]);
        assert_eq!(names("Fire", InputDevice::KeyboardMouse), ["MouseLeft"]);
        assert_eq!(names("Fire", InputDevice::Gamepad), ["PadRightTrigger"]);
        assert_eq!(
            names("LeanLeft", InputDevice::Gamepad),
            ["PadLeftStickLeft"]
        );
        assert_eq!(
            names("MoveForward", InputDevice::KeyboardMouse),
            ["KeyW", "KeyS"]
        );
        assert_eq!(names("MoveForward", InputDevice::Gamepad), ["PadLeftStick"]);
        assert!(names("Missing", InputDevice::Gamepad).is_empty());
    }

    #[test]
    fn maps_without_pads_load_and_save_as_they_did() {
        let map: InputMap = ron::from_str(MAP).unwrap();
        assert!(map.axes["MoveForward"].analog.is_empty());
        let text = ron::to_string(&map).unwrap();
        assert!(!text.contains("analog") && !text.contains("Pad"), "{text}");
        let pads: InputMap = ron::from_str(PAD_MAP).unwrap();
        let again: InputMap = ron::from_str(&ron::to_string(&pads).unwrap()).unwrap();
        assert_eq!(again, pads);
    }

    /// A session with a pad: plugged in, a stick pushed, a trigger pulled, a button tapped
    /// inside one frame, then unplugged.
    fn pad_session() -> InputRecording {
        let event = |frame, input| PadEvent {
            frame,
            pad: 1,
            input,
        };
        let axis = |axis, value| PadInput::Axis { axis, value };
        let button = |button, down| PadInput::Button { button, down };
        InputRecording {
            pads: vec![
                event(
                    0,
                    PadInput::Connected {
                        family: PadFamily::PlayStation,
                        rumble: true,
                        identity: None,
                    },
                ),
                event(1, axis(PadAxis::LeftStickY, 0.8)),
                event(1, axis(PadAxis::RightStickX, -0.25)),
                event(2, axis(PadAxis::RightTrigger, 0.75)),
                event(3, button(PadButton::South, true)),
                event(3, button(PadButton::South, false)),
                event(4, axis(PadAxis::LeftStickY, 0.0)),
                event(4, axis(PadAxis::RightTrigger, 0.0)),
                event(6, PadInput::Disconnected),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn pads_are_recorded_and_replay_byte_identically() {
        let recording = pad_session();
        let mut input = Input::default();
        let mut rerecorded = InputRecording::default();
        let mut seen = Vec::new();
        for frame in 0..8 {
            recording.apply(frame, &mut input);
            rerecorded.record(frame, &input);
            seen.push((
                input.active_pad(),
                input.pad_axis(PadAxis::LeftStickY) > 0.5,
                input.pad_down(PadButton::RightTrigger),
                input.pad_pressed(PadButton::South),
                input.last_device(),
            ));
            input.end_frame();
        }
        use InputDevice::*;
        assert_eq!(seen[0], (Some(1), false, false, false, KeyboardMouse));
        assert_eq!(seen[1], (Some(1), true, false, false, Gamepad));
        assert_eq!(seen[2], (Some(1), true, true, false, Gamepad));
        assert_eq!(seen[3], (Some(1), true, true, true, Gamepad));
        assert_eq!(seen[4], (Some(1), false, false, false, Gamepad));
        assert_eq!(seen[6], (None, false, false, false, Gamepad));
        assert_eq!(rerecorded, recording, "recording the replay reproduces it");
        assert_eq!(recording.last_frame(), Some(6));

        // Saved, a recording with pads names its format version; loaded, it is the same.
        let text =
            ron::ser::to_string_pretty(&recording, ron::ser::PrettyConfig::new().depth_limit(2))
                .unwrap();
        assert!(text.contains("version: 2"), "{text}");
        assert_eq!(ron::from_str::<InputRecording>(&text).unwrap(), recording);
        let again = ron::ser::to_string_pretty(
            &ron::from_str::<InputRecording>(&text).unwrap(),
            ron::ser::PrettyConfig::new().depth_limit(2),
        )
        .unwrap();
        assert_eq!(again, text, "byte for byte");
    }

    #[test]
    fn the_wheel_is_recorded_and_drives_actions() {
        let map: InputMap = ron::from_str(
            r#"(actions: {
                "NextWeapon": [Key(KeyQ), MouseWheel(Down)],
                "PreviousWeapon": [MouseWheel(Up)],
            })"#,
        )
        .unwrap();
        let event = |frame, dy| MouseEvent {
            frame,
            input: MouseInput::Wheel { dx: 0.0, dy },
        };
        // A notch down, a touchpad's half line up, two notches down in one frame.
        let recording = InputRecording {
            mouse: vec![event(1, -1.0), event(3, 0.5), event(4, -2.0)],
            ..Default::default()
        };
        let mut input = Input::default();
        let mut rerecorded = InputRecording::default();
        let mut seen = Vec::new();
        for frame in 0..6 {
            recording.apply(frame, &mut input);
            rerecorded.record(frame, &input);
            seen.push((
                input.scroll_delta().y,
                map.action_pressed(&input, "NextWeapon"),
                map.action_down(&input, "PreviousWeapon"),
            ));
            input.end_frame();
        }
        assert_eq!(seen[0], (0.0, false, false));
        assert_eq!(seen[1], (-1.0, true, false));
        assert_eq!(seen[2], (0.0, false, false), "a wheel is never held");
        assert_eq!(seen[3], (0.5, false, true));
        assert_eq!(seen[4], (-2.0, true, false));
        assert_eq!(rerecorded, recording, "recording the replay reproduces it");
        assert_eq!(
            map.binding_names("PreviousWeapon", InputDevice::KeyboardMouse),
            ["MouseWheelUp"]
        );
        let text = ron::to_string(&recording).unwrap();
        assert!(text.contains("Wheel(dx:0.0,dy:-1.0)"), "{text}");
        assert_eq!(ron::from_str::<InputRecording>(&text).unwrap(), recording);

        // A touchpad's pixels become lines at the window's scale.
        let mut input = Input::default();
        input.set_scale_factor(2.0);
        input.handle_window_event(&winit::event::WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: winit::event::MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(
                0.0, 160.0,
            )),
            phase: winit::event::TouchPhase::Moved,
        });
        assert_eq!(input.scroll_delta(), Vec2::new(0.0, 2.0));
    }

    #[test]
    fn recording_versions() {
        // Version 1 files, which never named a version, load; one without pads is still
        // written without a version or a pad in it.
        let old: InputRecording =
            ron::from_str("(events: [(frame: 0, key: KeyW, down: true)])").unwrap();
        let text = ron::to_string(&old).unwrap();
        assert!(
            !text.contains("version") && !text.contains("pads"),
            "{text}"
        );
        assert!(ron::from_str::<InputRecording>("(version: 1, events: [])").is_ok());
        // A format from a newer engine is refused rather than half read.
        let newer = ron::from_str::<InputRecording>("(version: 9, events: [])");
        assert!(newer.unwrap_err().to_string().contains("version 9"));
        // Version 2 files, with pads, still load.
        let pads: InputRecording = ron::from_str(
            "(version: 2, events: [], pads: [(frame: 1, pad: 0, input: Connected(family: Xbox, rumble: true))])",
        )
        .unwrap();
        assert_eq!(pads.pads.len(), 1);
    }

    #[test]
    fn composition_records_and_replays() {
        use crate::Composition;
        // A player composes 日本 in an IME over three frames and commits it on the fourth.
        let frames: [(Option<Composition>, &str); 5] = [
            (None, ""),
            (
                Some(Composition {
                    text: "\u{306B}".into(),
                    cursor: Some((3, 3)),
                }),
                "",
            ),
            (
                Some(Composition {
                    text: "\u{65E5}\u{672C}".into(),
                    cursor: Some((0, 6)),
                }),
                "",
            ),
            (
                Some(Composition {
                    text: "\u{65E5}\u{672C}".into(),
                    cursor: Some((0, 6)),
                }),
                "",
            ),
            (None, "\u{65E5}\u{672C}"),
        ];
        let mut input = Input::default();
        let mut recording = InputRecording::default();
        let mut seen = Vec::new();
        for (frame, (composition, text)) in frames.iter().enumerate() {
            input.set_composition(composition.clone());
            input.add_text(text);
            recording.record(frame as u64, &input);
            seen.push((input.composition().cloned(), input.text().to_owned()));
            input.end_frame();
        }
        // Only the changes are written: three of them.
        assert_eq!(recording.composition.len(), 3);
        let saved = ron::ser::to_string(&recording).unwrap();
        assert!(saved.contains("version:6"), "{saved}");
        let loaded: InputRecording = ron::from_str(&saved).unwrap();
        assert_eq!(loaded, recording);
        // Replayed, every frame composes and commits what the player's did.
        let mut replayed = Input::default();
        for (frame, expected) in seen.iter().enumerate() {
            loaded.apply(frame as u64, &mut replayed);
            assert_eq!(
                (replayed.composition().cloned(), replayed.text().to_owned()),
                *expected,
                "frame {frame}"
            );
            replayed.end_frame();
        }
    }

    #[test]
    fn a_recorded_clock_answers_what_it_answered() {
        let mut recording = InputRecording::default();
        assert_eq!(recording.clock_at(10), None, "never read");
        // Read from frame 100 on; the second turns at frame 130 and again at 190.
        for frame in 100..200u64 {
            let seconds = 1_764_500_000 + i64::from(frame >= 130) + i64::from(frame >= 190);
            recording.record_clock(frame, seconds, -18_000);
        }
        assert_eq!(recording.clock.len(), 3, "a change is an event");
        assert_eq!(recording.clock_at(0), Some((1_764_500_000, -18_000)));
        assert_eq!(recording.clock_at(129), Some((1_764_500_000, -18_000)));
        assert_eq!(recording.clock_at(130), Some((1_764_500_001, -18_000)));
        assert_eq!(recording.clock_at(5_000), Some((1_764_500_002, -18_000)));
        let text = ron::ser::to_string(&recording).unwrap();
        assert!(text.contains("version:7"), "{text}");
        let back: InputRecording = ron::from_str(&text).unwrap();
        assert_eq!(back, recording);
        // A recording whose game never read the clock is written as it always was.
        let plain = ron::ser::to_string(&InputRecording::default()).unwrap();
        assert!(
            !plain.contains("clock") && !plain.contains("version"),
            "{plain}"
        );
    }

    #[test]
    fn recorded_text_replays_exactly() {
        // Typed text, as the window delivers it: a key's text, an IME's committed text, and
        // control characters, which are keys and not text.
        let mut input = Input::default();
        let mut recording = InputRecording::default();
        let typed = [
            "",
            "Ad",
            "",
            "\u{8}",
            "a l\u{e9}gende",
            "\u{65e5}\u{672c}\r",
            "",
        ];
        for (frame, text) in typed.iter().enumerate() {
            input.add_text(text);
            recording.record(frame as u64, &input);
            input.end_frame();
        }
        assert_eq!(
            recording.text,
            [
                TextEvent {
                    frame: 1,
                    text: "Ad".into()
                },
                TextEvent {
                    frame: 4,
                    text: "a l\u{e9}gende".into()
                },
                TextEvent {
                    frame: 5,
                    text: "\u{65e5}\u{672c}".into()
                },
            ]
        );
        // Saved, it says format 3; loaded and replayed, every frame reads what was typed.
        let saved =
            ron::ser::to_string_pretty(&recording, ron::ser::PrettyConfig::new().depth_limit(2))
                .unwrap();
        assert!(saved.contains("version: 3"), "{saved}");
        let loaded: InputRecording = ron::from_str(&saved).unwrap();
        assert_eq!(loaded, recording);
        let mut input = Input::default();
        let mut read = Vec::new();
        for frame in 0..typed.len() as u64 {
            loaded.apply(frame, &mut input);
            read.push(input.text().to_owned());
            input.end_frame();
        }
        assert_eq!(
            read,
            ["", "Ad", "", "", "a l\u{e9}gende", "\u{65e5}\u{672c}", ""]
        );
    }
}

//! Named input actions and axes, and input recordings for deterministic replays.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_core::math::Vec2;
use serde::{Deserialize, Serialize};

use crate::{Input, KeyCode, MouseButton};

/// The height gameplay's UI units are measured against (`ackee_scene::ui::UI_HEIGHT`, which
/// this crate is below and cannot name). A recorded cursor is kept in the same units.
const UI_HEIGHT: f32 = 720.0;

/// A physical input an action can be bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Binding {
    Key(KeyCode),
    Mouse(MouseButton),
}

impl Binding {
    fn down(self, input: &Input) -> bool {
        match self {
            Self::Key(key) => input.key_down(key),
            Self::Mouse(button) => input.mouse_down(button),
        }
    }

    fn pressed(self, input: &Input) -> bool {
        match self {
            Self::Key(key) => input.key_pressed(key),
            Self::Mouse(button) => input.mouse_pressed(button),
        }
    }
}

/// An axis in `[-1, 1]` driven by two sets of bindings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AxisBinding {
    pub negative: Vec<Binding>,
    pub positive: Vec<Binding>,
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
}

impl InputMap {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        ron::from_str(&text).map_err(|e| format!("invalid input map `{}`: {e}", path.display()))
    }

    /// Is any binding of the action held?
    pub fn action_down(&self, input: &Input, action: &str) -> bool {
        self.actions
            .get(action)
            .is_some_and(|b| b.iter().any(|b| b.down(input)))
    }

    /// Was any binding of the action pressed this frame?
    pub fn action_pressed(&self, input: &Input, action: &str) -> bool {
        self.actions
            .get(action)
            .is_some_and(|b| b.iter().any(|b| b.pressed(input)))
    }

    /// `-1`, `0` or `1` depending on which side of the axis is held (both cancel out).
    pub fn axis(&self, input: &Input, axis: &str) -> f32 {
        let Some(binding) = self.axes.get(axis) else {
            return 0.0;
        };
        let side = |bindings: &[Binding]| {
            if bindings.iter().any(|b| b.down(input)) {
                1.0
            } else {
                0.0
            }
        };
        side(&binding.positive) - side(&binding.negative)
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
}

/// Something the mouse did at a given frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MouseEvent {
    pub frame: u64,
    pub input: MouseInput,
}

/// Keyboard and mouse input over time, recorded from a session or written by hand for tests.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InputRecording {
    pub events: Vec<KeyEvent>,
    /// Left out of a file, there is no mouse in it: recordings from before there was one still
    /// load, and still say the same thing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mouse: Vec<MouseEvent>,
    /// Where the cursor was when it was last recorded, so that only its moves are. Public so
    /// that a recording can still be written as a literal with `..Default::default()`; it is
    /// not part of what a recording says, and is neither saved nor compared.
    #[doc(hidden)]
    #[serde(skip)]
    pub last_cursor: Option<Vec2>,
}

/// Two recordings are the same if they say the same thing happened: where one of them last
/// saw the cursor while it was being made is not part of what it says.
impl PartialEq for InputRecording {
    fn eq(&self, other: &Self) -> bool {
        self.events == other.events && self.mouse == other.mouse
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
        Ok(recording)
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
    }

    /// The last frame with an event, if any.
    pub fn last_frame(&self) -> Option<u64> {
        let keys = self.events.iter().map(|e| e.frame);
        keys.chain(self.mouse.iter().map(|e| e.frame)).max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = r#"(
        actions: { "Jump": [Key(Space)], "Fire": [Mouse(Left), Key(KeyF)] },
        axes: { "MoveForward": (negative: [Key(KeyS), Key(ArrowDown)], positive: [Key(KeyW), Key(ArrowUp)]) },
    )"#;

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
}

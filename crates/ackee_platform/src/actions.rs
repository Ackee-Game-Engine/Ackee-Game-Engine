//! Named input actions and axes, and input recordings for deterministic replays.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Input, KeyCode, MouseButton};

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

/// Keyboard input over time, recorded from a session or written by hand for tests.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputRecording {
    pub events: Vec<KeyEvent>,
}

impl InputRecording {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let mut recording: Self = ron::from_str(&text)
            .map_err(|e| format!("invalid input recording `{}`: {e}", path.display()))?;
        recording.events.sort_by_key(|e| e.frame);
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
    }

    /// The last frame with an event, if any.
    pub fn last_frame(&self) -> Option<u64> {
        self.events.iter().map(|e| e.frame).max()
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
}

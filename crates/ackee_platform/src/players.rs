//! Local players (Phase 60a): up to four people at one machine, each on their own device, each
//! with their own copy of the input map: its contexts, its triggers' memory and the player's own
//! bindings (Phase 54d's overrides, one file each).
//!
//! Players join by pressing a join button on a device nobody has: the keyboard and mouse
//! together are one device, and each pad another. Joining is off until a game turns it on, and
//! until then there are no players and nothing here changes what `Input` and `InputMap` say:
//! a single-player game reads input as it always has.
//!
//! A player reads input through [`Input::view`]: the input with every other device taken away,
//! so the map's actions, axes and contexts work for a player exactly as for the whole machine.
//! A pad that disconnects leaves its player waiting ([`LocalPlayer::lost`]); when a pad comes
//! back that the backend knows to be the same one (its identity), or, where the backend cannot
//! say, one in the same slot, it is that player's again. Everything here follows from the input,
//! so a replay of the devices replays the players.

use serde::{Deserialize, Serialize};

use crate::{Binding, Input, InputDevice, InputMap, KeyCode, MAX_PADS, PadButton};

/// The most local players at once.
pub const MAX_LOCAL_PLAYERS: usize = 4;

/// The device a local player plays on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayerDevice {
    /// The keyboard and the mouse.
    KeyboardMouse,
    /// The pad in a slot (0 to 7).
    Pad(usize),
}

impl Input {
    /// This input as one device sees it: the keyboard and mouse without the pads, or one pad
    /// as the player's pad, alone. What a local player's actions are read from.
    pub fn view(&self, device: PlayerDevice) -> Input {
        let mut view = self.clone();
        match device {
            PlayerDevice::KeyboardMouse => {
                view.pads = crate::gamepad::Pads {
                    settings: self.pads.settings,
                    last_device: InputDevice::KeyboardMouse,
                    ..Default::default()
                };
            }
            PlayerDevice::Pad(slot) => {
                view.keys_down.clear();
                view.keys_pressed.clear();
                view.keys_released.clear();
                view.buttons_down.clear();
                view.buttons_pressed.clear();
                view.buttons_released.clear();
                view.cursor_position = None;
                view.cursor_delta = Default::default();
                view.mouse_motion = Default::default();
                view.scroll_delta = Default::default();
                view.text.clear();
                let mut pads = crate::gamepad::Pads {
                    settings: self.pads.settings,
                    last_device: InputDevice::Gamepad,
                    ..Default::default()
                };
                if let Some(pad) = self.pads.slots.get(slot) {
                    pads.slots[slot] = pad.clone();
                    pads.platform[slot] = self.pads.platform[slot].clone();
                    pads.active = pad.connected().then_some(slot);
                }
                view.pads = pads;
            }
        }
        view
    }
}

/// One local player.
#[derive(Debug, Clone)]
pub struct LocalPlayer {
    pub device: PlayerDevice,
    /// The pad's identity when it joined, to know it again.
    pub identity: Option<u64>,
    /// The player's pad has gone and not come back: the player reads no input until it does.
    pub lost: bool,
    /// The player's own input map: the project's actions and contexts, with the player's
    /// bindings.
    pub map: InputMap,
    /// What the player's device did this frame.
    view: Input,
}

impl LocalPlayer {
    /// What the player's device did this frame (nothing while it is lost, or on the frame the
    /// player joined, so the join press is not also a jump).
    pub fn input(&self) -> &Input {
        &self.view
    }

    pub fn action_down(&self, action: &str) -> bool {
        self.map.action_down(&self.view, action)
    }

    pub fn action_pressed(&self, action: &str) -> bool {
        self.map.action_pressed(&self.view, action)
    }

    pub fn axis(&self, axis: &str) -> f32 {
        self.map.axis(&self.view, axis)
    }

    pub fn vector(&self, name: &str) -> ackee_core::math::Vec2 {
        self.map.vector(&self.view, name)
    }
}

/// Something that happened to the local players this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerEvent {
    /// A player joined with a device, as this index.
    Joined(usize),
    /// A player's pad went.
    Lost(usize),
    /// A player's pad came back.
    Returned(usize),
    /// A player was removed; those after them moved down one.
    Left(usize),
}

/// The local players, and whether more may join.
#[derive(Debug, Clone)]
pub struct LocalPlayers {
    /// Whether a device nobody has may join by pressing a join button.
    pub joining: bool,
    /// What joins: pressed on a device nobody has. The keyboard's and the pads' alike.
    pub join: Vec<Binding>,
    players: Vec<LocalPlayer>,
    /// Which pad slots were connected at the end of the last frame.
    connected: [bool; MAX_PADS],
    events: Vec<PlayerEvent>,
    /// Players that joined this frame, whose join press is swallowed.
    fresh: Vec<usize>,
}

impl Default for LocalPlayers {
    fn default() -> Self {
        Self {
            joining: false,
            join: vec![
                Binding::PadButton(PadButton::South),
                Binding::PadButton(PadButton::Start),
                Binding::Key(KeyCode::Enter),
            ],
            players: Vec::new(),
            connected: [false; MAX_PADS],
            events: Vec::new(),
            fresh: Vec::new(),
        }
    }
}

impl LocalPlayers {
    /// How many players have joined.
    pub fn count(&self) -> usize {
        self.players.len()
    }

    pub fn player(&self, index: usize) -> Option<&LocalPlayer> {
        self.players.get(index)
    }

    pub fn player_mut(&mut self, index: usize) -> Option<&mut LocalPlayer> {
        self.players.get_mut(index)
    }

    pub fn players(&self) -> &[LocalPlayer] {
        &self.players
    }

    /// What happened to the players this frame.
    pub fn events(&self) -> &[PlayerEvent] {
        &self.events
    }

    /// The player on a device, if any (lost players keep their pad's slot).
    pub fn owner(&self, device: PlayerDevice) -> Option<usize> {
        self.players
            .iter()
            .position(|p| p.device == device && !p.lost)
    }

    /// Adds a player on a device, as a join press would: `None` when the device is taken or
    /// there are four players already.
    pub fn add(&mut self, device: PlayerDevice, input: &Input, map: &InputMap) -> Option<usize> {
        if self.players.len() >= MAX_LOCAL_PLAYERS || self.owner(device).is_some() {
            return None;
        }
        let identity = match device {
            PlayerDevice::Pad(slot) => input.pad(slot).and_then(|p| p.identity()),
            PlayerDevice::KeyboardMouse => None,
        };
        let index = self.players.len();
        self.players.push(LocalPlayer {
            device,
            identity,
            lost: false,
            map: map.fresh_copy(),
            view: Input::default(),
        });
        self.events.push(PlayerEvent::Joined(index));
        self.fresh.push(index);
        Some(index)
    }

    /// Removes a player; those after them move down one.
    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.players.len() {
            return false;
        }
        self.players.remove(index);
        self.events.push(PlayerEvent::Left(index));
        true
    }

    /// Removes every player.
    pub fn clear(&mut self) {
        for index in (0..self.players.len()).rev() {
            self.remove(index);
        }
    }

    /// Moves the players on by a frame of `input`: pads lost and found, devices joining, and
    /// each player's view and contexts. `map` is the project's, which a new player copies.
    pub fn update(&mut self, input: &Input, map: &InputMap, seconds: f32) {
        self.events.clear();
        self.fresh.clear();
        for slot in 0..MAX_PADS {
            let now = input.pad(slot).is_some_and(|p| p.connected());
            let was = self.connected[slot];
            if was && !now {
                if let Some(index) = self.owner(PlayerDevice::Pad(slot)) {
                    self.players[index].lost = true;
                    self.events.push(PlayerEvent::Lost(index));
                }
            } else if now && !was {
                self.found(slot, input);
            }
            self.connected[slot] = now;
        }
        if self.joining {
            let mut devices = vec![PlayerDevice::KeyboardMouse];
            devices.extend(
                (0..MAX_PADS)
                    .filter(|&s| self.connected[s])
                    .map(PlayerDevice::Pad),
            );
            for device in devices {
                if self.owner(device).is_none() && self.join_pressed(&input.view(device)) {
                    self.add(device, input, map);
                }
            }
        }
        for (index, player) in self.players.iter_mut().enumerate() {
            player.view = if player.lost || self.fresh.contains(&index) {
                Input::default()
            } else {
                input.view(player.device)
            };
            player.map.update_contexts(&player.view, seconds);
        }
    }

    /// A pad arrived in `slot`: a lost player's, if it is theirs.
    fn found(&mut self, slot: usize, input: &Input) {
        let identity = input.pad(slot).and_then(|p| p.identity());
        let theirs = |p: &LocalPlayer| match (identity, p.identity) {
            (Some(now), Some(then)) => now == then,
            // Where the backend cannot say which pad it is, the same slot is the same pad.
            _ => p.device == PlayerDevice::Pad(slot),
        };
        if let Some(index) = self.players.iter().position(|p| p.lost && theirs(p)) {
            let player = &mut self.players[index];
            player.device = PlayerDevice::Pad(slot);
            player.lost = false;
            self.events.push(PlayerEvent::Returned(index));
        }
    }

    fn join_pressed(&self, view: &Input) -> bool {
        self.join.iter().any(|b| b.pressed(view))
    }

    /// Asks a player's pad to rumble. False for a keyboard player, or a lost one.
    pub fn rumble(
        &self,
        input: &mut Input,
        index: usize,
        strong: f32,
        weak: f32,
        seconds: f32,
    ) -> bool {
        match self.players.get(index) {
            Some(LocalPlayer {
                device: PlayerDevice::Pad(slot),
                lost: false,
                ..
            }) => {
                input.rumble(*slot, strong, weak, seconds);
                true
            }
            _ => false,
        }
    }

    /// A player's pad slot, while they have one.
    pub fn pad_slot(&self, index: usize) -> Option<usize> {
        match self.players.get(index) {
            Some(LocalPlayer {
                device: PlayerDevice::Pad(slot),
                lost: false,
                ..
            }) => Some(*slot),
            _ => None,
        }
    }
}

impl InputMap {
    /// The map's actions, axes and contexts with none of its running state: no contexts
    /// pushed, no triggers' memory and no player's bindings. What a new local player starts
    /// from.
    pub fn fresh_copy(&self) -> InputMap {
        InputMap {
            actions: self.actions.clone(),
            axes: self.axes.clone(),
            networked: self.networked.clone(),
            contexts: self.contexts.clone(),
            touch_controls: self.touch_controls.clone(),
            runtime: Default::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InputRecording, PadEvent, PadFamily, PadInput};

    const MAP: &str = r#"(
        actions: { "Jump": [Key(Space), PadButton(South)] },
        axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)], analog: [(axis: LeftStickX)]) },
    )"#;

    fn pad(frame: u64, slot: u8, input: PadInput) -> PadEvent {
        PadEvent {
            frame,
            pad: slot,
            input,
        }
    }

    fn connect(frame: u64, slot: u8, identity: Option<u64>) -> PadEvent {
        pad(
            frame,
            slot,
            PadInput::Connected {
                family: PadFamily::Xbox,
                rumble: true,
                identity,
            },
        )
    }

    fn press(frame: u64, slot: u8, button: PadButton, down: bool) -> PadEvent {
        pad(frame, slot, PadInput::Button { button, down })
    }

    /// Plays a recording frame by frame through the players, returning what each frame's
    /// players said: (player, jumped, moving right) for each.
    fn play(
        recording: &InputRecording,
        frames: u64,
        players: &mut LocalPlayers,
    ) -> Vec<Vec<(usize, bool, f32)>> {
        let map: InputMap = ron::from_str(MAP).unwrap();
        let mut input = Input::default();
        let mut out = Vec::new();
        for frame in 0..frames {
            recording.apply(frame, &mut input);
            players.update(&input, &map, 1.0 / 60.0);
            out.push(
                players
                    .players()
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i, p.action_pressed("Jump"), p.axis("MoveRight")))
                    .collect(),
            );
            input.end_frame();
        }
        out
    }

    #[test]
    fn two_pads_drive_two_players_in_a_replay() {
        let recording = InputRecording {
            pads: vec![
                connect(0, 0, None),
                connect(0, 1, None),
                // Pad 1 joins first, so it is player 0; then pad 0.
                press(2, 1, PadButton::South, true),
                press(3, 1, PadButton::South, false),
                press(4, 0, PadButton::Start, true),
                press(5, 0, PadButton::Start, false),
                // Each jumps on its own frame, and pad 0's stick pushes right.
                press(8, 1, PadButton::South, true),
                press(9, 1, PadButton::South, false),
                press(10, 0, PadButton::South, true),
                pad(
                    10,
                    0,
                    PadInput::Axis {
                        axis: crate::PadAxis::LeftStickX,
                        value: 1.0,
                    },
                ),
            ],
            ..Default::default()
        };
        let mut players = LocalPlayers {
            joining: true,
            ..Default::default()
        };
        let frames = play(&recording, 12, &mut players);
        assert_eq!(players.count(), 2);
        assert_eq!(players.player(0).unwrap().device, PlayerDevice::Pad(1));
        assert_eq!(players.player(1).unwrap().device, PlayerDevice::Pad(0));
        // The join press is not a jump.
        assert_eq!(frames[2], [(0, false, 0.0)]);
        assert_eq!(frames[8], [(0, true, 0.0), (1, false, 0.0)]);
        assert_eq!(frames[10], [(0, false, 0.0), (1, true, 1.0)]);
        // The same recording gives the same players again.
        let mut again = LocalPlayers {
            joining: true,
            ..Default::default()
        };
        assert_eq!(play(&recording, 12, &mut again), frames);
        // With joining off nobody joins, and the machine's input reads as it always did.
        let mut off = LocalPlayers::default();
        play(&recording, 12, &mut off);
        assert_eq!(off.count(), 0);
    }

    #[test]
    fn a_replugged_pad_returns_to_its_player() {
        let recording = InputRecording {
            pads: vec![
                connect(0, 0, Some(7)),
                connect(0, 1, Some(9)),
                press(1, 0, PadButton::South, true),
                press(2, 0, PadButton::South, false),
                press(3, 1, PadButton::South, true),
                press(4, 1, PadButton::South, false),
                // Player 1's pad goes, and comes back in another slot.
                pad(6, 1, PadInput::Disconnected),
                connect(9, 3, Some(9)),
                press(11, 3, PadButton::South, true),
            ],
            ..Default::default()
        };
        let mut players = LocalPlayers {
            joining: true,
            ..Default::default()
        };
        let frames = play(&recording, 12, &mut players);
        assert_eq!(players.count(), 2, "the returning pad did not join again");
        let second = players.player(1).unwrap();
        assert_eq!((second.device, second.lost), (PlayerDevice::Pad(3), false));
        assert_eq!(frames[11][1], (1, true, 0.0), "and it plays as player 1");
        // Without identities, the same slot is the same pad.
        let recording = InputRecording {
            pads: vec![
                connect(0, 2, None),
                press(1, 2, PadButton::South, true),
                pad(4, 2, PadInput::Disconnected),
                connect(6, 2, None),
            ],
            ..Default::default()
        };
        let mut players = LocalPlayers {
            joining: true,
            ..Default::default()
        };
        play(&recording, 8, &mut players);
        assert_eq!(players.count(), 1);
        assert!(!players.player(0).unwrap().lost);
    }

    #[test]
    fn a_lost_player_reads_nothing_and_the_keyboard_joins_once() {
        let mut players = LocalPlayers {
            joining: true,
            ..Default::default()
        };
        let map: InputMap = ron::from_str(MAP).unwrap();
        let mut input = Input::default();
        input.set_key(KeyCode::Enter, true);
        players.update(&input, &map, 0.0);
        input.end_frame();
        input.set_key(KeyCode::Enter, false);
        players.update(&input, &map, 0.0);
        input.end_frame();
        input.set_key(KeyCode::Enter, true);
        players.update(&input, &map, 0.0);
        assert_eq!(players.count(), 1, "the keyboard is one device");
        input.end_frame();
        input.set_key(KeyCode::KeyD, true);
        players.update(&input, &map, 0.0);
        assert_eq!(players.player(0).unwrap().axis("MoveRight"), 1.0);
        // A pad's view has no keys; the keyboard's has no pads.
        input.connect_pad(0, PadFamily::Xbox, false);
        assert!(!input.view(PlayerDevice::Pad(0)).key_down(KeyCode::KeyD));
        assert_eq!(input.view(PlayerDevice::KeyboardMouse).pad_count(), 0);
        // Rumble reaches a pad player's pad only.
        assert!(!players.rumble(&mut input, 0, 1.0, 1.0, 0.5));
    }

    #[test]
    fn a_platforms_actions_read_as_the_maps_and_replay() {
        // A Steam Input controller in slot 2: its actions come by name, its buttons not at all.
        let map: InputMap = ron::from_str(MAP).unwrap();
        let mut input = Input::default();
        input.connect_pad_identified(2, PadFamily::Xbox, true, Some(99));
        let mut recording = InputRecording::default();
        let frames = [
            (vec![("Jump", true)], vec![("MoveRight", [0.5, 0.0])]),
            (vec![("Jump", true)], vec![("MoveRight", [0.5, 0.0])]),
            (vec![], vec![]),
        ];
        let mut said = Vec::new();
        for (frame, (digital, analog)) in frames.iter().enumerate() {
            input.set_platform_actions(
                2,
                digital.iter().map(|(n, d)| ((*n).to_owned(), *d)).collect(),
                analog.iter().map(|(n, v)| ((*n).to_owned(), *v)).collect(),
            );
            recording.record(frame as u64, &input);
            said.push((
                map.action_down(&input, "Jump"),
                map.action_pressed(&input, "Jump"),
                map.axis(&input, "MoveRight"),
            ));
            input.end_frame();
        }
        assert_eq!(
            said,
            [(true, true, 0.5), (true, false, 0.5), (false, false, 0.0)]
        );
        // A player on that pad reads the same, and a keyboard player none of it.
        let view = input.view(PlayerDevice::Pad(2));
        assert!(view.platform_actions(2).is_some());
        assert!(
            input
                .view(PlayerDevice::KeyboardMouse)
                .platform_actions(2)
                .is_none()
        );
        // Saved and loaded, the recording replays the same actions.
        let text = ron::to_string(&recording).unwrap();
        assert!(text.contains("version:5"), "{text}");
        let loaded: InputRecording = ron::from_str(&text).unwrap();
        assert_eq!(loaded, recording);
        let mut replay = Input::default();
        replay.connect_pad_identified(2, PadFamily::Xbox, true, Some(99));
        let mut again = Vec::new();
        for frame in 0..3 {
            loaded.apply(frame, &mut replay);
            again.push((
                map.action_down(&replay, "Jump"),
                map.action_pressed(&replay, "Jump"),
                map.axis(&replay, "MoveRight"),
            ));
            assert!(replay.pad_steam_input(2), "the replay's pad is Steam's too");
            replay.end_frame();
        }
        assert_eq!(again, said);
    }

    #[test]
    fn absent_hardware_reports_absent_and_changes_nothing() {
        let mut input = Input::default();
        input.connect_pad(0, PadFamily::Xbox, true);
        let pad = input.pad(0).unwrap();
        assert_eq!(pad.capabilities(), crate::PadCapabilities::default());
        assert_eq!(pad.motion(), None);
        assert!(!input.set_trigger_effect(
            0,
            true,
            crate::TriggerEffect::Feedback {
                start: 0.2,
                strength: 1.0
            }
        ));
        assert!(!input.haptic_pulse(
            0,
            crate::HapticPulse {
                right: true,
                strength: 1.0,
                seconds: 0.1
            }
        ));
        assert_eq!(input.take_trigger_effects(0), [None, None]);
        assert!(input.take_haptics(0).is_empty());
        // A pad that has them takes them, clamped.
        input.set_pad_capabilities(0, crate::PadCapabilities::from_bits(7));
        input.set_pad_motion(
            0,
            Some(crate::PadMotion {
                gyro: [0.0, 1.0, 0.0],
                accel: [0.0, -9.8, 0.0],
            }),
        );
        assert_eq!(input.pad(0).unwrap().motion().unwrap().gyro[1], 1.0);
        assert!(input.set_trigger_effect(
            0,
            true,
            crate::TriggerEffect::Weapon {
                start: 0.5,
                end: 0.2,
                strength: 2.0
            }
        ));
        assert_eq!(
            input.take_trigger_effects(0),
            [
                None,
                Some(crate::TriggerEffect::Weapon {
                    start: 0.5,
                    end: 0.5,
                    strength: 1.0
                })
            ]
        );
    }
}

//! Real gamepads, read through gilrs into [`Input`], and their rumble.
//!
//! On macOS and iOS, Apple's GameController framework reads the pads it supports first
//! (`apple_pads`, Phase 100A17), with their haptics, adaptive triggers and motion; gilrs has
//! no iOS backend, and on a Mac it keeps the pads GameController does not claim. The two share
//! the slots: gilrs's pads take the slots GameController leaves.
//!
//! On Windows gilrs uses Windows.Gaming.Input, which sees Xbox pads (and everything XInput
//! does, which includes Steam Input's virtual pads) and, through SDL's mapping database, most
//! other HID pads. On Linux it reads evdev, on macOS IOKit. Wherever it has nothing, or cannot
//! start, the engine simply has no pads.
//!
//! Each frame [`GamepadBackend::poll`] drains gilrs's events, so that a button pressed and
//! released between two frames still counts as a press, and then sets every connected pad's
//! state from gilrs's own, so that nothing an event missed (pads there before the game
//! started, a release while the window was in the background) stays wrong for longer than a
//! frame. Values go into [`Input`] raw; the deadzones are applied there, where replays and
//! tests go through the same code.

use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Replay, Ticks};
use gilrs::{Axis, Button, EventType, Gamepad, GamepadId, Gilrs, GilrsBuilder};

use crate::gamepad::{MAX_PADS, PadAxis, PadButton, PadFamily};
use crate::{Input, Rumble};

/// gilrs's buttons for the standard layout's digital buttons. The triggers are read as axes.
const BUTTONS: [(Button, PadButton); 14] = [
    (Button::South, PadButton::South),
    (Button::East, PadButton::East),
    (Button::West, PadButton::West),
    (Button::North, PadButton::North),
    // gilrs calls the bumpers the (first) triggers and the triggers the second ones.
    (Button::LeftTrigger, PadButton::LeftBumper),
    (Button::RightTrigger, PadButton::RightBumper),
    (Button::Select, PadButton::Select),
    (Button::Start, PadButton::Start),
    (Button::LeftThumb, PadButton::LeftStick),
    (Button::RightThumb, PadButton::RightStick),
    (Button::DPadUp, PadButton::DPadUp),
    (Button::DPadDown, PadButton::DPadDown),
    (Button::DPadLeft, PadButton::DPadLeft),
    (Button::DPadRight, PadButton::DPadRight),
];

fn pad_button(button: Button) -> Option<PadButton> {
    BUTTONS.iter().find(|(b, _)| *b == button).map(|(_, p)| *p)
}

fn bit(button: PadButton) -> u32 {
    1 << button.index()
}

/// Reads the machine's gamepads into [`Input`] and plays the rumble games ask for.
pub struct GamepadBackend {
    gilrs: Option<Gilrs>,
    /// The gilrs pad in each slot.
    slots: [Option<GamepadId>; MAX_PADS],
    #[cfg(target_vendor = "apple")]
    apple: crate::apple_pads::ApplePads,
    focused: bool,
    /// The effect playing on each slot, kept alive while it plays (dropping stops it).
    effects: [Option<Effect>; MAX_PADS],
}

impl std::fmt::Debug for GamepadBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GamepadBackend")
            .field("available", &self.available())
            .field("focused", &self.focused)
            .finish()
    }
}

impl Default for GamepadBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl GamepadBackend {
    /// Starts gilrs. A platform it has no backend for, or one where it fails to start, gives a
    /// backend with no pads; that is logged once and is not an error.
    pub fn new() -> Self {
        // The default filters apply gilrs's own per-axis deadzone and jitter filter; the
        // engine applies a radial one in `Input` instead, so it gets raw values.
        let gilrs = match GilrsBuilder::new().with_default_filters(false).build() {
            Ok(gilrs) => Some(gilrs),
            Err(gilrs::Error::NotImplemented(_)) => {
                // iOS: GameController reads the pads there.
                if !cfg!(target_vendor = "apple") {
                    ackee_core::log::info!("gamepads are not supported on this platform");
                }
                None
            }
            Err(error) => {
                ackee_core::log::warn!(%error, "gamepads are unavailable");
                None
            }
        };
        if let Some(gilrs) = &gilrs {
            for (id, pad) in gilrs.gamepads() {
                ackee_core::log::info!(
                    slot = usize::from(id),
                    name = pad.name(),
                    family = ?family(&pad),
                    rumble = pad.is_ff_supported(),
                    "gamepad connected"
                );
            }
        }
        Self {
            gilrs,
            slots: [None; MAX_PADS],
            #[cfg(target_vendor = "apple")]
            apple: crate::apple_pads::ApplePads::new(),
            focused: true,
            effects: Default::default(),
        }
    }

    /// A backend that never has pads, for runs that must not read the machine's.
    pub fn disabled() -> Self {
        Self {
            gilrs: None,
            slots: [None; MAX_PADS],
            #[cfg(target_vendor = "apple")]
            apple: crate::apple_pads::ApplePads::disabled(),
            focused: true,
            effects: Default::default(),
        }
    }

    /// Whether anything reads pads: gilrs started, or (on Apple platforms) GameController is
    /// there.
    pub fn available(&self) -> bool {
        #[cfg(target_vendor = "apple")]
        if self.apple.available() {
            return true;
        }
        self.gilrs.is_some()
    }

    /// Tells the backend whether the window has focus. Without it, pads still connect and
    /// disconnect but press nothing: a game in the background is not played by a pad on the
    /// desk. ([`Input`] releases everything itself when focus goes.)
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// Reads what the pads did since the last call into `input`, at the start of a frame.
    ///
    /// With `live` false (a recorded replay is playing) the events are drained and `input` is
    /// left alone, so that a pad on the desk cannot change a replay.
    pub fn poll(&mut self, input: &mut Input, live: bool) {
        let reading = live && self.focused;
        #[cfg(target_vendor = "apple")]
        if live {
            let gilrs_slots = self.slots;
            self.apple
                .poll(input, reading, |slot| gilrs_slots[slot].is_some());
        }
        let Some(gilrs) = &mut self.gilrs else {
            return;
        };
        let slots = &mut self.slots;
        #[cfg(target_vendor = "apple")]
        let apple = &self.apple;
        // Whether GameController reads this pad, which gilrs then leaves alone.
        let claimed = |_pad: &Gamepad<'_>| {
            #[cfg(target_vendor = "apple")]
            {
                apple.claims(_pad.os_name(), _pad.vendor_id())
            }
            #[cfg(not(target_vendor = "apple"))]
            {
                false
            }
        };
        let taken = |slot: usize| {
            #[cfg(target_vendor = "apple")]
            {
                apple.holds(slot)
            }
            #[cfg(not(target_vendor = "apple"))]
            {
                let _ = slot;
                false
            }
        };
        // Buttons an event set this frame, which the state below must not undo: a tap that
        // was pressed and released in the frame reads released in gilrs's state, correctly,
        // but the press must still be seen.
        let mut touched = [0u32; MAX_PADS];
        while let Some(event) = gilrs.next_event() {
            if !live {
                continue;
            }
            if let EventType::Disconnected = event.event {
                if let Some(slot) = slot_of(slots, event.id) {
                    ackee_core::log::info!(slot, "gamepad disconnected");
                    input.disconnect_pad(slot);
                    slots[slot] = None;
                    self.effects[slot] = None;
                }
                continue;
            }
            let pad = gilrs.gamepad(event.id);
            if claimed(&pad) {
                continue;
            }
            let Some(slot) = assign(slots, event.id, taken) else {
                continue;
            };
            match event.event {
                EventType::Connected => {
                    ackee_core::log::info!(
                        slot,
                        name = pad.name(),
                        family = ?family(&pad),
                        rumble = pad.is_ff_supported(),
                        "gamepad connected"
                    );
                    input.connect_pad_identified(
                        slot,
                        family(&pad),
                        pad.is_ff_supported(),
                        Some(identity(&pad)),
                    );
                }
                EventType::ButtonPressed(button, _) | EventType::ButtonReleased(button, _)
                    if reading =>
                {
                    let Some(button_) = pad_button(button) else {
                        continue;
                    };
                    let down = matches!(event.event, EventType::ButtonPressed(..));
                    if !input.pad(slot).is_some_and(|p| p.connected()) {
                        input.connect_pad_identified(
                            slot,
                            family(&pad),
                            pad.is_ff_supported(),
                            Some(identity(&pad)),
                        );
                    }
                    input.set_pad_button(slot, button_, down);
                    touched[slot] |= bit(button_);
                }
                _ => {}
            }
        }
        if !live {
            return;
        }
        let mut present = [false; MAX_PADS];
        for (id, pad) in gilrs.gamepads() {
            if claimed(&pad) {
                // GameController took it after gilrs did (its list fills in the first frames).
                if let Some(slot) = slot_of(slots, id) {
                    input.disconnect_pad(slot);
                    slots[slot] = None;
                    self.effects[slot] = None;
                }
                continue;
            }
            let Some(slot) = assign(slots, id, taken) else {
                continue;
            };
            present[slot] = true;
            let known = input.pad(slot).expect("slot is in range");
            if !known.connected() || known.family() != family(&pad) {
                input.connect_pad_identified(
                    slot,
                    family(&pad),
                    pad.is_ff_supported(),
                    Some(identity(&pad)),
                );
            }
            if reading {
                sync(input, slot, &pad, touched[slot]);
            }
        }
        for slot in 0..MAX_PADS {
            if slots[slot].is_some() && !present[slot] {
                input.disconnect_pad(slot);
                slots[slot] = None;
                self.effects[slot] = None;
            }
        }
    }

    /// Plays the rumble games asked for this frame, at the end of it. A pad that cannot
    /// rumble, or a platform where gilrs has no force feedback, drops the request.
    pub fn play_rumble(&mut self, input: &mut Input) {
        // GameController's pads play their own, triggers and haptics included.
        #[cfg(target_vendor = "apple")]
        self.apple.play(input);
        for slot in 0..MAX_PADS {
            #[cfg(target_vendor = "apple")]
            if self.apple.holds(slot) {
                continue;
            }
            // gilrs has no trigger effects or HD haptics, and says no pad has them; Steam Input
            // plays them where it runs (Phase 60c).
            input.take_trigger_effects(slot);
            input.take_haptics(slot);
            let Some(rumble) = input.take_rumble(slot) else {
                continue;
            };
            let Some(gilrs) = &mut self.gilrs else {
                continue;
            };
            let Some(id) = self.slots[slot] else {
                continue;
            };
            let Some(pad) = gilrs.connected_gamepad(id) else {
                continue;
            };
            if !pad.is_ff_supported() {
                continue;
            }
            // A new rumble replaces the old one: dropping an effect stops it.
            self.effects[slot] = None;
            if rumble.seconds <= 0.0 || (rumble.strong <= 0.0 && rumble.weak <= 0.0) {
                continue;
            }
            match effect(gilrs, id, rumble) {
                Ok(effect) => {
                    if let Err(error) = effect.play() {
                        ackee_core::log::debug!(%error, slot, "the rumble did not play");
                    }
                    self.effects[slot] = Some(effect);
                }
                Err(error) => ackee_core::log::debug!(%error, slot, "the rumble did not start"),
            }
        }
    }
}

/// The slot a gilrs pad holds.
fn slot_of(slots: &[Option<GamepadId>; MAX_PADS], id: GamepadId) -> Option<usize> {
    slots.iter().position(|s| *s == Some(id))
}

/// The slot a gilrs pad holds, or the first free one, which it then holds; none when every
/// slot is full.
fn assign(
    slots: &mut [Option<GamepadId>; MAX_PADS],
    id: GamepadId,
    taken: impl Fn(usize) -> bool,
) -> Option<usize> {
    if let Some(slot) = slot_of(slots, id) {
        return Some(slot);
    }
    let slot = (0..MAX_PADS).find(|&s| slots[s].is_none() && !taken(s))?;
    slots[slot] = Some(id);
    Some(slot)
}

fn family(pad: &Gamepad<'_>) -> PadFamily {
    PadFamily::recognise(pad.name(), pad.vendor_id())
}

/// Sets a pad's axes and the buttons no event set this frame from gilrs's state.
fn sync(input: &mut Input, slot: usize, pad: &Gamepad<'_>, touched: u32) {
    let trigger = |button: Button| pad.button_data(button).map_or(0.0, |d| d.value());
    let values = [
        (PadAxis::LeftStickX, pad.value(Axis::LeftStickX)),
        (PadAxis::LeftStickY, pad.value(Axis::LeftStickY)),
        (PadAxis::RightStickX, pad.value(Axis::RightStickX)),
        (PadAxis::RightStickY, pad.value(Axis::RightStickY)),
        (PadAxis::LeftTrigger, trigger(Button::LeftTrigger2)),
        (PadAxis::RightTrigger, trigger(Button::RightTrigger2)),
    ];
    for (axis, value) in values {
        let known = input.pad(slot).map_or(0.0, |p| p.raw_axis(axis));
        // Only a change: a value set again would count as the pad being used.
        if value != known {
            input.set_pad_axis(slot, axis, value);
        }
    }
    // A d-pad that is a hat reports as two axes rather than four buttons.
    let (hat_x, hat_y) = (pad.value(Axis::DPadX), pad.value(Axis::DPadY));
    for (button, pad_button) in BUTTONS {
        if touched & bit(pad_button) != 0 {
            continue;
        }
        let hat = match pad_button {
            PadButton::DPadUp => hat_y > 0.5,
            PadButton::DPadDown => hat_y < -0.5,
            PadButton::DPadLeft => hat_x < -0.5,
            PadButton::DPadRight => hat_x > 0.5,
            _ => false,
        };
        let down = pad.is_pressed(button) || hat;
        if input
            .pad(slot)
            .is_some_and(|p| p.button_down(pad_button) != down)
        {
            input.set_pad_button(slot, pad_button, down);
        }
    }
}

fn effect(gilrs: &mut Gilrs, id: GamepadId, rumble: Rumble) -> Result<Effect, gilrs::ff::Error> {
    let play_for = Ticks::from_ms((rumble.seconds * 1000.0).round() as u32);
    let magnitude = |v: f32| (v.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16;
    let scheduling = Replay {
        play_for,
        ..Default::default()
    };
    EffectBuilder::new()
        .add_effect(BaseEffect {
            kind: BaseEffectType::Strong {
                magnitude: magnitude(rumble.strong),
            },
            scheduling,
            envelope: Default::default(),
        })
        .add_effect(BaseEffect {
            kind: BaseEffectType::Weak {
                magnitude: magnitude(rumble.weak),
            },
            scheduling,
            envelope: Default::default(),
        })
        .gamepads(&[id])
        .finish(gilrs)
}

/// Which pad this is across a disconnect (Phase 60a): its UUID, folded to 64 bits. Two of the
/// same model may share one; the same slot then decides.
fn identity(pad: &Gamepad<'_>) -> u64 {
    let uuid = pad.uuid();
    let (high, low) = uuid.split_at(8);
    u64::from_le_bytes(high.try_into().expect("8 bytes"))
        ^ u64::from_le_bytes(low.try_into().expect("8 bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_digital_button_has_one_gilrs_button() {
        for button in PadButton::ALL {
            let count = BUTTONS.iter().filter(|(_, p)| *p == button).count();
            let expected = usize::from(button.trigger_axis().is_none());
            assert_eq!(count, expected, "{button:?}");
        }
        assert_eq!(pad_button(Button::LeftTrigger), Some(PadButton::LeftBumper));
        assert_eq!(pad_button(Button::LeftTrigger2), None, "triggers are axes");
    }

    /// Starts gilrs on this machine and reads its pads for a moment (`--ignored`: it touches
    /// the real devices). Whatever is plugged in is printed.
    #[test]
    #[ignore]
    fn the_machines_pads_can_be_read() {
        let mut backend = GamepadBackend::new();
        let mut input = Input::default();
        for _ in 0..30 {
            backend.poll(&mut input, true);
            backend.play_rumble(&mut input);
            input.end_frame();
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        println!(
            "gilrs available: {}, pads: {}, family: {:?}",
            backend.available(),
            input.pad_count(),
            input.pad_family()
        );
    }

    #[test]
    fn a_disabled_backend_leaves_input_alone() {
        let mut backend = GamepadBackend::disabled();
        let mut input = Input::default();
        backend.poll(&mut input, true);
        input.connect_pad(0, PadFamily::Xbox, true);
        input.rumble(0, 1.0, 1.0, 1.0);
        backend.play_rumble(&mut input);
        assert_eq!(input.pad_count(), 1);
        assert!(!backend.available());
    }
}

//! Gamepads (ABI 1.17): buttons, axes and sticks, rumble, the device the player last touched,
//! binding names for button prompts, and the mouse wheel.
//!
//! Every pad is read through one layout, named by where a button is: [`PadButton::South`] is A
//! on an Xbox pad, cross on a PlayStation one and B on a Nintendo one. Ask
//! [`Context::pad_family`] which labels to draw.
//!
//! On an engine older than 1.17 every call answers as if no pad were connected.

use ackee_script_api::*;
use glam::Vec2;

use crate::Context;

/// Which pad a call reads: [`Pad::PLAYER`], the one used last, or one by its slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Pad(u32);

impl Pad {
    /// The player's pad: whichever pad was used last (a button pressed, a stick pushed well
    /// over, a trigger pulled). What a single-player game reads.
    pub const PLAYER: Pad = Pad(ACKEE_PAD_PLAYER);

    /// A pad by its slot, 0 to 7, which it keeps while it stays connected: what local
    /// multiplayer reads.
    pub const fn slot(slot: u32) -> Pad {
        Pad(slot + 1)
    }

    /// The number the ABI calls it.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// A pad button, by position.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadButton {
    /// A on Xbox, cross on PlayStation, B on Nintendo.
    South = ACKEE_PAD_BUTTON_SOUTH,
    /// B on Xbox, circle on PlayStation, A on Nintendo.
    East = ACKEE_PAD_BUTTON_EAST,
    /// X on Xbox, square on PlayStation, Y on Nintendo.
    West = ACKEE_PAD_BUTTON_WEST,
    /// Y on Xbox, triangle on PlayStation, X on Nintendo.
    North = ACKEE_PAD_BUTTON_NORTH,
    LeftBumper = ACKEE_PAD_BUTTON_LEFT_BUMPER,
    RightBumper = ACKEE_PAD_BUTTON_RIGHT_BUMPER,
    /// The left trigger pulled past the trigger threshold.
    LeftTrigger = ACKEE_PAD_BUTTON_LEFT_TRIGGER,
    RightTrigger = ACKEE_PAD_BUTTON_RIGHT_TRIGGER,
    /// View or Back, Share or Create, minus.
    Select = ACKEE_PAD_BUTTON_SELECT,
    /// Menu or Start, Options, plus.
    Start = ACKEE_PAD_BUTTON_START,
    /// Clicking the left stick.
    LeftStick = ACKEE_PAD_BUTTON_LEFT_STICK,
    RightStick = ACKEE_PAD_BUTTON_RIGHT_STICK,
    DPadUp = ACKEE_PAD_BUTTON_DPAD_UP,
    DPadDown = ACKEE_PAD_BUTTON_DPAD_DOWN,
    DPadLeft = ACKEE_PAD_BUTTON_DPAD_LEFT,
    DPadRight = ACKEE_PAD_BUTTON_DPAD_RIGHT,
}

/// An analog axis: sticks from -1 to 1 with up and right positive, triggers from 0 to 1.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadAxis {
    LeftX = ACKEE_PAD_AXIS_LEFT_X,
    LeftY = ACKEE_PAD_AXIS_LEFT_Y,
    RightX = ACKEE_PAD_AXIS_RIGHT_X,
    RightY = ACKEE_PAD_AXIS_RIGHT_Y,
    LeftTrigger = ACKEE_PAD_AXIS_LEFT_TRIGGER,
    RightTrigger = ACKEE_PAD_AXIS_RIGHT_TRIGGER,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadStick {
    Left = ACKEE_PAD_STICK_LEFT,
    Right = ACKEE_PAD_STICK_RIGHT,
}

/// Whose labels a pad's buttons carry, for button prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadFamily {
    /// Nobody recognised it; Xbox-style prompts suit most PC pads.
    Generic,
    /// An Xbox pad, anything XInput, and every pad Steam Input hands a game.
    Xbox,
    PlayStation,
    Nintendo,
    /// A Steam Controller or the Steam Deck's own controls, through Steam Input (ABI 1.41).
    Steam,
}

impl PadFamily {
    /// From the ABI's `ACKEE_PAD_FAMILY_*` code; `None` for no pad or a code this SDK does not
    /// know.
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            ACKEE_PAD_FAMILY_XBOX => Some(Self::Xbox),
            ACKEE_PAD_FAMILY_PLAYSTATION => Some(Self::PlayStation),
            ACKEE_PAD_FAMILY_NINTENDO => Some(Self::Nintendo),
            ACKEE_PAD_FAMILY_GENERIC => Some(Self::Generic),
            ACKEE_PAD_FAMILY_STEAM => Some(Self::Steam),
            _ => None,
        }
    }
}

/// What the player last touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InputDevice {
    #[default]
    KeyboardMouse,
    Gamepad,
    /// A finger on the screen (ABI 1.54).
    Touch,
}

impl InputDevice {
    fn raw(self) -> u32 {
        match self {
            Self::KeyboardMouse => ACKEE_INPUT_DEVICE_KEYBOARD_MOUSE,
            Self::Gamepad => ACKEE_INPUT_DEVICE_GAMEPAD,
            Self::Touch => ACKEE_INPUT_DEVICE_TOUCH,
        }
    }
}

impl Context<'_> {
    /// Whether the host has the gamepad calls; an older one has none of them in its table.
    fn has_pads(&self) -> bool {
        self.api().abi_minor >= ACKEE_GAMEPAD_MINOR
    }

    /// How many pads are connected.
    pub fn pad_count(&self) -> u32 {
        if !self.has_pads() {
            return 0;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().pad_count)(self.raw.host) }
    }

    /// Is the pad connected? For [`Pad::PLAYER`]: is there a pad at all.
    pub fn pad_connected(&self, pad: Pad) -> bool {
        // SAFETY: no pointers.
        self.has_pads() && unsafe { (self.api().pad_connected)(self.raw.host, pad.0) }
    }

    /// Is the button held?
    pub fn pad_down(&self, pad: Pad, button: PadButton) -> bool {
        // SAFETY: no pointers.
        self.has_pads()
            && unsafe { (self.api().pad_button_down)(self.raw.host, pad.0, button as u32) }
    }

    /// Was the button pressed this frame? A tap between two frames still counts.
    pub fn pad_pressed(&self, pad: Pad, button: PadButton) -> bool {
        // SAFETY: no pointers.
        self.has_pads()
            && unsafe { (self.api().pad_button_pressed)(self.raw.host, pad.0, button as u32) }
    }

    /// Was the button released this frame?
    pub fn pad_released(&self, pad: Pad, button: PadButton) -> bool {
        // SAFETY: no pointers.
        self.has_pads()
            && unsafe { (self.api().pad_button_released)(self.raw.host, pad.0, button as u32) }
    }

    /// An axis with the deadzones applied (zero without a pad).
    pub fn pad_axis(&self, pad: Pad, axis: PadAxis) -> f32 {
        if !self.has_pads() {
            return 0.0;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().pad_axis)(self.raw.host, pad.0, axis as u32) }
    }

    /// A stick as a vector: the radial deadzone applied, length 0 to 1, up and right
    /// positive, and **no response curve**, so that a game shapes its own look and aim.
    pub fn pad_stick(&self, pad: Pad, stick: PadStick) -> Vec2 {
        if !self.has_pads() {
            return Vec2::ZERO;
        }
        let mut out = AckeeVec2 { x: 0.0, y: 0.0 };
        // SAFETY: `out` is writable.
        unsafe { (self.api().pad_stick)(self.raw.host, pad.0, stick as u32, &mut out) };
        Vec2::new(out.x, out.y)
    }

    /// Whose labels the pad's buttons carry; `None` without a pad.
    pub fn pad_family(&self, pad: Pad) -> Option<PadFamily> {
        if !self.has_pads() {
            return None;
        }
        // SAFETY: no pointers.
        PadFamily::from_code(unsafe { (self.api().pad_family)(self.raw.host, pad.0) })
    }

    /// Rumbles the pad: the heavy, low-frequency motor and the light, high-frequency one from
    /// 0 to 1 for `seconds`. Replaces what it was doing; zeroes stop it. False when there is no
    /// such pad. A pad without motors, a replay and a headless run accept it and feel nothing.
    pub fn rumble(&mut self, pad: Pad, strong: f32, weak: f32, seconds: f32) -> bool {
        // SAFETY: no pointers.
        self.has_pads()
            && unsafe { (self.api().pad_rumble)(self.raw.host, pad.0, strong, weak, seconds) }
    }

    /// Sets the deadzones every pad is read with: the sticks' radial deadzone (default 0.15)
    /// and how far a trigger is pulled to count as a button (default 0.3).
    pub fn set_pad_deadzones(&mut self, stick_deadzone: f32, trigger_threshold: f32) {
        if self.has_pads() {
            // SAFETY: no pointers.
            unsafe {
                (self.api().pad_set_deadzones)(self.raw.host, stick_deadzone, trigger_threshold)
            };
        }
    }

    /// What the player last touched, for switching button prompts. The keyboard and mouse on
    /// an engine without pads.
    pub fn last_input_device(&self) -> InputDevice {
        if !self.has_pads() {
            return InputDevice::KeyboardMouse;
        }
        // SAFETY: no pointers.
        match unsafe { (self.api().last_input_device)(self.raw.host) } {
            ACKEE_INPUT_DEVICE_GAMEPAD => InputDevice::Gamepad,
            ACKEE_INPUT_DEVICE_TOUCH => InputDevice::Touch,
            _ => InputDevice::KeyboardMouse,
        }
    }

    /// How far the mouse wheel turned this frame, in lines (notches): `y` positive for the wheel
    /// turned away from the player, `x` positive for right. A touchpad's pixel scrolling comes
    /// as fractions of a line. Zero on an engine older than 1.17.
    pub fn mouse_wheel(&self) -> Vec2 {
        if !self.has_pads() {
            return Vec2::ZERO;
        }
        let mut out = AckeeVec2 { x: 0.0, y: 0.0 };
        // SAFETY: `out` is writable.
        unsafe { (self.api().mouse_wheel)(self.raw.host, &mut out) };
        Vec2::new(out.x, out.y)
    }

    /// The names of what the project's input map binds an action or axis to on a device, in
    /// the map's order, for button prompts: key codes (`Space`, `KeyE`), mouse buttons
    /// (`MouseLeft`), pad buttons (`PadSouth`), pad axis directions (`PadRightTrigger`,
    /// `PadLeftStickUp`) and sticks (`PadLeftStick`).
    pub fn binding_names(&self, name: &str, device: InputDevice) -> Vec<String> {
        let mut names = Vec::new();
        if !self.has_pads() {
            return names;
        }
        let mut buffer = [0u8; 64];
        for index in 0.. {
            // SAFETY: `name` is valid for its length and `buffer` writable for its length.
            let length = unsafe {
                (self.api().input_binding_name)(
                    self.raw.host,
                    name.as_ptr().cast(),
                    name.len(),
                    device.raw(),
                    index,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                )
            };
            if length == 0 {
                break;
            }
            let mut bytes = buffer[..length.min(buffer.len())].to_vec();
            if length > buffer.len() {
                bytes = vec![0u8; length];
                // SAFETY: as above, with a buffer as long as the name.
                unsafe {
                    (self.api().input_binding_name)(
                        self.raw.host,
                        name.as_ptr().cast(),
                        name.len(),
                        device.raw(),
                        index,
                        bytes.as_mut_ptr().cast(),
                        bytes.len(),
                    )
                };
            }
            names.push(String::from_utf8_lossy(&bytes).into_owned());
        }
        names
    }
}

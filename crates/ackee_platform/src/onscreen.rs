//! On-screen controls (Phase 100A15): virtual sticks, buttons and swipe areas a touch game
//! draws over its view, bound to input actions like any other device.
//!
//! Each control owns the finger that touched down inside it until that finger lifts, so a
//! thumb that drifts off the stick keeps steering and a second thumb on a button does not
//! take the stick. A stick's value goes through [`crate::radial_deadzone`] with the
//! deadzone a gamepad stick has, so an action bound to a stick axis reads the same from a
//! virtual stick as from a pad. Where a control sits comes from the game's UI layout (ABI
//! 1.51's layouts, inside a safe zone); the player can change its opacity, size and place.

use ackee_core::math::Vec2;

use crate::gamepad::{PadAxis, PadButton, PadStick};
use crate::touch::Touches;

/// Where a stick's centre is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StickMode {
    /// Always at the centre of its area.
    Fixed,
    /// Where the thumb touches down, anywhere in its area.
    Floating,
}

/// A rectangle in pixels: x, y, width, height.
pub type Rect = [f32; 4];

fn contains(rect: Rect, point: Vec2) -> bool {
    point.x >= rect[0]
        && point.y >= rect[1]
        && point.x < rect[0] + rect[2]
        && point.y < rect[1] + rect[3]
}

/// What the player can change about a control.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlLook {
    /// 0 to 1.
    pub opacity: f32,
    /// A multiplier on the layout's size.
    pub size: f32,
    /// Moved from the layout's place, in UI units.
    pub offset: Vec2,
}

impl Default for ControlLook {
    fn default() -> Self {
        Self {
            opacity: 0.6,
            size: 1.0,
            offset: Vec2::ZERO,
        }
    }
}

/// A virtual stick.
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualStick {
    /// Where a touch takes the stick.
    pub area: Rect,
    pub mode: StickMode,
    /// How far, in pixels, the thumb moves for a full push.
    pub radius: f32,
    /// The share of the radius that reads as nothing, as a pad stick's inner deadzone.
    pub deadzone: f32,
    finger: Option<u64>,
    centre: Vec2,
    value: Vec2,
}

impl VirtualStick {
    pub fn new(area: Rect, mode: StickMode, radius: f32) -> Self {
        Self {
            area,
            mode,
            radius,
            deadzone: 0.15,
            finger: None,
            centre: Vec2::new(area[0] + area[2] * 0.5, area[1] + area[3] * 0.5),
            value: Vec2::ZERO,
        }
    }

    /// The stick's value, -1 to 1 on each axis, y down as on screen.
    pub fn value(&self) -> Vec2 {
        self.value
    }

    /// Where the stick's base is drawn.
    pub fn centre(&self) -> Vec2 {
        self.centre
    }

    pub fn held(&self) -> bool {
        self.finger.is_some()
    }

    pub fn update(&mut self, touches: &Touches, claimed: &mut Vec<u64>) {
        if let Some(id) = self.finger
            && !touches.iter().any(|t| t.id == id)
        {
            self.finger = None;
        }
        if self.finger.is_none() {
            let fixed = Vec2::new(
                self.area[0] + self.area[2] * 0.5,
                self.area[1] + self.area[3] * 0.5,
            );
            self.centre = fixed;
            if let Some(touch) = touches.iter().find(|t| {
                touches.started().contains(&t.id)
                    && !claimed.contains(&t.id)
                    && contains(self.area, t.start)
            }) {
                self.finger = Some(touch.id);
                if self.mode == StickMode::Floating {
                    self.centre = touch.start;
                }
            }
        }
        self.value = match self
            .finger
            .and_then(|id| touches.iter().find(|t| t.id == id))
        {
            Some(touch) => {
                claimed.push(touch.id);
                let raw = (touch.position - self.centre) / self.radius.max(1.0);
                let raw = if raw.length() > 1.0 {
                    raw.normalize()
                } else {
                    raw
                };
                crate::radial_deadzone(raw, self.deadzone, 1.0)
            }
            None => Vec2::ZERO,
        };
    }
}

/// A virtual button.
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualButton {
    pub area: Rect,
    finger: Option<u64>,
    pressed: bool,
    released: bool,
}

impl VirtualButton {
    pub fn new(area: Rect) -> Self {
        Self {
            area,
            finger: None,
            pressed: false,
            released: false,
        }
    }

    pub fn down(&self) -> bool {
        self.finger.is_some()
    }
    pub fn pressed(&self) -> bool {
        self.pressed
    }
    pub fn released(&self) -> bool {
        self.released
    }

    pub fn update(&mut self, touches: &Touches, claimed: &mut Vec<u64>) {
        self.pressed = false;
        self.released = false;
        if let Some(id) = self.finger {
            if touches.iter().any(|t| t.id == id) {
                claimed.push(id);
            } else {
                self.finger = None;
                self.released = true;
            }
        }
        if self.finger.is_none()
            && let Some(touch) = touches.iter().find(|t| {
                touches.started().contains(&t.id)
                    && !claimed.contains(&t.id)
                    && contains(self.area, t.start)
            })
        {
            self.finger = Some(touch.id);
            self.pressed = true;
            claimed.push(touch.id);
        }
    }
}

/// An area that reads a finger's drag as a look or aim delta, in pixels this frame.
#[derive(Debug, Clone, PartialEq)]
pub struct SwipeArea {
    pub area: Rect,
    finger: Option<u64>,
    last: Vec2,
    delta: Vec2,
}

impl SwipeArea {
    pub fn new(area: Rect) -> Self {
        Self {
            area,
            finger: None,
            last: Vec2::ZERO,
            delta: Vec2::ZERO,
        }
    }

    pub fn delta(&self) -> Vec2 {
        self.delta
    }

    pub fn update(&mut self, touches: &Touches, claimed: &mut Vec<u64>) {
        self.delta = Vec2::ZERO;
        match self
            .finger
            .and_then(|id| touches.iter().find(|t| t.id == id))
        {
            Some(touch) => {
                self.delta = touch.position - self.last;
                self.last = touch.position;
                claimed.push(touch.id);
            }
            None => {
                self.finger = None;
                if let Some(touch) = touches.iter().find(|t| {
                    touches.started().contains(&t.id)
                        && !claimed.contains(&t.id)
                        && contains(self.area, t.start)
                }) {
                    self.finger = Some(touch.id);
                    self.last = touch.position;
                    claimed.push(touch.id);
                }
            }
        }
    }
}

/// What the on-screen controls hold this frame, as a pad would: the overlay the input map's
/// pad bindings read beside the player's pad, so a game written for a pad is played by touch
/// through its own action map.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TouchPad {
    buttons: Vec<PadButton>,
    previous_buttons: Vec<PadButton>,
    axes: [f32; 6],
    previous_axes: [f32; 6],
}

impl TouchPad {
    pub fn button_down(&self, button: PadButton) -> bool {
        self.buttons.contains(&button)
    }

    pub fn button_pressed(&self, button: PadButton) -> bool {
        self.button_down(button) && !self.previous_buttons.contains(&button)
    }

    /// A stick axis (up and right positive) or a trigger.
    pub fn axis(&self, axis: PadAxis) -> f32 {
        self.axes[axis.index() as usize]
    }

    pub fn previous_axis(&self, axis: PadAxis) -> f32 {
        self.previous_axes[axis.index() as usize]
    }

    /// The frame is over: what is held now is what was held for the next frame's presses.
    pub(crate) fn end_frame(&mut self) {
        self.previous_buttons.clone_from(&self.buttons);
        self.previous_axes = self.axes;
    }
}

/// A game's on-screen controls and the pad inputs they stand for.
///
/// Each frame ([`crate::Input::advance_touch`]) the controls read the fingers, in order (the
/// sticks first, then the buttons, then the swipe areas, each keeping the fingers it took),
/// and write a [`TouchPad`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TouchControls {
    pub sticks: Vec<(VirtualStick, PadStick)>,
    pub buttons: Vec<(VirtualButton, PadButton)>,
    /// Look or aim areas, which a game reads itself ([`SwipeArea::delta`]).
    pub swipes: Vec<SwipeArea>,
}

impl TouchControls {
    pub(crate) fn update(&mut self, touches: &Touches, pad: &mut TouchPad) {
        let mut claimed = Vec::new();
        pad.axes = [0.0; 6];
        pad.buttons.clear();
        for (stick, which) in &mut self.sticks {
            stick.update(touches, &mut claimed);
            let (x, y) = which.axes();
            let value = stick.value();
            pad.axes[x.index() as usize] += value.x;
            // The screen's y runs down; a pad's runs up.
            pad.axes[y.index() as usize] -= value.y;
        }
        for (button, which) in &mut self.buttons {
            button.update(touches, &mut claimed);
            if button.down() && !pad.buttons.contains(which) {
                pad.buttons.push(*which);
            }
        }
        for swipe in &mut self.swipes {
            swipe.update(touches, &mut claimed);
        }
        for axis in &mut pad.axes {
            *axis = axis.clamp(-1.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch::TouchPhase::*;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    #[test]
    fn a_virtual_stick_reads_as_a_pad_stick_does() {
        let mut touches = Touches::default();
        let mut stick = VirtualStick::new([0.0, 400.0, 200.0, 200.0], StickMode::Fixed, 80.0);
        // Centre (100, 500). Push right and up by 60 and 20 pixels.
        touches.handle(1, Started, v(100.0, 500.0), None);
        stick.update(&touches, &mut Vec::new());
        assert!(stick.held());
        assert_eq!(stick.value(), Vec2::ZERO);
        touches.end_frame();
        touches.handle(1, Moved, v(160.0, 480.0), None);
        stick.update(&touches, &mut Vec::new());
        let raw = v(60.0, -20.0) / 80.0;
        assert_eq!(stick.value(), crate::radial_deadzone(raw, 0.15, 1.0));
        // Past the rim it reads a full push, as a pad stick at its edge does.
        touches.handle(1, Moved, v(400.0, 500.0), None);
        stick.update(&touches, &mut Vec::new());
        assert!((stick.value() - v(1.0, 0.0)).length() < 1e-6);
        // Lifted: nothing.
        touches.handle(1, Ended, v(400.0, 500.0), None);
        stick.update(&touches, &mut Vec::new());
        assert!(!stick.held());
        assert_eq!(stick.value(), Vec2::ZERO);
    }

    #[test]
    fn a_floating_stick_centres_where_the_thumb_lands() {
        let mut touches = Touches::default();
        let mut stick = VirtualStick::new([0.0, 0.0, 400.0, 400.0], StickMode::Floating, 50.0);
        touches.handle(1, Started, v(300.0, 300.0), None);
        stick.update(&touches, &mut Vec::new());
        assert_eq!(stick.centre(), v(300.0, 300.0));
        assert_eq!(stick.value(), Vec2::ZERO);
    }

    #[test]
    fn each_control_keeps_its_own_finger() {
        let mut touches = Touches::default();
        let mut stick = VirtualStick::new([0.0, 0.0, 200.0, 200.0], StickMode::Fixed, 50.0);
        let mut button = VirtualButton::new([300.0, 0.0, 100.0, 100.0]);
        let mut look = SwipeArea::new([200.0, 100.0, 400.0, 400.0]);
        let frame = |touches: &mut Touches,
                     stick: &mut VirtualStick,
                     button: &mut VirtualButton,
                     look: &mut SwipeArea| {
            let mut claimed = Vec::new();
            stick.update(touches, &mut claimed);
            button.update(touches, &mut claimed);
            look.update(touches, &mut claimed);
            touches.end_frame();
        };
        touches.handle(1, Started, v(100.0, 100.0), None);
        touches.handle(2, Started, v(350.0, 50.0), None);
        touches.handle(3, Started, v(400.0, 300.0), None);
        frame(&mut touches, &mut stick, &mut button, &mut look);
        assert!(stick.held() && button.down());
        // The stick's thumb drifts over the button: still the stick's.
        touches.handle(1, Moved, v(340.0, 60.0), None);
        touches.handle(3, Moved, v(410.0, 305.0), None);
        let mut claimed = Vec::new();
        stick.update(&touches, &mut claimed);
        button.update(&touches, &mut claimed);
        look.update(&touches, &mut claimed);
        assert!(!button.pressed(), "pressed only once, by its own finger");
        assert!(stick.value().x > 0.9);
        assert_eq!(look.delta(), v(10.0, 5.0));
        touches.end_frame();
        touches.handle(2, Ended, v(350.0, 50.0), None);
        button.update(&touches, &mut Vec::new());
        assert!(button.released() && !button.down());
    }
}

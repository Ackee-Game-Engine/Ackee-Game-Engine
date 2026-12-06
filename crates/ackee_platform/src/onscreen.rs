//! On-screen controls (Phase 100A15): virtual sticks, buttons and swipe areas a touch game
//! draws over its view, bound to input actions like any other device.
//!
//! Each control owns the finger that touched down inside it until that finger lifts, so a
//! thumb that drifts off the stick keeps steering and a second thumb on a button does not
//! take the stick. A stick's value goes through [`crate::radial_deadzone`] with the
//! deadzone a gamepad stick has, so an action bound to a stick axis reads the same from a
//! virtual stick as from a pad.
//!
//! A game declares its controls in its input map ([`TouchLayout`], the map's `touch_controls`):
//! each is anchored to a corner, an edge or the middle of the screen's safe area and sized in
//! UI units, so it stays clear of the notch, the rounded corners and the home indicator at
//! any size and orientation. The engine places them each frame ([`TouchControls::lay_out`])
//! and draws them over the game while the player is playing by touch
//! ([`TouchControls::visible`]).

use ackee_core::math::Vec2;
use serde::{Deserialize, Serialize};

use crate::gamepad::{InputDevice, PadAxis, PadButton, PadStick};
use crate::touch::Touches;

/// Where a stick's centre is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StickMode {
    /// Always at the centre of its area.
    Fixed,
    /// Where the thumb touches down, anywhere in its area.
    #[default]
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

/// What the player changed of the controls an input map declares (Phase 100A15): how opaque
/// they are, how big, and where each one sits.
///
/// They are kept in the player's settings ([`PlayerControls::from_settings`]), under names an
/// options screen sets with the settings calls it already has (ABI 1.13), so they outlive every
/// save and come back on the next run:
///
/// | Setting | |
/// |---|---|
/// | `touch.opacity` | 0 to 1; left unset, the layout's |
/// | `touch.size` | a multiplier on every control's size, 0.5 to 2; 1 left unset |
/// | `touch.arrange` | 1 while the player drags the controls into place, 0 to play |
/// | `touch.stick<n>.x`, `.y` | how far the n-th stick is moved from its place, in UI units |
/// | `touch.button<n>.x`, `.y` | the same for the n-th button |
///
/// While `touch.arrange` is 1 a finger that lands on a control moves it instead of pressing
/// it, and the engine writes where it was put back to the settings.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerControls {
    pub opacity: Option<f32>,
    pub size: f32,
    pub arrange: bool,
    /// Each stick's offset from its declared place, in UI units, in the layout's order.
    pub sticks: Vec<Vec2>,
    /// Each button's, the same.
    pub buttons: Vec<Vec2>,
}

impl Default for PlayerControls {
    fn default() -> Self {
        Self {
            opacity: None,
            size: 1.0,
            arrange: false,
            sticks: Vec::new(),
            buttons: Vec::new(),
        }
    }
}

impl PlayerControls {
    pub const OPACITY: &'static str = "touch.opacity";
    pub const SIZE: &'static str = "touch.size";
    pub const ARRANGE: &'static str = "touch.arrange";
    /// The smallest and largest `touch.size`.
    pub const SIZES: (f32, f32) = (0.5, 2.0);

    /// The names of a control's offset: `touch.stick0.x` and `touch.stick0.y`.
    pub fn offset_names(kind: ControlKind, index: usize) -> [String; 2] {
        let kind = match kind {
            ControlKind::Stick => "stick",
            ControlKind::Button => "button",
        };
        [
            format!("touch.{kind}{index}.x"),
            format!("touch.{kind}{index}.y"),
        ]
    }

    /// What the player's settings say, for a layout of `sticks` sticks and `buttons` buttons;
    /// `setting` reads one by name.
    pub fn from_settings(
        setting: impl Fn(&str) -> Option<f64>,
        sticks: usize,
        buttons: usize,
    ) -> Self {
        let finite = |name: &str| setting(name).filter(|value| value.is_finite());
        let offset = |kind, index| {
            let [x, y] = Self::offset_names(kind, index);
            Vec2::new(
                finite(&x).unwrap_or(0.0) as f32,
                finite(&y).unwrap_or(0.0) as f32,
            )
        };
        Self {
            opacity: finite(Self::OPACITY).map(|value| (value as f32).clamp(0.0, 1.0)),
            size: finite(Self::SIZE).map_or(1.0, |value| {
                (value as f32).clamp(Self::SIZES.0, Self::SIZES.1)
            }),
            arrange: finite(Self::ARRANGE).is_some_and(|value| value != 0.0),
            sticks: (0..sticks).map(|i| offset(ControlKind::Stick, i)).collect(),
            buttons: (0..buttons)
                .map(|i| offset(ControlKind::Button, i))
                .collect(),
        }
    }

    /// The offsets to write back to the settings, by name.
    pub fn offset_settings(&self) -> Vec<(String, f64)> {
        let mut out = Vec::new();
        for (kind, offsets) in [
            (ControlKind::Stick, &self.sticks),
            (ControlKind::Button, &self.buttons),
        ] {
            for (index, offset) in offsets.iter().enumerate() {
                let [x, y] = Self::offset_names(kind, index);
                out.push((x, f64::from(offset.x)));
                out.push((y, f64::from(offset.y)));
            }
        }
        out
    }

    fn offset(&self, kind: ControlKind, index: usize) -> Vec2 {
        let offsets = match kind {
            ControlKind::Stick => &self.sticks,
            ControlKind::Button => &self.buttons,
        };
        offsets.get(index).copied().unwrap_or(Vec2::ZERO)
    }

    fn offset_mut(&mut self, kind: ControlKind, index: usize) -> &mut Vec2 {
        let offsets = match kind {
            ControlKind::Stick => &mut self.sticks,
            ControlKind::Button => &mut self.buttons,
        };
        if offsets.len() <= index {
            offsets.resize(index + 1, Vec2::ZERO);
        }
        &mut offsets[index]
    }
}

/// A stick or a button, as the player moves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    Stick,
    Button,
}

/// A control the player is dragging into place: which, with which finger, and where it was
/// when the finger landed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Arranging {
    kind: ControlKind,
    index: usize,
    finger: u64,
    from: Vec2,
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
    /// What the input map declared, which places the controls and draws them; `None` for
    /// controls a game built itself, which stay where it put them.
    pub layout: Option<TouchLayout>,
    /// What the player changed of the declared controls.
    pub player: PlayerControls,
    /// The control a finger is moving while the player arranges them.
    arranging: Option<Arranging>,
    /// Whether the player moved a control since [`TouchControls::take_moved`] last asked.
    moved: bool,
    /// The pixels in a UI unit at the last layout.
    unit: f32,
}

impl TouchControls {
    /// Controls a game built itself, which stay where it put them.
    pub fn custom(
        sticks: Vec<(VirtualStick, PadStick)>,
        buttons: Vec<(VirtualButton, PadButton)>,
        swipes: Vec<SwipeArea>,
    ) -> Self {
        Self {
            sticks,
            buttons,
            swipes,
            ..Self::default()
        }
    }

    /// The controls an input map declares, in its order; [`TouchControls::lay_out`] places
    /// them.
    pub fn from_layout(layout: TouchLayout) -> Self {
        Self {
            sticks: layout
                .sticks
                .iter()
                .map(|desc| (VirtualStick::new([0.0; 4], desc.mode, 1.0), desc.stick))
                .collect(),
            buttons: layout
                .buttons
                .iter()
                .map(|desc| (VirtualButton::new([0.0; 4]), desc.button))
                .collect(),
            swipes: layout
                .swipes
                .iter()
                .map(|_| SwipeArea::new([0.0; 4]))
                .collect(),
            layout: Some(layout),
            ..Self::default()
        }
    }

    /// Places the declared controls on a screen `screen` pixels across and down, inside its
    /// `safe_area` (insets in pixels: left, top, right, bottom), at `pixels_per_unit` pixels a
    /// UI unit. A control a finger holds keeps it.
    pub fn lay_out(&mut self, screen: Vec2, safe_area: [f32; 4], pixels_per_unit: f32) {
        let Some(layout) = &self.layout else {
            return;
        };
        let unit = pixels_per_unit.max(f32::EPSILON);
        let frame = SafeFrame {
            screen: screen / unit,
            insets: safe_area.map(|inset| inset / unit),
        };
        self.unit = unit;
        let to_pixels = |rect: Rect| rect.map(|v| v * unit);
        let player = &self.player;
        let size = player.size;
        for (index, ((stick, _), desc)) in self.sticks.iter_mut().zip(&layout.sticks).enumerate() {
            let offset = player.offset(ControlKind::Stick, index);
            stick.area = to_pixels(frame.adjust(frame.place(&desc.place), size, offset));
            stick.radius = desc.radius() * size * unit;
        }
        for (index, ((button, _), desc)) in self.buttons.iter_mut().zip(&layout.buttons).enumerate()
        {
            let offset = player.offset(ControlKind::Button, index);
            button.area = to_pixels(frame.adjust(frame.place(&desc.place), size, offset));
        }
        for (swipe, desc) in self.swipes.iter_mut().zip(&layout.swipes) {
            swipe.area = to_pixels(frame.place(desc));
        }
    }

    /// Whether the controls are on the screen: declared ones as their layout's
    /// [`ShowControls`] says, given the player's last device and whether this is a touch
    /// device (a phone or a tablet); a game's own ones always.
    pub fn visible(&self, last_device: InputDevice, touch_device: bool) -> bool {
        if self.player.arrange && self.layout.is_some() {
            return true;
        }
        match self.layout.as_ref().map(|layout| layout.show) {
            None | Some(ShowControls::Always) => true,
            Some(ShowControls::Never) => false,
            Some(ShowControls::Auto) => match last_device {
                InputDevice::Touch => true,
                InputDevice::Gamepad => false,
                InputDevice::KeyboardMouse => touch_device,
            },
        }
    }

    /// How opaque the declared controls are drawn: the player's choice, else the layout's.
    pub fn opacity(&self) -> f32 {
        self.player
            .opacity
            .or(self.layout.as_ref().map(|layout| layout.opacity))
            .unwrap_or(ControlLook::default().opacity)
            .clamp(0.0, 1.0)
    }

    /// Whether the player is arranging the controls (`touch.arrange`).
    pub fn arranging(&self) -> bool {
        self.player.arrange && self.layout.is_some()
    }

    /// Whether the player moved a control since the last call: the engine then writes
    /// [`PlayerControls::offset_settings`] back to the player's settings.
    pub fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.moved)
    }

    /// While the player arranges the controls: a finger that lands on one carries it, and
    /// nothing is pressed.
    fn arrange(&mut self, touches: &Touches) {
        if let Some(held) = self.arranging
            && !touches.iter().any(|touch| touch.id == held.finger)
        {
            self.arranging = None;
        }
        if self.arranging.is_none()
            && let Some(touch) = touches
                .iter()
                .find(|touch| touches.started().contains(&touch.id))
        {
            let hit = self
                .sticks
                .iter()
                .position(|(stick, _)| contains(stick.area, touch.start))
                .map(|index| (ControlKind::Stick, index))
                .or_else(|| {
                    self.buttons
                        .iter()
                        .position(|(button, _)| contains(button.area, touch.start))
                        .map(|index| (ControlKind::Button, index))
                });
            if let Some((kind, index)) = hit {
                self.arranging = Some(Arranging {
                    kind,
                    index,
                    finger: touch.id,
                    from: self.player.offset(kind, index),
                });
            }
        }
        if let Some(held) = self.arranging
            && let Some(touch) = touches.iter().find(|touch| touch.id == held.finger)
        {
            let moved = held.from + (touch.position - touch.start) / self.unit.max(f32::EPSILON);
            let offset = self.player.offset_mut(held.kind, held.index);
            if *offset != moved {
                *offset = moved;
                self.moved = true;
            }
        }
    }

    pub(crate) fn update(&mut self, touches: &Touches, pad: &mut TouchPad) {
        let mut claimed = Vec::new();
        pad.axes = [0.0; 6];
        pad.buttons.clear();
        if self.arranging() {
            self.arrange(touches);
            return;
        }
        self.arranging = None;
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

/// Which point of the safe area a control is placed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    #[default]
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    /// Where along each axis: 0 the left or top edge, 0.5 the middle, 1 the right or bottom.
    fn along(self) -> (f32, f32) {
        match self {
            Self::TopLeft => (0.0, 0.0),
            Self::Top => (0.5, 0.0),
            Self::TopRight => (1.0, 0.0),
            Self::Left => (0.0, 0.5),
            Self::Center => (0.5, 0.5),
            Self::Right => (1.0, 0.5),
            Self::BottomLeft => (0.0, 1.0),
            Self::Bottom => (0.5, 1.0),
            Self::BottomRight => (1.0, 1.0),
        }
    }
}

/// Where a control sits, in UI units (the screen is 720 tall): `size` across and down,
/// `offset` in from the edges its `anchor` names, or from the middle along an axis it is
/// centred on.
///
/// ```ron
/// (anchor: BottomRight, offset: (60.0, 50.0), size: (150.0, 150.0))
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    pub anchor: Anchor,
    pub offset: [f32; 2],
    pub size: [f32; 2],
}

/// The screen and its safe area, in UI units.
struct SafeFrame {
    screen: Vec2,
    /// Left, top, right, bottom.
    insets: [f32; 4],
}

impl SafeFrame {
    /// `rect` grown or shrunk about its centre by `size` and moved by `offset`, kept inside the
    /// safe area: a control the player moved stays where a thumb reaches it.
    fn adjust(&self, rect: Rect, size: f32, offset: Vec2) -> Rect {
        let [left, top, right, bottom] = self.insets;
        let (width, height) = (rect[2] * size, rect[3] * size);
        let centre = Vec2::new(rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5) + offset;
        let keep = |at: f32, low: f32, high: f32, span: f32| {
            if high - low <= span {
                low
            } else {
                at.clamp(low, high - span)
            }
        };
        [
            keep(centre.x - width * 0.5, left, self.screen.x - right, width),
            keep(centre.y - height * 0.5, top, self.screen.y - bottom, height),
            width,
            height,
        ]
    }

    fn place(&self, place: &Placement) -> Rect {
        let [left, top, right, bottom] = self.insets;
        let (ax, ay) = place.anchor.along();
        let [width, height] = place.size;
        let axis = |along: f32, start: f32, end: f32, size: f32, offset: f32| {
            if along == 0.0 {
                start + offset
            } else if along == 1.0 {
                end - offset - size
            } else {
                (start + end) * 0.5 + offset - size * 0.5
            }
        };
        [
            axis(ax, left, self.screen.x - right, width, place.offset[0]),
            axis(ay, top, self.screen.y - bottom, height, place.offset[1]),
            width,
            height,
        ]
    }
}

/// When the declared controls are on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ShowControls {
    /// While the player plays by touch: on a phone or tablet until a pad is used, and on any
    /// other machine once a finger touches the screen, until a key or a pad is used.
    #[default]
    Auto,
    Always,
    Never,
}

/// A declared virtual stick: it moves a pad stick's axes.
///
/// ```ron
/// (stick: Left, place: (anchor: BottomLeft, offset: (40.0, 40.0), size: (320.0, 320.0)))
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StickDesc {
    pub stick: PadStick,
    pub place: Placement,
    /// Fixed in the middle of its place, or (the default) where the thumb lands in it.
    #[serde(default)]
    pub mode: StickMode,
    /// How far the thumb moves for a full push, in UI units; left out (zero), a third of the
    /// place's smaller side.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub radius: f32,
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

impl StickDesc {
    /// The radius in UI units.
    pub fn radius(&self) -> f32 {
        if self.radius > 0.0 {
            self.radius
        } else {
            self.place.size[0].min(self.place.size[1]) / 3.0
        }
    }
}

/// A declared virtual button: it holds a pad button.
///
/// ```ron
/// (button: South, place: (anchor: BottomRight, offset: (60.0, 50.0), size: (150.0, 150.0)), label: "JUMP")
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ButtonDesc {
    pub button: PadButton,
    pub place: Placement,
    /// Drawn on the button.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// A game's on-screen controls as its input map declares them (`touch_controls`).
///
/// ```ron
/// touch_controls: (
///     sticks: [(stick: Left, place: (anchor: BottomLeft, offset: (40.0, 40.0), size: (320.0, 320.0)))],
///     buttons: [(button: South, place: (anchor: BottomRight, offset: (60.0, 50.0), size: (150.0, 150.0)), label: "JUMP")],
/// ),
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchLayout {
    pub show: ShowControls,
    /// How opaque the controls are drawn, 0 to 1.
    pub opacity: f32,
    pub sticks: Vec<StickDesc>,
    pub buttons: Vec<ButtonDesc>,
    /// Look or aim areas, which a game reads itself; never drawn.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub swipes: Vec<Placement>,
}

impl TouchLayout {
    /// Whether it declares no controls at all: an input map without `touch_controls`.
    pub fn is_empty(&self) -> bool {
        self.sticks.is_empty() && self.buttons.is_empty() && self.swipes.is_empty()
    }
}

impl Default for TouchLayout {
    fn default() -> Self {
        Self {
            show: ShowControls::Auto,
            opacity: ControlLook::default().opacity,
            sticks: Vec::new(),
            buttons: Vec::new(),
            swipes: Vec::new(),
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

    /// The platformer's layout, as its input map declares it.
    fn layout() -> TouchLayout {
        ron::from_str(
            r#"(
                sticks: [(stick: Left, place: (anchor: BottomLeft, offset: (40.0, 40.0), size: (300.0, 300.0)))],
                buttons: [(button: South, place: (anchor: BottomRight, offset: (60.0, 50.0), size: (150.0, 150.0)), label: "JUMP")],
            )"#,
        )
        .unwrap()
    }

    #[test]
    fn declared_controls_sit_inside_the_safe_area() {
        let mut controls = TouchControls::from_layout(layout());
        // An iPhone held landscape: 2532 x 1170 pixels, 47 points of notch and rounded corner
        // on each side and 21 of home indicator below, at 3 pixels a point.
        let screen = Vec2::new(2532.0, 1170.0);
        let safe_area = [141.0, 0.0, 141.0, 63.0];
        let unit = 1170.0 / 720.0;
        controls.lay_out(screen, safe_area, unit);
        let stick = &controls.sticks[0].0;
        let button = &controls.buttons[0].0;
        let close = |a: Rect, b: Rect| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
        assert!(close(
            stick.area,
            [
                141.0 + 40.0 * unit,
                1170.0 - 63.0 - 340.0 * unit,
                300.0 * unit,
                300.0 * unit
            ]
        ));
        assert!((stick.radius - 100.0 * unit).abs() < 0.01);
        assert!(close(
            button.area,
            [
                2532.0 - 141.0 - 210.0 * unit,
                1170.0 - 63.0 - 200.0 * unit,
                150.0 * unit,
                150.0 * unit
            ]
        ));
        for area in [stick.area, button.area] {
            assert!(area[0] >= safe_area[0] && area[0] + area[2] <= screen.x - safe_area[2]);
            assert!(area[1] >= safe_area[1] && area[1] + area[3] <= screen.y - safe_area[3]);
        }
        // Turned to portrait, the same layout follows the new screen.
        controls.lay_out(
            Vec2::new(1170.0, 2532.0),
            [0.0, 141.0, 0.0, 102.0],
            2532.0 / 720.0,
        );
        let button = &controls.buttons[0].0;
        assert!(button.area[0] + button.area[2] <= 1170.0);
        assert!(button.area[1] + button.area[3] <= 2532.0 - 102.0);
    }

    #[test]
    fn a_declared_stick_and_button_hold_what_a_pad_would() {
        let mut controls = TouchControls::from_layout(layout());
        controls.lay_out(Vec2::new(1280.0, 720.0), [0.0; 4], 1.0);
        let mut touches = Touches::default();
        let mut pad = TouchPad::default();
        // A thumb lands in the stick's place and pushes right a full radius; another presses
        // the button.
        touches.handle(1, Started, v(200.0, 500.0), None);
        touches.handle(2, Started, v(1100.0, 600.0), None);
        controls.update(&touches, &mut pad);
        touches.end_frame();
        touches.handle(1, Moved, v(300.0, 500.0), None);
        controls.update(&touches, &mut pad);
        assert_eq!(pad.axis(PadAxis::LeftStickX), 1.0);
        assert!(pad.button_down(PadButton::South));
    }

    #[test]
    fn the_player_makes_the_controls_bigger_fainter_and_moves_them() {
        let settings = std::collections::BTreeMap::from([
            ("touch.opacity".to_owned(), 0.3),
            ("touch.size".to_owned(), 1.5),
            ("touch.button0.x".to_owned(), -100.0),
            ("touch.button0.y".to_owned(), -50.0),
        ]);
        let player = PlayerControls::from_settings(|name| settings.get(name).copied(), 1, 1);
        assert_eq!(player.opacity, Some(0.3));
        assert_eq!(player.size, 1.5);
        assert!(!player.arrange);
        assert_eq!(player.buttons, [Vec2::new(-100.0, -50.0)]);
        assert_eq!(player.sticks, [Vec2::ZERO]);
        // Out of range, a size is held to what a thumb can still use.
        let huge =
            PlayerControls::from_settings(|name| (name == "touch.size").then_some(9.0), 0, 0);
        assert_eq!(huge.size, PlayerControls::SIZES.1);

        let mut controls = TouchControls::from_layout(layout());
        controls.lay_out(Vec2::new(1280.0, 720.0), [0.0; 4], 1.0);
        let (stick, button) = (controls.sticks[0].0.clone(), controls.buttons[0].0.clone());
        controls.player = player;
        controls.lay_out(Vec2::new(1280.0, 720.0), [0.0; 4], 1.0);
        assert_eq!(controls.opacity(), 0.3);
        let grown = &controls.sticks[0].0;
        assert_eq!(grown.area[2], stick.area[2] * 1.5);
        assert_eq!(grown.radius, stick.radius * 1.5);
        // The button is half as big again, about its centre, and moved up and left.
        let moved = controls.buttons[0].0.area;
        let centre = |r: Rect| Vec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        assert_eq!(
            centre(moved),
            centre(button.area) + Vec2::new(-100.0, -50.0)
        );
        assert_eq!(moved[2], button.area[2] * 1.5);
        // Moved past the edge, a control stays inside the safe area.
        controls.player.buttons[0] = Vec2::new(5000.0, 5000.0);
        controls.lay_out(Vec2::new(1280.0, 720.0), [10.0, 0.0, 30.0, 20.0], 1.0);
        let kept = controls.buttons[0].0.area;
        assert_eq!(kept[0] + kept[2], 1280.0 - 30.0);
        assert_eq!(kept[1] + kept[3], 720.0 - 20.0);
    }

    #[test]
    fn while_arranging_a_finger_carries_a_control_and_presses_nothing() {
        let mut controls = TouchControls::from_layout(layout());
        controls.player.arrange = true;
        controls.lay_out(Vec2::new(2560.0, 1440.0), [0.0; 4], 2.0);
        assert!(controls.arranging());
        assert!(
            controls.visible(InputDevice::Gamepad, false),
            "shown to be arranged"
        );
        let button = controls.buttons[0].0.area;
        let on_button = v(button[0] + 10.0, button[1] + 10.0);
        let mut touches = Touches::default();
        let mut pad = TouchPad::default();
        touches.handle(1, Started, on_button, None);
        controls.update(&touches, &mut pad);
        touches.end_frame();
        // 200 pixels left and 100 up is 100 and 50 UI units at 2 pixels a unit.
        touches.handle(1, Moved, on_button + v(-200.0, -100.0), None);
        controls.update(&touches, &mut pad);
        assert!(
            !pad.button_down(PadButton::South),
            "arranging presses nothing"
        );
        assert_eq!(controls.player.buttons[0], Vec2::new(-100.0, -50.0));
        assert!(controls.take_moved());
        assert!(!controls.take_moved());
        assert!(
            controls
                .player
                .offset_settings()
                .contains(&("touch.button0.x".to_owned(), -100.0))
        );
        // Laid out again, the button is where the finger left it.
        controls.lay_out(Vec2::new(2560.0, 1440.0), [0.0; 4], 2.0);
        let now = controls.buttons[0].0.area;
        assert_eq!([now[0], now[1]], [button[0] - 200.0, button[1] - 100.0]);
        // Done arranging, the same finger presses again.
        touches.end_frame();
        touches.handle(1, Ended, on_button, None);
        controls.update(&touches, &mut pad);
        touches.end_frame();
        controls.player.arrange = false;
        let now = controls.buttons[0].0.area;
        touches.handle(2, Started, v(now[0] + 10.0, now[1] + 10.0), None);
        controls.update(&touches, &mut pad);
        assert!(pad.button_down(PadButton::South));
    }

    #[test]
    fn declared_controls_show_while_the_player_plays_by_touch() {
        let controls = TouchControls::from_layout(layout());
        assert!(
            controls.visible(InputDevice::KeyboardMouse, true),
            "a phone at start"
        );
        assert!(
            !controls.visible(InputDevice::Gamepad, true),
            "a phone with a pad in use"
        );
        assert!(controls.visible(InputDevice::Touch, true));
        assert!(
            !controls.visible(InputDevice::KeyboardMouse, false),
            "a desktop"
        );
        assert!(
            controls.visible(InputDevice::Touch, false),
            "a touchscreen laptop"
        );
        let always = TouchControls::from_layout(TouchLayout {
            show: ShowControls::Always,
            ..layout()
        });
        assert!(always.visible(InputDevice::Gamepad, false));
        // A layout written out reads back the same.
        let text = ron::to_string(&layout()).unwrap();
        assert_eq!(ron::from_str::<TouchLayout>(&text).unwrap(), layout());
    }

    #[test]
    fn the_platformers_map_declares_a_stick_and_a_jump_button() {
        let map: crate::InputMap =
            ron::from_str(include_str!("../../../samples/platformer_assets/input.ron")).unwrap();
        let layout = &map.touch_controls;
        assert_eq!(layout.sticks.len(), 1);
        assert_eq!(layout.sticks[0].stick, PadStick::Left);
        assert_eq!(layout.buttons[0].button, PadButton::South);
        assert_eq!(layout.buttons[0].label, "JUMP");
        assert!(map.actions["Jump"].contains(&crate::Binding::PadButton(PadButton::South)));
    }
}

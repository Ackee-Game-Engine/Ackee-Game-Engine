//! The editor's device preview (Phase 100A18): playing inside a phone or tablet's frame.
//!
//! The Game view shrinks to one of [`SCREENS`] (the iPhone 14 and the iPad Pro first, then
//! common Android sizes), held in an orientation, with the body around it, the notch drawn and
//! the safe area outlined. The game is told the same as a device would tell it: the window is
//! the screen's shape and [`Device`] carries its safe area and orientation, so UI anchored to
//! the safe area lands where it would on the phone. The mouse stands in for a finger
//! ([`TouchSim`]); with the modifier held a second finger mirrors it about the screen's centre,
//! for pinches and rotations, as Apple's Simulator does with Option.
//!
//! Everything here is plain geometry and events; the editor's viewport draws the layout and
//! feeds the events.

use ackee_core::math::Vec2;
use ackee_platform::device::{Device, DeviceOrientation, OrientationLock as DeviceLock};
use ackee_platform::touch::TouchPhase;
use ackee_scene::screens::{Orientation, OrientationLock, SCREENS, ScreenProfile};

/// A rectangle as `[left, top, width, height]`.
pub type Rect = [f32; 4];

/// The share of the view the device may take, leaving a margin round it.
const FILL: f32 = 0.92;

/// Which device, which way up, and what the game allows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DevicePreview {
    /// An index into [`SCREENS`].
    pub screen: usize,
    pub orientation: Orientation,
    /// `[ios] orientation` or what the game set; a flip skips what it rules out.
    pub lock: OrientationLock,
}

impl Default for DevicePreview {
    fn default() -> Self {
        Self {
            screen: 0,
            orientation: Orientation::Portrait,
            lock: OrientationLock::Free,
        }
    }
}

/// Where the preview's parts go in the view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewLayout {
    /// The device's body.
    pub body: Rect,
    /// The screen: where the game draws and where touches land.
    pub screen: Rect,
    /// The safe area inside the screen.
    pub safe: Rect,
    /// The notch or camera cut-out, on the edge the top of the device is on; none on a device
    /// with only a status bar.
    pub notch: Option<Rect>,
    /// The body's and the screen's corner radii.
    pub body_radius: f32,
    pub screen_radius: f32,
    /// View units per device point.
    pub scale: f32,
}

/// The order a flip goes round: as a phone is turned, never upside down (iPhones do not turn
/// that way).
const TURNS: [Orientation; 3] = [
    Orientation::Portrait,
    Orientation::LandscapeLeft,
    Orientation::LandscapeRight,
];

impl DevicePreview {
    pub fn profile(&self) -> &'static ScreenProfile {
        &SCREENS[self.screen.min(SCREENS.len() - 1)]
    }

    /// The names the device menu lists, in [`SCREENS`]'s order.
    pub fn screen_names() -> impl Iterator<Item = &'static str> {
        SCREENS.iter().map(|screen| screen.name)
    }

    /// Turns the device to the next orientation the lock allows.
    pub fn flip(&mut self) {
        let at = TURNS
            .iter()
            .position(|o| *o == self.orientation)
            .unwrap_or(0);
        for step in 1..=TURNS.len() {
            let next = TURNS[(at + step) % TURNS.len()];
            if next.allowed(self.lock) {
                self.orientation = next;
                return;
            }
        }
    }

    /// Sets what the game allows, turning the device if it is held a way the lock rules out.
    pub fn set_lock(&mut self, lock: OrientationLock) {
        self.lock = lock;
        if !self.orientation.allowed(lock) {
            self.flip();
        }
    }

    /// Lays the device out in `view`, centred and as large as fits with a margin.
    pub fn layout(&self, view: Rect) -> PreviewLayout {
        let profile = self.profile();
        let [width, height] = profile.size(self.orientation);
        // The body's border, in points: a phone's is thin, a tablet's a little thicker.
        let border = width.min(height) * 0.045;
        let [view_left, view_top, view_width, view_height] = view;
        let scale = (view_width * FILL / (width + 2.0 * border))
            .min(view_height * FILL / (height + 2.0 * border))
            .max(0.0);
        let (body_width, body_height) = (
            (width + 2.0 * border) * scale,
            (height + 2.0 * border) * scale,
        );
        let body = [
            view_left + (view_width - body_width) * 0.5,
            view_top + (view_height - body_height) * 0.5,
            body_width,
            body_height,
        ];
        let screen = [
            body[0] + border * scale,
            body[1] + border * scale,
            width * scale,
            height * scale,
        ];
        let [left, top, right, bottom] = profile.insets(self.orientation).map(|i| i * scale);
        let safe = [
            screen[0] + left,
            screen[1] + top,
            (screen[2] - left - right).max(0.0),
            (screen[3] - top - bottom).max(0.0),
        ];
        // A notch where the portrait status bar is taller than a plain one (an iPad's 24
        // points, an Android tablet's): a pill on the edge the top of the device is on.
        let notch = (profile.portrait_insets[1] > 30.0).then(|| {
            let (long, short) = (
                profile.points[0] * 0.32 * scale,
                profile.portrait_insets[1] * 0.62 * scale,
            );
            let inset = profile.portrait_insets[1] * 0.18 * scale;
            let [x, y, w, h] = screen;
            match self.orientation {
                Orientation::Portrait => [x + (w - long) * 0.5, y + inset, long, short],
                Orientation::PortraitUpsideDown => {
                    [x + (w - long) * 0.5, y + h - inset - short, long, short]
                }
                Orientation::LandscapeLeft => [x + inset, y + (h - long) * 0.5, short, long],
                Orientation::LandscapeRight => {
                    [x + w - inset - short, y + (h - long) * 0.5, short, long]
                }
            }
        });
        let screen_radius = width.min(height) * 0.11 * scale;
        PreviewLayout {
            body,
            screen,
            safe,
            notch,
            body_radius: screen_radius + border * scale,
            screen_radius,
            scale,
        }
    }

    /// What the device tells the game, for a screen drawn `pixels` wide and tall: its safe
    /// area in those pixels, its orientation and the lock. It has haptics (the editor shows
    /// them) and is in front.
    pub fn device(&self, pixels: [f32; 2]) -> Device {
        let profile = self.profile();
        let [width, _] = profile.size(self.orientation);
        let per_point = if width > 0.0 { pixels[0] / width } else { 1.0 };
        Device {
            safe_area: profile.insets(self.orientation).map(|i| i * per_point),
            orientation: Some(match self.orientation {
                Orientation::Portrait => DeviceOrientation::Portrait,
                Orientation::PortraitUpsideDown => DeviceOrientation::PortraitUpsideDown,
                Orientation::LandscapeLeft => DeviceOrientation::LandscapeLeft,
                Orientation::LandscapeRight => DeviceOrientation::LandscapeRight,
            }),
            orientation_lock: match self.lock {
                OrientationLock::Free => DeviceLock::Free,
                OrientationLock::Portrait => DeviceLock::Portrait,
                OrientationLock::Landscape => DeviceLock::Landscape,
            },
            has_haptics: true,
            ..Default::default()
        }
    }

    /// Takes the lock a game set through `set_orientation`, turning the device if it must.
    pub fn follow(&mut self, device: &Device) {
        let lock = match device.orientation_lock {
            DeviceLock::Free => OrientationLock::Free,
            DeviceLock::Portrait => OrientationLock::Portrait,
            DeviceLock::Landscape => OrientationLock::Landscape,
        };
        if lock != self.lock {
            self.set_lock(lock);
        }
    }
}

/// A finger the mouse makes: its id, what it did, and where, in the game's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimTouch {
    pub id: u64,
    pub phase: TouchPhase,
    pub position: Vec2,
}

/// The mouse as one finger, or with the modifier as two that mirror each other about the
/// screen's centre.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TouchSim {
    down: bool,
    /// Two fingers since the press: the modifier is read when the button goes down, so letting
    /// it go mid-pinch does not lift a finger.
    pair: bool,
}

/// The mouse's finger, and the mirrored one.
const FIRST: u64 = 1;
const SECOND: u64 = 2;

impl TouchSim {
    /// The fingers down.
    pub fn fingers(&self) -> usize {
        match (self.down, self.pair) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        }
    }

    /// The mouse at `at` with its button `pressed` and the modifier `two_fingers`, on a screen
    /// whose centre is `centre`, all in the game's pixels: the finger events it makes. A press
    /// starts outside the screen only if `inside` says it is on it.
    pub fn pointer(
        &mut self,
        at: Vec2,
        pressed: bool,
        two_fingers: bool,
        centre: Vec2,
        inside: bool,
    ) -> Vec<SimTouch> {
        let mirror = centre * 2.0 - at;
        let touch = |id, phase, position| SimTouch {
            id,
            phase,
            position,
        };
        match (self.down, pressed) {
            (false, true) if inside => {
                self.down = true;
                self.pair = two_fingers;
                let mut events = vec![touch(FIRST, TouchPhase::Started, at)];
                if self.pair {
                    events.push(touch(SECOND, TouchPhase::Started, mirror));
                }
                events
            }
            (true, true) => {
                let mut events = vec![touch(FIRST, TouchPhase::Moved, at)];
                if self.pair {
                    events.push(touch(SECOND, TouchPhase::Moved, mirror));
                }
                events
            }
            (true, false) => {
                let mut events = vec![touch(FIRST, TouchPhase::Ended, at)];
                if self.pair {
                    events.push(touch(SECOND, TouchPhase::Ended, mirror));
                }
                self.down = false;
                self.pair = false;
                events
            }
            _ => Vec::new(),
        }
    }

    /// Lifts any finger down without a gesture: the preview closed or the game stopped.
    pub fn cancel(&mut self) -> Vec<SimTouch> {
        let mut events = Vec::new();
        if self.down {
            events.push(SimTouch {
                id: FIRST,
                phase: TouchPhase::Cancelled,
                position: Vec2::ZERO,
            });
            if self.pair {
                events.push(SimTouch {
                    id: SECOND,
                    phase: TouchPhase::Cancelled,
                    position: Vec2::ZERO,
                });
            }
        }
        *self = Self::default();
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_platform::touch::{Gesture, Touches};

    fn feed(touches: &mut Touches, events: Vec<SimTouch>) {
        for event in events {
            touches.handle(event.id, event.phase, event.position, None);
        }
    }

    #[test]
    fn the_device_fits_the_view_and_its_safe_area_is_inside_its_screen() {
        let view = [100.0, 50.0, 800.0, 600.0];
        for screen in 0..SCREENS.len() {
            for orientation in Orientation::ALL {
                let preview = DevicePreview {
                    screen,
                    orientation,
                    lock: OrientationLock::Free,
                };
                let layout = preview.layout(view);
                let [x, y, w, h] = layout.body;
                assert!(x >= view[0] && y >= view[1], "{screen} {orientation:?}");
                assert!(x + w <= view[0] + view[2] + 1e-3 && y + h <= view[1] + view[3] + 1e-3);
                let [sx, sy, sw, sh] = layout.screen;
                let [ax, ay, aw, ah] = layout.safe;
                assert!(
                    ax >= sx && ay >= sy && ax + aw <= sx + sw + 1e-3 && ay + ah <= sy + sh + 1e-3
                );
                // The screen keeps the device's shape.
                let [pw, ph] = preview.profile().size(orientation);
                assert!((sw / sh - pw / ph).abs() < 1e-4, "{screen} {orientation:?}");
            }
        }
    }

    #[test]
    fn the_notch_is_on_the_edge_the_top_of_the_phone_is_on() {
        let mut preview = DevicePreview::default();
        let view = [0.0, 0.0, 1000.0, 1000.0];
        let portrait = preview.layout(view);
        let notch = portrait.notch.expect("an iPhone 14 has one");
        assert!(
            (notch[1] - portrait.screen[1]) < portrait.screen[3] * 0.05,
            "at the top"
        );
        preview.flip();
        assert_eq!(preview.orientation, Orientation::LandscapeLeft);
        let left = preview.layout(view);
        let notch = left.notch.unwrap();
        assert!(
            notch[0] - left.screen[0] < left.screen[2] * 0.05,
            "on the left"
        );
        // The safe area keeps clear of it.
        assert!(left.safe[0] >= notch[0] + notch[2]);
        // An iPad has only a status bar.
        preview.screen = 1;
        assert!(preview.layout(view).notch.is_none());
    }

    #[test]
    fn flips_go_round_within_the_lock() {
        let mut preview = DevicePreview::default();
        preview.flip();
        preview.flip();
        assert_eq!(preview.orientation, Orientation::LandscapeRight);
        preview.flip();
        assert_eq!(preview.orientation, Orientation::Portrait);
        preview.set_lock(OrientationLock::Landscape);
        assert_eq!(preview.orientation, Orientation::LandscapeLeft);
        preview.flip();
        assert_eq!(preview.orientation, Orientation::LandscapeRight);
        preview.flip();
        assert_eq!(
            preview.orientation,
            Orientation::LandscapeLeft,
            "never portrait"
        );
        // A lock the game set through `set_orientation`.
        let mut device = preview.device([844.0, 390.0]);
        device.orientation_lock = DeviceLock::Portrait;
        preview.follow(&device);
        assert_eq!(preview.orientation, Orientation::Portrait);
    }

    #[test]
    fn the_game_is_told_the_safe_area_in_the_pixels_it_draws() {
        let preview = DevicePreview::default();
        // The iPhone 14 drawn at one pixel a point: its insets as they are.
        let device = preview.device([390.0, 844.0]);
        assert_eq!(device.safe_area, [0.0, 47.0, 0.0, 34.0]);
        assert_eq!(device.orientation, Some(DeviceOrientation::Portrait));
        // At two pixels a point, twice that; landscape left puts the notch's inset on the left.
        let turned = DevicePreview {
            orientation: Orientation::LandscapeLeft,
            ..preview
        };
        assert_eq!(
            turned.device([1688.0, 780.0]).safe_area,
            [94.0, 0.0, 94.0, 42.0]
        );
    }

    /// Phase 100A16's test: a game's UI anchored to the safe area, laid out from what the
    /// device preview tells the game (its safe area in the pixels it draws, as gameplay reads
    /// it through `safe_area`, in UI units), stays inside it on every device, turned every way
    /// the preview's Turn takes it, at two UI scales.
    #[test]
    fn ui_anchored_to_the_safe_area_stays_inside_it_as_the_preview_turns() {
        use ackee_scene::ui_layout::{Frame, Overrides, UiLayout, UiValues, lay_out};
        let hud = UiLayout::template("hud").expect("the hud starter layout");
        let score_node = hud
            .nodes()
            .iter()
            .position(|(_, node)| node.id == "score")
            .expect("the hud has a score");
        for (screen, profile) in SCREENS.iter().enumerate() {
            let mut preview = DevicePreview {
                screen,
                ..DevicePreview::default()
            };
            let mut seen = Vec::new();
            for _ in 0..8 {
                seen.push(preview.orientation);
                let [width, height] = preview.profile().pixels(preview.orientation);
                let device = preview.device([width as f32, height as f32]);
                for ui_scale in [1.0, 1.5] {
                    let mut frame = Frame::for_window(width, height, ui_scale);
                    // What `safe_area` hands gameplay: the pixels, in UI units.
                    let units = frame.screen[1] / height as f32;
                    frame.safe = device.safe_area.map(|inset| inset * units);
                    let placed = lay_out(&hud, &frame, &UiValues::default(), &Overrides::default());
                    let score = placed
                        .iter()
                        .find(|p| p.node == score_node)
                        .expect("the score is laid out");
                    let [x, y, w, h] = score.rect;
                    let [sw, sh] = frame.screen;
                    let [l, t, r, b] = frame.safe;
                    let at = format!(
                        "{} {:?} at {ui_scale}x: {:?} in {:?}",
                        profile.name, preview.orientation, score.rect, frame
                    );
                    assert!(x >= l - 1e-3 && y >= t - 1e-3, "{at}");
                    assert!(x + w <= sw - r + 1e-3 && y + h <= sh - b + 1e-3, "{at}");
                }
                preview.flip();
            }
            // Turned round, the preview went every way the device turns (an iPhone is never
            // upside down; a tablet is).
            assert!(seen.contains(&Orientation::Portrait), "{seen:?}");
            assert!(seen.contains(&Orientation::LandscapeLeft), "{seen:?}");
            assert!(seen.contains(&Orientation::LandscapeRight), "{seen:?}");
        }
    }

    #[test]
    fn a_click_taps_and_the_modifier_pinches_and_turns() {
        let centre = Vec2::new(195.0, 422.0);
        let mut sim = TouchSim::default();
        let mut touches = Touches::default();
        let at = Vec2::new(100.0, 300.0);
        feed(&mut touches, sim.pointer(at, true, false, centre, true));
        assert_eq!(sim.fingers(), 1);
        feed(&mut touches, sim.pointer(at, false, false, centre, true));
        assert_eq!(touches.gestures(), [Gesture::Tap { position: at }]);
        touches.end_frame();

        // A press off the screen makes no finger.
        assert!(
            sim.pointer(Vec2::new(-5.0, 0.0), true, false, centre, false)
                .is_empty()
        );
        assert!(
            sim.pointer(Vec2::new(-5.0, 0.0), false, false, centre, false)
                .is_empty()
        );

        // With the modifier: two fingers either side of the centre, moving apart.
        let near = centre + Vec2::new(40.0, 0.0);
        feed(&mut touches, sim.pointer(near, true, true, centre, true));
        assert_eq!((sim.fingers(), touches.count()), (2, 2));
        assert_eq!(
            touches.get(1).unwrap().position,
            centre - Vec2::new(40.0, 0.0)
        );
        // The modifier let go mid-drag keeps both fingers down.
        feed(
            &mut touches,
            sim.pointer(centre + Vec2::new(80.0, 0.0), true, false, centre, true),
        );
        let scale: f32 = touches
            .gestures()
            .iter()
            .filter_map(|g| match g {
                Gesture::Pinch { scale, .. } => Some(*scale),
                _ => None,
            })
            .product();
        assert!((scale - 2.0).abs() < 1e-4, "twice as far apart: {scale}");
        touches.end_frame();
        // Round the centre a quarter turn, clockwise on screen.
        feed(
            &mut touches,
            sim.pointer(centre + Vec2::new(0.0, 80.0), true, true, centre, true),
        );
        let turned: f32 = touches
            .gestures()
            .iter()
            .filter_map(|g| match g {
                Gesture::Rotate { radians, .. } => Some(*radians),
                _ => None,
            })
            .sum();
        assert!(
            (turned - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "{turned}"
        );
        touches.end_frame();
        feed(&mut touches, sim.pointer(centre, false, true, centre, true));
        assert_eq!((sim.fingers(), touches.count()), (0, 0));
        assert!(touches.gestures().is_empty(), "a two-finger lift is no tap");

        feed(&mut touches, sim.pointer(at, true, false, centre, true));
        feed(&mut touches, sim.cancel());
        assert_eq!(touches.count(), 0);
    }
}

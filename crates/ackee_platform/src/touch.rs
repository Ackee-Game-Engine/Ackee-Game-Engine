//! Touch (Phase 100A14): the fingers on a phone's or tablet's screen (or a touchscreen
//! laptop's), and the gestures they make.
//!
//! winit reports each finger as it starts, moves and ends; [`Touches`] keeps the ones down,
//! what started and ended this frame, and recognizes gestures from them: tap, double tap,
//! long press, swipe, and with two fingers pinch and rotate. Time comes from the engine's
//! frame clock ([`Touches::advance`]), never the system's, so a replay or a fixed-step run
//! sees the same gestures on every run.
//!
//! Positions are physical pixels from the window's top left, as the cursor's are. The
//! distances below are in points (pixels at a scale factor of 1), scaled by the window's
//! scale factor, so a gesture is the same size under a finger on a Retina screen.

use ackee_core::math::Vec2;

/// Longest a finger may be down for a tap, in seconds.
pub const TAP_TIME: f64 = 0.3;
/// Furthest a finger may move and still tap or long-press, in points.
pub const TAP_SLOP: f32 = 12.0;
/// Longest from one tap's end to the next's for a double tap, in seconds.
pub const DOUBLE_TAP_TIME: f64 = 0.3;
/// Furthest apart two taps may be for a double tap, in points.
pub const DOUBLE_TAP_SLOP: f32 = 30.0;
/// How long a still finger is held for a long press, in seconds.
pub const LONG_PRESS_TIME: f64 = 0.5;
/// The least a swipe travels, in points, and the longest it takes, in seconds.
pub const SWIPE_DISTANCE: f32 = 50.0;
pub const SWIPE_TIME: f64 = 0.5;

/// What a finger did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TouchPhase {
    Started,
    Moved,
    Ended,
    /// The system took the touch (a call came in, a system gesture): no gesture comes of it.
    Cancelled,
}

impl From<winit::event::TouchPhase> for TouchPhase {
    fn from(phase: winit::event::TouchPhase) -> Self {
        match phase {
            winit::event::TouchPhase::Started => Self::Started,
            winit::event::TouchPhase::Moved => Self::Moved,
            winit::event::TouchPhase::Ended => Self::Ended,
            winit::event::TouchPhase::Cancelled => Self::Cancelled,
        }
    }
}

/// A finger on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    /// Unique while the finger is down; the platform may reuse it afterwards.
    pub id: u64,
    pub position: Vec2,
    /// Where it touched down.
    pub start: Vec2,
    /// 0 to 1 where the device measures it (Apple's 3D Touch and Pencil, some Android
    /// screens); `None` elsewhere.
    pub pressure: Option<f32>,
    /// The touch clock when it touched down, in seconds.
    pub started_at: f64,
}

/// A gesture, recognized this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    Tap {
        position: Vec2,
    },
    /// The second tap of a pair; its first was reported as a [`Gesture::Tap`].
    DoubleTap {
        position: Vec2,
    },
    /// Reported once, when the finger has been still for [`LONG_PRESS_TIME`].
    LongPress {
        position: Vec2,
    },
    /// A quick flick: `direction` is a unit vector, `distance` in pixels.
    Swipe {
        start: Vec2,
        direction: Vec2,
        distance: f32,
    },
    /// Two fingers moving apart (above 1) or together, since the last report.
    Pinch {
        center: Vec2,
        scale: f32,
    },
    /// Two fingers turning, in radians since the last report, clockwise on screen.
    Rotate {
        center: Vec2,
        radians: f32,
    },
}

/// Which gesture, for an input map's [`crate::Binding::Gesture`]: a swipe by its main
/// direction, on screen.
///
/// ```ron
/// "Jump": [Key(Space), PadButton(South), Gesture(Tap)],
/// "Dodge": [PadButton(East), Gesture(SwipeLeft), Gesture(SwipeRight)],
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum GestureKind {
    Tap,
    DoubleTap,
    LongPress,
    SwipeLeft,
    SwipeRight,
    SwipeUp,
    SwipeDown,
    Pinch,
    Rotate,
}

impl GestureKind {
    /// Every kind, in the order of their ABI codes (`ACKEE_GESTURE_*`).
    pub const ALL: [Self; 9] = [
        Self::Tap,
        Self::DoubleTap,
        Self::LongPress,
        Self::SwipeLeft,
        Self::SwipeRight,
        Self::SwipeUp,
        Self::SwipeDown,
        Self::Pinch,
        Self::Rotate,
    ];

    /// The kind's ABI code (`ACKEE_GESTURE_*`).
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|kind| *kind == self).unwrap_or(0) as u32
    }

    pub fn from_index(index: u32) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }
}

impl Gesture {
    /// The gesture's kind.
    pub fn kind(&self) -> GestureKind {
        match *self {
            Self::Tap { .. } => GestureKind::Tap,
            Self::DoubleTap { .. } => GestureKind::DoubleTap,
            Self::LongPress { .. } => GestureKind::LongPress,
            Self::Swipe { direction, .. } => {
                if direction.x.abs() >= direction.y.abs() {
                    if direction.x < 0.0 {
                        GestureKind::SwipeLeft
                    } else {
                        GestureKind::SwipeRight
                    }
                } else if direction.y < 0.0 {
                    GestureKind::SwipeUp
                } else {
                    GestureKind::SwipeDown
                }
            }
            Self::Pinch { .. } => GestureKind::Pinch,
            Self::Rotate { .. } => GestureKind::Rotate,
        }
    }
}

/// One finger's event as the platform reported it this frame, for input recordings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchEventRaw {
    pub id: u64,
    pub phase: TouchPhase,
    /// Physical pixels.
    pub position: Vec2,
    pub pressure: Option<f32>,
}

/// A finger's history the recognizer keeps.
#[derive(Debug, Clone, Copy)]
struct Tracked {
    touch: Touch,
    /// Moved too far to tap or long-press.
    travelled: bool,
    long_pressed: bool,
    /// Was down with another finger: part of a pinch or rotate, never a tap or a swipe.
    shared: bool,
}

/// The fingers down, and the gestures they made this frame.
#[derive(Debug, Clone, Default)]
pub struct Touches {
    down: Vec<Tracked>,
    started: Vec<u64>,
    ended: Vec<u64>,
    gestures: Vec<Gesture>,
    clock: f64,
    /// Points to pixels.
    scale: f32,
    /// The last tap's end, for a double tap.
    last_tap: Option<(f64, Vec2)>,
    /// The two fingers' distance and angle at the last pinch and rotate report.
    pair: Option<(f32, f32)>,
    /// This frame's events, in order.
    events: Vec<TouchEventRaw>,
}

impl Touches {
    /// The fingers down, in the order they touched.
    pub fn iter(&self) -> impl Iterator<Item = &Touch> {
        self.down.iter().map(|tracked| &tracked.touch)
    }

    pub fn count(&self) -> usize {
        self.down.len()
    }

    /// The `index`th finger down, in the order they touched.
    pub fn get(&self, index: usize) -> Option<&Touch> {
        self.down.get(index).map(|tracked| &tracked.touch)
    }

    /// Fingers that touched down this frame.
    pub fn started(&self) -> &[u64] {
        &self.started
    }

    /// Fingers that lifted (or were cancelled) this frame.
    pub fn ended(&self) -> &[u64] {
        &self.ended
    }

    /// The gestures recognized this frame, in order.
    pub fn gestures(&self) -> &[Gesture] {
        &self.gestures
    }

    /// Whether a gesture of this kind was recognized this frame.
    pub fn gestured(&self, kind: GestureKind) -> bool {
        self.gestures.iter().any(|gesture| gesture.kind() == kind)
    }

    /// The finger events that arrived this frame, in order: what an input recording keeps.
    pub fn events(&self) -> &[TouchEventRaw] {
        &self.events
    }

    /// The window's scale factor: points to physical pixels.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale = scale;
    }

    fn points(&self, pixels: f32) -> f32 {
        pixels / if self.scale > 0.0 { self.scale } else { 1.0 }
    }

    /// Moves the touch clock on by a frame's time, and reports a long press that has come due.
    pub fn advance(&mut self, seconds: f64) {
        self.clock += seconds.max(0.0);
        let single = self.down.len() == 1;
        for tracked in &mut self.down {
            if single
                && !tracked.travelled
                && !tracked.long_pressed
                && self.clock - tracked.touch.started_at >= LONG_PRESS_TIME
            {
                tracked.long_pressed = true;
                self.gestures.push(Gesture::LongPress {
                    position: tracked.touch.position,
                });
            }
        }
    }

    /// One finger's event, as winit reports it.
    pub fn handle(&mut self, id: u64, phase: TouchPhase, position: Vec2, pressure: Option<f32>) {
        self.events.push(TouchEventRaw {
            id,
            phase,
            position,
            pressure,
        });
        match phase {
            TouchPhase::Started => {
                self.down.retain(|tracked| tracked.touch.id != id);
                self.down.push(Tracked {
                    touch: Touch {
                        id,
                        position,
                        start: position,
                        pressure,
                        started_at: self.clock,
                    },
                    travelled: false,
                    long_pressed: false,
                    shared: false,
                });
                if self.down.len() > 1 {
                    for tracked in &mut self.down {
                        tracked.shared = true;
                    }
                }
                self.started.push(id);
                self.pair = self.pair_now();
            }
            TouchPhase::Moved => {
                let slop = TAP_SLOP;
                let Some(index) = self.index(id) else { return };
                let moved = self.points((position - self.down[index].touch.start).length());
                let tracked = &mut self.down[index];
                tracked.touch.position = position;
                tracked.touch.pressure = pressure.or(tracked.touch.pressure);
                tracked.travelled |= moved > slop;
                self.two_fingers();
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some(index) = self.index(id) else { return };
                let tracked = self.down.remove(index);
                self.ended.push(id);
                let alone = self.down.is_empty();
                if phase == TouchPhase::Ended && alone && !tracked.shared {
                    self.lifted(tracked, position);
                }
                self.pair = self.pair_now();
            }
        }
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.down.iter().position(|tracked| tracked.touch.id == id)
    }

    /// The first two fingers' distance and angle, when exactly two are down.
    fn pair_now(&self) -> Option<(f32, f32)> {
        let [a, b] = self.down.as_slice() else {
            return None;
        };
        let between = b.touch.position - a.touch.position;
        Some((between.length(), between.y.atan2(between.x)))
    }

    /// Pinch and rotate from two fingers' movement since the last report.
    fn two_fingers(&mut self) {
        let (Some((before, angle_before)), Some((now, angle_now))) = (self.pair, self.pair_now())
        else {
            return;
        };
        let [a, b] = self.down.as_slice() else { return };
        let center = (a.touch.position + b.touch.position) * 0.5;
        if before > 0.0 && (now / before - 1.0).abs() > 1e-4 {
            self.gestures.push(Gesture::Pinch {
                center,
                scale: now / before,
            });
        }
        let mut turned = angle_now - angle_before;
        // The short way round.
        if turned > std::f32::consts::PI {
            turned -= std::f32::consts::TAU;
        } else if turned < -std::f32::consts::PI {
            turned += std::f32::consts::TAU;
        }
        if turned.abs() > 1e-4 {
            self.gestures.push(Gesture::Rotate {
                center,
                radians: turned,
            });
        }
        self.pair = Some((now, angle_now));
    }

    /// The last finger lifted: a tap, a double tap or a swipe.
    fn lifted(&mut self, tracked: Tracked, position: Vec2) {
        let held = self.clock - tracked.touch.started_at;
        let travel = position - tracked.touch.start;
        if !tracked.travelled && !tracked.long_pressed && held <= TAP_TIME {
            let double = self.last_tap.is_some_and(|(at, where_)| {
                self.clock - at <= DOUBLE_TAP_TIME
                    && self.points((position - where_).length()) <= DOUBLE_TAP_SLOP
            });
            if double {
                self.gestures.push(Gesture::DoubleTap { position });
                self.last_tap = None;
            } else {
                self.gestures.push(Gesture::Tap { position });
                self.last_tap = Some((self.clock, position));
            }
        } else if held <= SWIPE_TIME && self.points(travel.length()) >= SWIPE_DISTANCE {
            self.gestures.push(Gesture::Swipe {
                start: tracked.touch.start,
                direction: travel.normalize(),
                distance: travel.length(),
            });
        }
    }

    /// Clears what was this frame's. The fingers down stay.
    pub fn end_frame(&mut self) {
        self.started.clear();
        self.ended.clear();
        self.gestures.clear();
        self.events.clear();
    }

    /// Lets go of every finger without a gesture: the window lost focus or the app went to
    /// the background.
    pub fn cancel_all(&mut self) {
        let down: Vec<Touch> = self.down.iter().map(|t| t.touch).collect();
        for touch in down {
            self.handle(
                touch.id,
                TouchPhase::Cancelled,
                touch.position,
                touch.pressure,
            );
        }
        self.pair = None;
        self.last_tap = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f64 = 1.0 / 60.0;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    /// Runs a script of frames: each frame's events, then the clock moves on a frame. Returns
    /// every gesture in order.
    fn play(touches: &mut Touches, frames: &[&[(u64, TouchPhase, Vec2)]]) -> Vec<Gesture> {
        let mut out = Vec::new();
        for events in frames {
            touches.advance(FRAME);
            for &(id, phase, position) in *events {
                touches.handle(id, phase, position, None);
            }
            out.extend_from_slice(touches.gestures());
            touches.end_frame();
        }
        out
    }

    fn idle(frames: usize) -> Vec<&'static [(u64, TouchPhase, Vec2)]> {
        vec![&[]; frames]
    }

    use TouchPhase::*;

    #[test]
    fn a_quick_touch_taps_and_two_make_a_double_tap() {
        let mut touches = Touches::default();
        let mut script: Vec<&[(u64, TouchPhase, Vec2)]> = Vec::new();
        let down: &[_] = &[(1, Started, v(100.0, 100.0))];
        let up: &[_] = &[(1, Ended, v(103.0, 101.0))];
        let down2: &[_] = &[(2, Started, v(110.0, 104.0))];
        let up2: &[_] = &[(2, Ended, v(110.0, 104.0))];
        script.extend([down]);
        script.extend(idle(5));
        script.extend([up]);
        script.extend(idle(5));
        script.extend([down2, up2]);
        assert_eq!(
            play(&mut touches, &script),
            [
                Gesture::Tap {
                    position: v(103.0, 101.0)
                },
                Gesture::DoubleTap {
                    position: v(110.0, 104.0)
                },
            ]
        );
        // Too long apart: two taps.
        let mut touches = Touches::default();
        let mut script: Vec<&[(u64, TouchPhase, Vec2)]> = vec![down, up];
        script.extend(idle(30));
        script.extend([down2, up2]);
        let found = play(&mut touches, &script);
        assert!(matches!(
            found.as_slice(),
            [Gesture::Tap { .. }, Gesture::Tap { .. }]
        ));
    }

    #[test]
    fn a_still_finger_long_presses_once_and_does_not_tap() {
        let mut touches = Touches::default();
        let down = [(1, Started, v(50.0, 50.0))];
        let up = [(1, Ended, v(51.0, 50.0))];
        let mut script: Vec<&[(u64, TouchPhase, Vec2)]> = vec![&down];
        script.extend(idle(60));
        script.push(&up);
        assert_eq!(
            play(&mut touches, &script),
            [Gesture::LongPress {
                position: v(50.0, 50.0)
            }]
        );
    }

    #[test]
    fn a_flick_swipes_and_a_slow_drag_does_not() {
        let mut touches = Touches::default();
        let found = play(
            &mut touches,
            &[
                &[(1, Started, v(100.0, 300.0))],
                &[(1, Moved, v(160.0, 300.0))],
                &[(1, Ended, v(220.0, 300.0))],
            ],
        );
        assert_eq!(
            found,
            [Gesture::Swipe {
                start: v(100.0, 300.0),
                direction: v(1.0, 0.0),
                distance: 120.0,
            }]
        );
        let mut touches = Touches::default();
        let down = [(1, Started, v(100.0, 300.0))];
        let moved = [(1, Moved, v(160.0, 300.0))];
        let up = [(1, Ended, v(220.0, 300.0))];
        let mut script: Vec<&[(u64, TouchPhase, Vec2)]> = vec![&down, &moved];
        script.extend(idle(60));
        script.push(&up);
        assert_eq!(play(&mut touches, &script), []);
    }

    #[test]
    fn two_fingers_pinch_and_rotate() {
        let mut touches = Touches::default();
        let found = play(
            &mut touches,
            &[
                &[(1, Started, v(100.0, 100.0)), (2, Started, v(200.0, 100.0))],
                // Apart to twice the distance.
                &[(2, Moved, v(300.0, 100.0))],
                // A quarter turn about the first finger.
                &[(2, Moved, v(100.0, 300.0))],
                &[(1, Ended, v(100.0, 100.0)), (2, Ended, v(100.0, 300.0))],
            ],
        );
        assert_eq!(
            found[0],
            Gesture::Pinch {
                center: v(200.0, 100.0),
                scale: 2.0
            }
        );
        let Gesture::Rotate { radians, .. } = found[1] else {
            panic!("{found:?}")
        };
        assert!((radians - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        // No tap or swipe comes of a two-finger gesture.
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn distances_are_in_points_on_a_retina_screen() {
        // 30 pixels at 3x is 10 points: still a tap.
        let mut touches = Touches::default();
        touches.set_scale_factor(3.0);
        let found = play(
            &mut touches,
            &[
                &[(1, Started, v(0.0, 0.0))],
                &[(1, Moved, v(30.0, 0.0))],
                &[(1, Ended, v(30.0, 0.0))],
            ],
        );
        assert!(
            matches!(found.as_slice(), [Gesture::Tap { .. }]),
            "{found:?}"
        );
    }

    #[test]
    fn fingers_are_listed_in_the_order_they_touched_and_cancelling_makes_no_gesture() {
        let mut touches = Touches::default();
        touches.handle(7, Started, v(1.0, 1.0), Some(0.5));
        touches.handle(3, Started, v(2.0, 2.0), None);
        assert_eq!(touches.count(), 2);
        assert_eq!(touches.get(0).unwrap().id, 7);
        assert_eq!(touches.get(0).unwrap().pressure, Some(0.5));
        assert_eq!(touches.started(), [7, 3]);
        touches.end_frame();
        touches.handle(7, Cancelled, v(1.0, 1.0), None);
        touches.handle(3, Cancelled, v(2.0, 2.0), None);
        assert_eq!(touches.count(), 0);
        assert_eq!(touches.ended(), [7, 3]);
        assert!(touches.gestures().is_empty());
    }
}

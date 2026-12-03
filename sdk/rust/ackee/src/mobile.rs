//! Touch and the phone as a platform (ABI 1.54, ADR 0135): the fingers on the screen and the
//! gestures they make, the safe area, which way up the device is, its motion sensors and
//! haptics, permissions, and whether the app is in front.
//!
//! Every call answers as a desktop does on an engine older than 1.54 and on a desktop: no
//! fingers, no insets, no sensors, no haptics, everything granted, always in front.

use ackee_script_api::*;
use glam::{Vec2, Vec3};

use crate::Context;

/// A finger on the screen, in UI units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    /// Unique while the finger is down.
    pub id: u64,
    pub position: Vec2,
    /// Where it touched down.
    pub start: Vec2,
    /// 0 to 1 where the screen measures it.
    pub pressure: Option<f32>,
}

/// A gesture recognized this frame, in UI units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    Tap {
        position: Vec2,
    },
    /// The second tap of a pair; the first was a [`Gesture::Tap`].
    DoubleTap {
        position: Vec2,
    },
    LongPress {
        position: Vec2,
    },
    /// A quick flick: `direction` is a unit vector.
    Swipe {
        start: Vec2,
        direction: Vec2,
        distance: f32,
    },
    /// Two fingers apart (`scale` above 1) or together since the last report.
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

impl Gesture {
    fn from_raw(raw: &AckeeGesture) -> Option<Self> {
        let position = Vec2::new(raw.position.x, raw.position.y);
        Some(match raw.kind {
            ACKEE_GESTURE_TAP => Self::Tap { position },
            ACKEE_GESTURE_DOUBLE_TAP => Self::DoubleTap { position },
            ACKEE_GESTURE_LONG_PRESS => Self::LongPress { position },
            ACKEE_GESTURE_SWIPE_LEFT
            | ACKEE_GESTURE_SWIPE_RIGHT
            | ACKEE_GESTURE_SWIPE_UP
            | ACKEE_GESTURE_SWIPE_DOWN => Self::Swipe {
                start: position,
                direction: Vec2::new(raw.direction.x, raw.direction.y),
                distance: raw.value,
            },
            ACKEE_GESTURE_PINCH => Self::Pinch {
                center: position,
                scale: raw.value,
            },
            ACKEE_GESTURE_ROTATE => Self::Rotate {
                center: position,
                radians: raw.value,
            },
            _ => return None,
        })
    }
}

/// Insets from each edge of the screen, in UI units.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Insets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Which way up the device is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    Portrait,
    PortraitUpsideDown,
    /// The top of the device on the left.
    LandscapeLeft,
    /// The top of the device on the right.
    LandscapeRight,
}

impl Orientation {
    pub fn is_portrait(self) -> bool {
        matches!(self, Self::Portrait | Self::PortraitUpsideDown)
    }
}

/// The ways the game lets the device turn it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrientationLock {
    Free,
    Portrait,
    Landscape,
}

/// A motion sensor of the device itself (a pad's are [`Context::pad_motion`]'s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sensor {
    /// In g, gravity included.
    Accelerometer,
    /// In radians a second.
    Gyroscope,
}

/// A haptic a phone plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Haptic {
    Light,
    Medium,
    Heavy,
    Success,
    Warning,
    Error,
    /// The tick of a picker moving.
    Selection,
}

/// A permission a game can ask for. Its reason goes in `ackee.toml`'s `[permissions]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    Microphone,
    Camera,
    Notifications,
}

/// Where a permission stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionState {
    NotAsked,
    /// The prompt is up.
    Asking,
    Granted,
    /// The player said no; they change their mind in the system's settings.
    Denied,
    /// Not the player's to give (parental controls, a managed device).
    Restricted,
    /// The device has no such thing, or `[permissions]` gives no reason for it.
    Unavailable,
}

/// Whether the app is in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lifecycle {
    Active,
    /// On screen and not taking input: pause the game.
    Inactive,
    /// Off screen.
    Background,
}

/// Touch and the phone as a platform (ABI 1.54).
impl Context<'_> {
    /// Whether the engine has touch and the phone calls (ABI 1.54).
    pub fn has_mobile(&self) -> bool {
        self.api().abi_minor >= ACKEE_MOBILE_MINOR
    }

    /// The fingers on the screen, in the order they touched.
    pub fn touches(&self) -> Vec<Touch> {
        if !self.has_mobile() {
            return Vec::new();
        }
        let count = host_call!(self, touch_count);
        (0..count)
            .filter_map(|index| {
                let mut raw = AckeeTouch::default();
                host_call!(self, touch, index, &mut raw).then(|| Touch {
                    id: raw.id,
                    position: Vec2::new(raw.position.x, raw.position.y),
                    start: Vec2::new(raw.start.x, raw.start.y),
                    pressure: (raw.pressure >= 0.0).then_some(raw.pressure),
                })
            })
            .collect()
    }

    /// The gestures recognized this frame, in order.
    pub fn gestures(&self) -> Vec<Gesture> {
        let mut gestures = Vec::new();
        if !self.has_mobile() {
            return gestures;
        }
        let mut raw = AckeeGesture::default();
        let mut index = 0;
        while host_call!(self, gesture_next, index, &mut raw) {
            gestures.extend(Gesture::from_raw(&raw));
            index += 1;
        }
        gestures
    }

    /// What the notch, the rounded corners and the home indicator leave of the screen.
    pub fn safe_area(&self) -> Insets {
        let mut raw = AckeeInsets::default();
        if !self.has_mobile() || !host_call!(self, safe_area, &mut raw) {
            return Insets::default();
        }
        Insets {
            left: raw.left,
            top: raw.top,
            right: raw.right,
            bottom: raw.bottom,
        }
    }

    /// Which way up the device is; on a desktop, the window's shape says.
    pub fn orientation(&self) -> Orientation {
        if !self.has_mobile() {
            return Orientation::LandscapeLeft;
        }
        match host_call!(self, orientation) {
            ACKEE_ORIENTATION_PORTRAIT => Orientation::Portrait,
            ACKEE_ORIENTATION_PORTRAIT_UPSIDE_DOWN => Orientation::PortraitUpsideDown,
            ACKEE_ORIENTATION_LANDSCAPE_RIGHT => Orientation::LandscapeRight,
            _ => Orientation::LandscapeLeft,
        }
    }

    /// Restricts the ways the game turns, within what `[ios] orientation` allows.
    pub fn set_orientation(&mut self, lock: OrientationLock) -> bool {
        let raw = match lock {
            OrientationLock::Free => ACKEE_ORIENTATION_LOCK_FREE,
            OrientationLock::Portrait => ACKEE_ORIENTATION_LOCK_PORTRAIT,
            OrientationLock::Landscape => ACKEE_ORIENTATION_LOCK_LANDSCAPE,
        };
        self.has_mobile() && host_call!(self, set_orientation, raw)
    }

    /// A motion sensor's reading; `None` where the device has none, which is every desktop.
    pub fn sensor(&self, sensor: Sensor) -> Option<Vec3> {
        if !self.has_mobile() {
            return None;
        }
        let raw_sensor = match sensor {
            Sensor::Accelerometer => ACKEE_SENSOR_ACCELEROMETER,
            Sensor::Gyroscope => ACKEE_SENSOR_GYROSCOPE,
        };
        let mut raw = AckeeVec3::default();
        host_call!(self, sensor_read, raw_sensor, &mut raw).then(|| Vec3::new(raw.x, raw.y, raw.z))
    }

    /// Plays a haptic at `intensity` 0 to 1. False where the device has none.
    pub fn haptic(&mut self, haptic: Haptic, intensity: f32) -> bool {
        let raw = match haptic {
            Haptic::Light => ACKEE_HAPTIC_LIGHT,
            Haptic::Medium => ACKEE_HAPTIC_MEDIUM,
            Haptic::Heavy => ACKEE_HAPTIC_HEAVY,
            Haptic::Success => ACKEE_HAPTIC_SUCCESS,
            Haptic::Warning => ACKEE_HAPTIC_WARNING,
            Haptic::Error => ACKEE_HAPTIC_ERROR,
            Haptic::Selection => ACKEE_HAPTIC_SELECTION,
        };
        self.has_mobile() && host_call!(self, haptic_play, raw, intensity)
    }

    /// Asks for `permission`, putting up the system's prompt only if the player was never
    /// asked; where it stands after the call. Ask when the player reaches what needs it.
    pub fn request_permission(&mut self, permission: Permission) -> PermissionState {
        if !self.has_mobile() {
            return PermissionState::Granted;
        }
        permission_state(host_call!(
            self,
            permission_request,
            permission_raw(permission)
        ))
    }

    /// Where `permission` stands, without asking.
    pub fn permission(&self, permission: Permission) -> PermissionState {
        if !self.has_mobile() {
            return PermissionState::Granted;
        }
        permission_state(host_call!(
            self,
            permission_state,
            permission_raw(permission)
        ))
    }

    /// Whether the app is in front.
    pub fn lifecycle(&self) -> Lifecycle {
        if !self.has_mobile() {
            return Lifecycle::Active;
        }
        match host_call!(self, app_lifecycle_state) {
            ACKEE_LIFECYCLE_INACTIVE => Lifecycle::Inactive,
            ACKEE_LIFECYCLE_BACKGROUND => Lifecycle::Background,
            _ => Lifecycle::Active,
        }
    }
}

fn permission_raw(permission: Permission) -> u32 {
    match permission {
        Permission::Microphone => ACKEE_PERMISSION_MICROPHONE,
        Permission::Camera => ACKEE_PERMISSION_CAMERA,
        Permission::Notifications => ACKEE_PERMISSION_NOTIFICATIONS,
    }
}

fn permission_state(raw: u32) -> PermissionState {
    match raw {
        ACKEE_PERMISSION_NOT_ASKED => PermissionState::NotAsked,
        ACKEE_PERMISSION_ASKING => PermissionState::Asking,
        ACKEE_PERMISSION_GRANTED => PermissionState::Granted,
        ACKEE_PERMISSION_DENIED => PermissionState::Denied,
        ACKEE_PERMISSION_RESTRICTED => PermissionState::Restricted,
        _ => PermissionState::Unavailable,
    }
}

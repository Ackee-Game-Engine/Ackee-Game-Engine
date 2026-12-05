//! ABI 1.54 engine functions (Phase 100A20, ADR 0135): touch and the phone as a platform.
//!
//! Fingers and gestures come from the [`Input`]'s [`Touches`](ackee_platform::touch::Touches),
//! in UI units as the mouse's position is. The rest reads and writes the [`Device`] resource the
//! platform layer fills (iOS's, Android's); a world without one is a desktop's, and answers as a
//! desktop does: no insets, no sensors, no haptics, always in front, turned the way the window
//! is. Permissions go through [`Permissions`]; without it everything is granted, as on a
//! desktop.

use ackee_abi_core::OptOut;
use ackee_core::math::Vec2;
use ackee_ecs::World;
use ackee_platform::Input;
use ackee_platform::device::{
    AppLifecycle, Device, DeviceOrientation, HapticKind, OrientationLock,
};
use ackee_platform::permissions::{Permission, PermissionState, Permissions};
use ackee_platform::touch::Gesture;
use ackee_scene::ui::UiCanvas;
use ackee_script_api::*;

use crate::api::HostState;

/// Physical pixels to UI units: the canvas's height over the window's, the player's UI scale
/// included, as [`crate::api_media::mouse_position`] converts.
fn ui_units(world: &World) -> f32 {
    let Some(window) = world.resource::<Input>().and_then(Input::window_size) else {
        return 1.0;
    };
    let scale = world.resource::<UiCanvas>().map_or(1.0, UiCanvas::scale);
    ackee_scene::ui::UI_HEIGHT / (window.y.max(1.0) * scale)
}

fn vec2(v: Vec2, units: f32) -> AckeeVec2 {
    AckeeVec2 {
        x: v.x * units,
        y: v.y * units,
    }
}

fn device(world: &mut World) -> &mut Device {
    if world.resource::<Device>().is_none() {
        world.insert_resource(Device::default());
    }
    world.resource_mut::<Device>().expect("inserted above")
}

pub(crate) fn touch_count(_: &mut HostState, world: &mut World) -> u32 {
    world
        .resource::<Input>()
        .map_or(0, |input| input.touches().count() as u32)
}

pub(crate) fn touch(
    _: &mut HostState,
    world: &mut World,
    index: u32,
    out: OptOut<'_, AckeeTouch>,
) -> bool {
    let units = ui_units(world);
    let Some(touch) = world
        .resource::<Input>()
        .and_then(|input| input.touches().get(index as usize).copied())
    else {
        return false;
    };
    out.set(AckeeTouch {
        id: touch.id,
        position: vec2(touch.position, units),
        start: vec2(touch.start, units),
        pressure: touch.pressure.unwrap_or(-1.0),
        reserved: 0,
    });
    true
}

pub(crate) fn gesture_next(
    _: &mut HostState,
    world: &mut World,
    index: u32,
    out: OptOut<'_, AckeeGesture>,
) -> bool {
    let units = ui_units(world);
    let Some(gesture) = world
        .resource::<Input>()
        .and_then(|input| input.touches().gestures().get(index as usize).copied())
    else {
        return false;
    };
    let zero = AckeeVec2 { x: 0.0, y: 0.0 };
    let (position, direction, value) = match gesture {
        Gesture::Tap { position }
        | Gesture::DoubleTap { position }
        | Gesture::LongPress { position } => (position, zero, 0.0),
        Gesture::Swipe {
            start,
            direction,
            distance,
        } => (start, vec2(direction, 1.0), distance * units),
        Gesture::Pinch { center, scale } => (center, zero, scale),
        Gesture::Rotate { center, radians } => (center, zero, radians),
    };
    out.set(AckeeGesture {
        kind: gesture.kind().index(),
        position: vec2(position, units),
        direction,
        value,
    });
    true
}

pub(crate) fn safe_area(
    _: &mut HostState,
    world: &mut World,
    out: OptOut<'_, AckeeInsets>,
) -> bool {
    if !out.is_some() {
        return false;
    }
    let units = ui_units(world);
    let [left, top, right, bottom] = world
        .resource::<Device>()
        .map_or([0.0; 4], |device| device.safe_area)
        .map(|inset| inset * units);
    out.set(AckeeInsets {
        left,
        top,
        right,
        bottom,
    });
    true
}

pub(crate) fn orientation(_: &mut HostState, world: &mut World) -> u32 {
    let window = world.resource::<Input>().and_then(Input::window_size);
    let device = world.resource::<Device>().cloned().unwrap_or_default();
    match device.orientation(window) {
        DeviceOrientation::Portrait => ACKEE_ORIENTATION_PORTRAIT,
        DeviceOrientation::PortraitUpsideDown => ACKEE_ORIENTATION_PORTRAIT_UPSIDE_DOWN,
        DeviceOrientation::LandscapeLeft => ACKEE_ORIENTATION_LANDSCAPE_LEFT,
        DeviceOrientation::LandscapeRight => ACKEE_ORIENTATION_LANDSCAPE_RIGHT,
    }
}

pub(crate) fn set_orientation(_: &mut HostState, world: &mut World, lock: u32) -> bool {
    let lock = match lock {
        ACKEE_ORIENTATION_LOCK_FREE => OrientationLock::Free,
        ACKEE_ORIENTATION_LOCK_PORTRAIT => OrientationLock::Portrait,
        ACKEE_ORIENTATION_LOCK_LANDSCAPE => OrientationLock::Landscape,
        _ => return false,
    };
    device(world).orientation_lock = lock;
    true
}

pub(crate) fn sensor_read(
    _: &mut HostState,
    world: &mut World,
    sensor: u32,
    out: OptOut<'_, AckeeVec3>,
) -> bool {
    let Some(device) = world.resource::<Device>() else {
        return false;
    };
    let reading = match sensor {
        ACKEE_SENSOR_ACCELEROMETER => device.accelerometer,
        ACKEE_SENSOR_GYROSCOPE => device.gyroscope,
        _ => None,
    };
    let Some([x, y, z]) = reading else {
        return false;
    };
    out.set(AckeeVec3 { x, y, z });
    true
}

pub(crate) fn haptic_play(_: &mut HostState, world: &mut World, kind: u32, intensity: f32) -> bool {
    let kind = match kind {
        ACKEE_HAPTIC_LIGHT => HapticKind::Light,
        ACKEE_HAPTIC_MEDIUM => HapticKind::Medium,
        ACKEE_HAPTIC_HEAVY => HapticKind::Heavy,
        ACKEE_HAPTIC_SUCCESS => HapticKind::Success,
        ACKEE_HAPTIC_WARNING => HapticKind::Warning,
        ACKEE_HAPTIC_ERROR => HapticKind::Error,
        ACKEE_HAPTIC_SELECTION => HapticKind::Selection,
        _ => return false,
    };
    if !intensity.is_finite() {
        return false;
    }
    world
        .resource_mut::<Device>()
        .is_some_and(|device| device.play_haptic(kind, intensity))
}

fn permission(raw: u32) -> Option<Permission> {
    match raw {
        ACKEE_PERMISSION_MICROPHONE => Some(Permission::Microphone),
        ACKEE_PERMISSION_CAMERA => Some(Permission::Camera),
        ACKEE_PERMISSION_NOTIFICATIONS => Some(Permission::Notifications),
        _ => None,
    }
}

fn permission_state_raw(state: PermissionState) -> u32 {
    match state {
        PermissionState::NotAsked => ACKEE_PERMISSION_NOT_ASKED,
        PermissionState::Asking => ACKEE_PERMISSION_ASKING,
        PermissionState::Granted => ACKEE_PERMISSION_GRANTED,
        PermissionState::Denied => ACKEE_PERMISSION_DENIED,
        PermissionState::Restricted => ACKEE_PERMISSION_RESTRICTED,
        PermissionState::Unavailable => ACKEE_PERMISSION_UNAVAILABLE,
    }
}

pub(crate) fn permission_request(_: &mut HostState, world: &mut World, raw: u32) -> u32 {
    let Some(permission) = permission(raw) else {
        return ACKEE_PERMISSION_UNAVAILABLE;
    };
    permission_state_raw(match world.resource_mut::<Permissions>() {
        Some(permissions) => permissions.request(permission),
        None => PermissionState::Granted,
    })
}

pub(crate) fn permission_state(_: &mut HostState, world: &mut World, raw: u32) -> u32 {
    let Some(permission) = permission(raw) else {
        return ACKEE_PERMISSION_UNAVAILABLE;
    };
    permission_state_raw(
        world
            .resource::<Permissions>()
            .map_or(PermissionState::Granted, |permissions| {
                permissions.state(permission)
            }),
    )
}

pub(crate) fn app_lifecycle_state(_: &mut HostState, world: &mut World) -> u32 {
    match world.resource::<Device>().map(|device| device.lifecycle) {
        Some(AppLifecycle::Inactive) => ACKEE_LIFECYCLE_INACTIVE,
        Some(AppLifecycle::Background) => ACKEE_LIFECYCLE_BACKGROUND,
        Some(AppLifecycle::Active) | None => ACKEE_LIFECYCLE_ACTIVE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_platform::permissions::DesktopPermissions;
    use ackee_platform::touch::TouchPhase;

    fn call<T>(world: &mut World, f: impl FnOnce(&mut HostState, &mut World) -> T) -> T {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        f(&mut state, world)
    }

    /// A 1440 by 1440 window: twice the UI's 720 units, so a pixel is half a unit.
    fn world_with_window() -> World {
        let mut world = World::new();
        let mut input = Input::default();
        input.set_window_size(Vec2::new(1440.0, 1440.0));
        world.insert_resource(input);
        world
    }

    #[test]
    fn fingers_and_gestures_are_in_ui_units() {
        let mut world = world_with_window();
        {
            let input = world.resource_mut::<Input>().unwrap();
            input.touch_event(7, TouchPhase::Started, Vec2::new(200.0, 400.0), Some(0.5));
        }
        assert_eq!(call(&mut world, touch_count), 1);
        let mut finger = AckeeTouch::default();
        assert!(call(&mut world, |s, w| touch(
            s,
            w,
            0,
            OptOut::to(Some(&mut finger))
        )));
        assert_eq!(finger.id, 7);
        assert_eq!((finger.position.x, finger.position.y), (100.0, 200.0));
        assert_eq!(finger.pressure, 0.5);
        assert!(!call(&mut world, |s, w| touch(
            s,
            w,
            1,
            OptOut::to(Some(&mut finger))
        )));

        // Lifting it at once is a tap where it was.
        {
            let input = world.resource_mut::<Input>().unwrap();
            input.touch_event(7, TouchPhase::Ended, Vec2::new(200.0, 400.0), None);
        }
        let mut gesture = AckeeGesture::default();
        assert!(call(&mut world, |s, w| gesture_next(
            s,
            w,
            0,
            OptOut::to(Some(&mut gesture))
        )));
        assert_eq!(gesture.kind, ACKEE_GESTURE_TAP);
        assert_eq!((gesture.position.x, gesture.position.y), (100.0, 200.0));
        assert!(!call(&mut world, |s, w| gesture_next(
            s,
            w,
            1,
            OptOut::to(Some(&mut gesture))
        )));
    }

    #[test]
    fn a_desktop_answers_as_a_desktop() {
        let mut world = world_with_window();
        let mut insets = AckeeInsets {
            left: 9.0,
            ..Default::default()
        };
        assert!(call(&mut world, |s, w| safe_area(
            s,
            w,
            OptOut::to(Some(&mut insets))
        )));
        assert_eq!(insets, AckeeInsets::default());
        // Square counts as landscape.
        assert_eq!(
            call(&mut world, orientation),
            ACKEE_ORIENTATION_LANDSCAPE_LEFT
        );
        let mut reading = AckeeVec3::default();
        assert!(!call(&mut world, |s, w| {
            sensor_read(
                s,
                w,
                ACKEE_SENSOR_ACCELEROMETER,
                OptOut::to(Some(&mut reading)),
            )
        }));
        assert!(!call(&mut world, |s, w| haptic_play(
            s,
            w,
            ACKEE_HAPTIC_HEAVY,
            1.0
        )));
        assert_eq!(
            call(&mut world, |s, w| permission_request(
                s,
                w,
                ACKEE_PERMISSION_MICROPHONE
            )),
            ACKEE_PERMISSION_GRANTED
        );
        assert_eq!(
            call(&mut world, |s, w| permission_state(s, w, 99)),
            ACKEE_PERMISSION_UNAVAILABLE
        );
        assert_eq!(
            call(&mut world, app_lifecycle_state),
            ACKEE_LIFECYCLE_ACTIVE
        );
        assert!(call(&mut world, |s, w| set_orientation(
            s,
            w,
            ACKEE_ORIENTATION_LOCK_PORTRAIT
        )));
        assert!(!call(&mut world, |s, w| set_orientation(s, w, 7)));
        assert_eq!(
            world.resource::<Device>().unwrap().orientation_lock,
            OrientationLock::Portrait
        );
    }

    #[test]
    fn a_phone_answers_from_its_device() {
        let mut world = world_with_window();
        world.insert_resource(Device {
            safe_area: [0.0, 94.0, 0.0, 68.0],
            orientation: Some(DeviceOrientation::LandscapeRight),
            accelerometer: Some([0.0, -1.0, 0.0]),
            has_haptics: true,
            lifecycle: AppLifecycle::Inactive,
            ..Default::default()
        });
        let mut insets = AckeeInsets::default();
        assert!(call(&mut world, |s, w| safe_area(
            s,
            w,
            OptOut::to(Some(&mut insets))
        )));
        assert_eq!((insets.top, insets.bottom), (47.0, 34.0));
        assert_eq!(
            call(&mut world, orientation),
            ACKEE_ORIENTATION_LANDSCAPE_RIGHT
        );
        let mut reading = AckeeVec3::default();
        assert!(call(&mut world, |s, w| {
            sensor_read(
                s,
                w,
                ACKEE_SENSOR_ACCELEROMETER,
                OptOut::to(Some(&mut reading)),
            )
        }));
        assert_eq!(reading.y, -1.0);
        assert!(!call(&mut world, |s, w| {
            sensor_read(s, w, ACKEE_SENSOR_GYROSCOPE, OptOut::to(Some(&mut reading)))
        }));
        assert!(call(&mut world, |s, w| haptic_play(
            s,
            w,
            ACKEE_HAPTIC_SUCCESS,
            0.5
        )));
        assert!(!call(&mut world, |s, w| haptic_play(
            s,
            w,
            ACKEE_HAPTIC_SUCCESS,
            f32::NAN
        )));
        assert_eq!(
            world.resource_mut::<Device>().unwrap().take_haptics(),
            [(HapticKind::Success, 0.5)]
        );
        assert_eq!(
            call(&mut world, app_lifecycle_state),
            ACKEE_LIFECYCLE_INACTIVE
        );

        // A camera with no reason in `[permissions]` is not the player's to grant.
        world.insert_resource(Permissions::new(
            Box::new(DesktopPermissions),
            Default::default(),
        ));
        assert_eq!(
            call(&mut world, |s, w| permission_request(
                s,
                w,
                ACKEE_PERMISSION_CAMERA
            )),
            ACKEE_PERMISSION_UNAVAILABLE
        );
        assert_eq!(
            call(&mut world, |s, w| permission_state(
                s,
                w,
                ACKEE_PERMISSION_NOTIFICATIONS
            )),
            ACKEE_PERMISSION_GRANTED
        );
    }
}

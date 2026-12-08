//! ABI 1.54 from gameplay code (`Handheld` in the Rust probe, `CppHandheld` in the C++ one):
//! touch and the phone as a platform (Phase 100A20, ADR 0135).

use std::collections::BTreeMap;

use ackee_core::math::Vec2;
use ackee_ecs::World;
use ackee_platform::Input;
use ackee_platform::device::{
    AppLifecycle, Device, DeviceOrientation, HapticKind, OrientationLock,
};
use ackee_platform::permissions::{DesktopPermissions, Permission, Permissions};
use ackee_platform::touch::TouchPhase;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// Runs the probe's 1.54 function on a phone held landscape right, a tap made and a finger
/// down, and checks what it read; returns every property for the caller to compare with the
/// other language's run.
pub fn check_handheld(
    host: &mut ScriptHost,
    world: &mut World,
    type_name: &str,
) -> Vec<(String, PropertyValue)> {
    // A 1440-pixel-tall window: a pixel is half a UI unit.
    let mut input = Input::default();
    input.set_window_size(Vec2::new(2560.0, 1440.0));
    input.touch_event(9, TouchPhase::Started, Vec2::new(600.0, 200.0), None);
    input.touch_event(9, TouchPhase::Ended, Vec2::new(600.0, 200.0), None);
    input.touch_event(7, TouchPhase::Started, Vec2::new(200.0, 400.0), Some(0.5));
    world.insert_resource(input);
    world.insert_resource(Device {
        safe_area: [0.0, 94.0, 0.0, 68.0],
        orientation: Some(DeviceOrientation::LandscapeRight),
        accelerometer: Some([0.0, -1.0, 0.0]),
        has_haptics: true,
        lifecycle: AppLifecycle::Inactive,
        ..Default::default()
    });
    // A reason for the microphone and none for the camera.
    let reasons = BTreeMap::from([(Permission::Microphone, "Voice chat".to_owned())]);
    world.insert_resource(Permissions::new(Box::new(DesktopPermissions), reasons));

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "feel", &[])
        .unwrap_or_else(|error| panic!("{type_name}.feel: {error}"));

    let names = [
        "has",
        "touches",
        "touch_id",
        "touch_x",
        "touch_y",
        "start_x",
        "start_y",
        "pressure",
        "gestures",
        "gesture_kind",
        "gesture_x",
        "gesture_y",
        "inset_top",
        "inset_bottom",
        "orientation",
        "locked",
        "accelerometer",
        "accelerometer_y",
        "gyroscope",
        "buzzed",
        "microphone",
        "camera",
        "lifecycle",
        "device",
    ];
    let properties: Vec<(String, PropertyValue)> = names
        .iter()
        .map(|name| {
            let value = host
                .get_property(world, entity, type_name, name)
                .unwrap_or_else(|| panic!("{type_name}.{name}"));
            (name.to_string(), value)
        })
        .collect();
    let get = |name: &str| {
        properties
            .iter()
            .find(|(n, _)| n == name)
            .unwrap()
            .1
            .clone()
    };
    let int = PropertyValue::I32;
    let float = PropertyValue::F32;
    let yes = PropertyValue::Bool(true);
    let no = PropertyValue::Bool(false);
    for (name, value) in [
        ("has", yes.clone()),
        ("touches", int(1)),
        ("touch_id", int(7)),
        ("touch_x", float(100.0)),
        ("touch_y", float(200.0)),
        ("start_x", float(100.0)),
        ("start_y", float(200.0)),
        ("pressure", float(0.5)),
        ("gestures", int(1)),
        (
            "gesture_kind",
            int(ackee_script_api::ACKEE_GESTURE_TAP as i32),
        ),
        ("gesture_x", float(300.0)),
        ("gesture_y", float(100.0)),
        ("inset_top", float(47.0)),
        ("inset_bottom", float(34.0)),
        (
            "orientation",
            int(ackee_script_api::ACKEE_ORIENTATION_LANDSCAPE_RIGHT as i32),
        ),
        ("locked", yes.clone()),
        ("accelerometer", yes.clone()),
        ("accelerometer_y", float(-1.0)),
        ("gyroscope", no),
        ("buzzed", yes),
        (
            "microphone",
            int(ackee_script_api::ACKEE_PERMISSION_GRANTED as i32),
        ),
        (
            "camera",
            int(ackee_script_api::ACKEE_PERMISSION_UNAVAILABLE as i32),
        ),
        (
            "lifecycle",
            int(ackee_script_api::ACKEE_LIFECYCLE_INACTIVE as i32),
        ),
        (
            "device",
            int(ackee_script_api::ACKEE_INPUT_DEVICE_TOUCH as i32),
        ),
    ] {
        assert_eq!(get(name), value, "{type_name}.{name}");
    }
    let mut device = world.remove_resource::<Device>().unwrap();
    assert_eq!(
        device.orientation_lock,
        OrientationLock::Landscape,
        "{type_name}"
    );
    assert_eq!(
        device.take_haptics(),
        [(HapticKind::Medium, 0.5)],
        "{type_name}"
    );
    world.remove_resource::<Permissions>();
    world.remove_resource::<Input>();
    properties
}

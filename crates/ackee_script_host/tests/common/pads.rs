//! The ABI 1.17 gamepad scenario, run identically from the Rust and C++ probes.
//!
//! One PlayStation pad in slot 2, the player's: south held since last frame, north pressed
//! this frame, east tapped inside it, the left stick pushed up and right, the right stick
//! resting inside its deadzone, the right trigger half pulled and the mouse wheel a notch
//! toward the player. The input map binds "Jump"
//! to space and south, and "Move" to W and S and the left stick.

#![allow(dead_code)]

use ackee_core::math::Vec2;
use ackee_ecs::World;
use ackee_platform::{
    AnalogBinding, AxisBinding, Binding, Input, InputMap, KeyCode, PadAxis, PadButton, PadFamily,
    PadStick,
};
use ackee_reflect::PropertyValue;
use ackee_script_host::ScriptHost;

fn map() -> InputMap {
    let mut map = InputMap::default();
    map.actions.insert(
        "Jump".into(),
        vec![
            Binding::Key(KeyCode::Space),
            Binding::PadButton(PadButton::South),
        ],
    );
    map.axes.insert(
        "Move".into(),
        AxisBinding {
            negative: vec![Binding::Key(KeyCode::KeyS)],
            positive: vec![Binding::Key(KeyCode::KeyW)],
            analog: vec![AnalogBinding {
                axis: PadAxis::LeftStickY,
                scale: 1.0,
            }],
        },
    );
    map
}

fn add_pad(world: &mut World) {
    let mut input = Input::default();
    input.connect_pad(2, PadFamily::PlayStation, true);
    input.set_pad_button(2, PadButton::South, true);
    input.end_frame();
    input.set_pad_button(2, PadButton::North, true);
    input.set_pad_button(2, PadButton::East, true);
    input.set_pad_button(2, PadButton::East, false);
    input.set_pad_axis(2, PadAxis::LeftStickX, 0.6);
    input.set_pad_axis(2, PadAxis::LeftStickY, 0.8);
    input.set_pad_axis(2, PadAxis::RightStickX, 0.1);
    input.set_pad_axis(2, PadAxis::RightTrigger, 0.5);
    // A notch of the wheel toward the player. The pad was touched last all the same: the
    // wheel came first.
    input.add_scroll(Vec2::new(0.0, -1.0));
    input.set_pad_button(2, PadButton::West, true);
    world.insert_resource(input);
    world.insert_resource(map());
}

/// Drives every ABI 1.17 call from `type_name` and checks what it saw and what the engine did.
pub fn check_pads(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    add_pad(world);
    let entity = world.spawn_bundle(ackee_scene::Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    let call = |host: &mut ScriptHost, world: &mut World, name: &str| {
        host.call_function(world, entity, type_name, name, &[])
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"));
    };
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let flag = |host: &ScriptHost, world: &World, name: &str| {
        matches!(get(host, world, name), PropertyValue::Bool(true))
    };
    let float = |host: &ScriptHost, world: &World, name: &str| match get(host, world, name) {
        PropertyValue::F32(v) => v,
        other => panic!("expected an f32 from {name}, got {other:?}"),
    };
    let int = |host: &ScriptHost, world: &World, name: &str| match get(host, world, name) {
        PropertyValue::I32(v) => v,
        other => panic!("expected an i32 from {name}, got {other:?}"),
    };

    call(host, world, "read");
    let input = world.resource::<Input>().unwrap().clone();
    assert_eq!(int(host, world, "count"), 1);
    assert!(flag(host, world, "connected") && flag(host, world, "slot2"));
    assert!(!flag(host, world, "slot5"), "slot 5 is empty");
    assert!(flag(host, world, "south_down"), "held since last frame");
    assert!(flag(host, world, "north_pressed"));
    assert!(
        flag(host, world, "east_released"),
        "a tap inside the frame is released too"
    );
    assert!(
        flag(host, world, "trigger_down"),
        "half a trigger is past the threshold"
    );
    assert_eq!(
        float(host, world, "trigger"),
        input.pad_axis(PadAxis::RightTrigger)
    );
    let stick = input.pad_stick(PadStick::Left);
    assert_eq!(
        Vec2::new(float(host, world, "stick_x"), float(host, world, "stick_y")),
        stick
    );
    assert!(
        (stick.length() - 1.0).abs() < 1e-5,
        "full deflection: {stick:?}"
    );
    assert_eq!(float(host, world, "look_x"), 0.0, "inside the deadzone");
    assert_eq!(
        int(host, world, "family"),
        3,
        "ACKEE_PAD_FAMILY_PLAYSTATION"
    );
    assert!(flag(host, world, "on_pad"), "the pad was touched last");
    assert!(flag(host, world, "jump_pad") && flag(host, world, "jump_keys"));
    assert_eq!(int(host, world, "move_pad"), 1, "the stick, once");
    assert_eq!(
        float(host, world, "wheel_y"),
        -1.0,
        "a notch toward the player"
    );

    call(host, world, "shake");
    assert!(flag(host, world, "rumbled"));
    assert!(!flag(host, world, "rumbled_nothing"), "no pad, no rumble");
    let input = world.resource::<Input>().unwrap();
    let rumble = input
        .pending_rumble(2)
        .expect("the player's pad was asked to rumble");
    assert_eq!(
        (rumble.strong, rumble.weak, rumble.seconds),
        (0.75, 0.25, 0.2)
    );
    let settings = input.pad_settings();
    assert_eq!(
        (settings.stick_deadzone, settings.trigger_press),
        (0.2, 0.4)
    );
    // With the threshold at 0.4, half a trigger (0.47 past its own deadzone) is still held.
    assert!(input.pad_down(PadButton::RightTrigger));
}

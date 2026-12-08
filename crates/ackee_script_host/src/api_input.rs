//! ABI 1.17 engine functions: gamepads, the device the player last touched, binding names for
//! button prompts, and the mouse wheel.
//!
//! Reads go through [`with_host_parallel_safe`]: they only read the frame's input. Rumble and
//! the deadzones change it, so they are refused in a parallel tick like any other write.

use crate::api::HostState;
use ackee_abi_core::{OptOut, TextOut};
use ackee_ecs::World;

use ackee_platform::{
    Input, InputDevice, InputMap, KeyboardLayout, PadAxis, PadButton, PadSettings, PadState,
    PadStick, TextCapture,
};
use ackee_script_api::*;

/// Reads the numbered pad (`ACKEE_PAD_PLAYER` or 1 to 8) of the frame's input.
fn read_pad<T>(world: &World, pad: u32, default: T, f: impl FnOnce(&PadState) -> T) -> T
where
    T: Copy,
{
    let Some(input) = world.resource::<Input>() else {
        return default;
    };
    match input.resolve_pad(pad).and_then(|slot| input.pad(slot)) {
        Some(state) => f(state),
        None => default,
    }
}

pub(crate) fn pad_count(_: &mut HostState, world: &mut World) -> u32 {
    world
        .resource::<Input>()
        .map_or(0, |input| input.pad_count() as u32)
}

pub(crate) fn pad_connected(_: &mut HostState, world: &mut World, pad: u32) -> bool {
    read_pad(world, pad, false, PadState::connected)
}

pub(crate) fn pad_button_down(_: &mut HostState, world: &mut World, pad: u32, button: u32) -> bool {
    let Some(button) = PadButton::from_index(button) else {
        return false;
    };
    read_pad(world, pad, false, |p| p.button_down(button))
}

pub(crate) fn pad_button_pressed(
    _: &mut HostState,
    world: &mut World,
    pad: u32,
    button: u32,
) -> bool {
    let Some(button) = PadButton::from_index(button) else {
        return false;
    };
    read_pad(world, pad, false, |p| p.button_pressed(button))
}

pub(crate) fn pad_button_released(
    _: &mut HostState,
    world: &mut World,
    pad: u32,
    button: u32,
) -> bool {
    let Some(button) = PadButton::from_index(button) else {
        return false;
    };
    read_pad(world, pad, false, |p| p.button_released(button))
}

pub(crate) fn pad_axis(_: &mut HostState, world: &mut World, pad: u32, axis: u32) -> f32 {
    let Some(axis) = PadAxis::from_index(axis) else {
        return 0.0;
    };
    read_pad(world, pad, 0.0, |p| p.axis(axis))
}

pub(crate) fn pad_stick(
    _: &mut HostState,
    world: &mut World,
    pad: u32,
    stick: u32,
    out: OptOut<'_, AckeeVec2>,
) {
    let stick = match stick {
        ACKEE_PAD_STICK_LEFT => Some(PadStick::Left),
        ACKEE_PAD_STICK_RIGHT => Some(PadStick::Right),
        _ => None,
    };
    let value = stick.map_or([0.0; 2], |stick| {
        read_pad(world, pad, [0.0; 2], |p| {
            let v = p.stick(stick);
            [v.x, v.y]
        })
    });
    out.set(AckeeVec2 {
        x: value[0],
        y: value[1],
    });
}

pub(crate) fn pad_family(_: &mut HostState, world: &mut World, pad: u32) -> u32 {
    read_pad(world, pad, ACKEE_PAD_FAMILY_NONE, |p| p.family().code())
}

pub(crate) fn pad_rumble(
    _: &mut HostState,
    world: &mut World,
    pad: u32,
    strong: f32,
    weak: f32,
    seconds: f32,
) -> bool {
    let Some(input) = world.resource_mut::<Input>() else {
        return false;
    };
    let Some(slot) = input.resolve_pad(pad) else {
        return false;
    };
    input.rumble(slot, strong, weak, seconds);
    true
}

pub(crate) fn pad_set_deadzones(
    _: &mut HostState,
    world: &mut World,
    stick_deadzone: f32,
    trigger_threshold: f32,
) {
    if let Some(input) = world.resource_mut::<Input>() {
        let clean = |v: f32, low: f32, high: f32, default: f32| {
            if v.is_finite() {
                v.clamp(low, high)
            } else {
                default
            }
        };
        let defaults = PadSettings::default();
        input.set_pad_settings(PadSettings {
            stick_deadzone: clean(stick_deadzone, 0.0, 0.9, defaults.stick_deadzone),
            trigger_press: clean(trigger_threshold, 0.05, 1.0, defaults.trigger_press),
            ..input.pad_settings()
        });
    }
}

pub(crate) fn last_input_device(_: &mut HostState, world: &mut World) -> u32 {
    match world.resource::<Input>().map(Input::last_device) {
        Some(InputDevice::Gamepad) => ACKEE_INPUT_DEVICE_GAMEPAD,
        Some(InputDevice::Touch) => ACKEE_INPUT_DEVICE_TOUCH,
        _ => ACKEE_INPUT_DEVICE_KEYBOARD_MOUSE,
    }
}

pub(crate) fn input_binding_name(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    device: u32,
    index: u32,
    out: TextOut<'_>,
) -> usize {
    let device = match device {
        ACKEE_INPUT_DEVICE_KEYBOARD_MOUSE => InputDevice::KeyboardMouse,
        ACKEE_INPUT_DEVICE_GAMEPAD => InputDevice::Gamepad,
        ACKEE_INPUT_DEVICE_TOUCH => InputDevice::Touch,
        _ => return 0,
    };
    let Some(map) = world.resource::<InputMap>() else {
        return 0;
    };
    let names = map.binding_names(name, device);
    let Some(binding) = names.get(index as usize) else {
        return 0;
    };
    out.put(binding)
}

// ----- ABI 1.22: typed text and key labels -------------------------------------------------

pub(crate) fn input_text(_: &mut HostState, world: &mut World, out: TextOut<'_>) -> usize {
    let text = world.resource::<Input>().map_or("", Input::text);
    out.put(text)
}

pub(crate) fn input_text_capture(_: &mut HostState, world: &mut World, on: bool) {
    if world.resource::<TextCapture>().is_none() {
        world.insert_resource(TextCapture::default());
    }
    world
        .resource_mut::<TextCapture>()
        .expect("inserted above")
        .wanted = on;
}

pub(crate) fn input_key_label(
    _: &mut HostState,
    world: &mut World,
    key: u32,
    out: TextOut<'_>,
) -> usize {
    let Some(key) = crate::api::key_code(key) else {
        return 0;
    };
    let label = match world.resource::<KeyboardLayout>() {
        Some(layout) => layout.label(key),
        None => ackee_platform::text_input::us_label(key),
    };
    out.put(&label)
}

pub(crate) fn mouse_wheel(_: &mut HostState, world: &mut World, out: OptOut<'_, AckeeVec2>) {
    let wheel = world.resource::<Input>().map_or([0.0, 0.0], |input| {
        let wheel = input.scroll_delta();
        [wheel.x, wheel.y]
    });
    out.set(AckeeVec2 {
        x: wheel[0],
        y: wheel[1],
    });
}

/// The ABI's family codes and the platform's, checked against each other.
#[cfg(test)]
mod tests {
    use super::*;
    use ackee_platform::PadFamily;

    #[test]
    fn codes_match_the_platform() {
        assert_eq!(PadFamily::Generic.code(), ACKEE_PAD_FAMILY_GENERIC);
        assert_eq!(PadFamily::Xbox.code(), ACKEE_PAD_FAMILY_XBOX);
        assert_eq!(PadFamily::PlayStation.code(), ACKEE_PAD_FAMILY_PLAYSTATION);
        assert_eq!(PadFamily::Nintendo.code(), ACKEE_PAD_FAMILY_NINTENDO);
        assert_eq!(PadButton::South.index(), ACKEE_PAD_BUTTON_SOUTH);
        assert_eq!(
            PadButton::LeftTrigger.index(),
            ACKEE_PAD_BUTTON_LEFT_TRIGGER
        );
        assert_eq!(PadButton::Select.index(), ACKEE_PAD_BUTTON_SELECT);
        assert_eq!(PadButton::DPadRight.index(), ACKEE_PAD_BUTTON_DPAD_RIGHT);
        assert_eq!(PadButton::ALL.len() as u32, ACKEE_PAD_BUTTON_DPAD_RIGHT + 1);
        assert_eq!(PadAxis::RightStickY.index(), ACKEE_PAD_AXIS_RIGHT_Y);
        assert_eq!(PadAxis::RightTrigger.index(), ACKEE_PAD_AXIS_RIGHT_TRIGGER);
        assert_eq!(ackee_platform::MAX_PADS as u32, ACKEE_PAD_MAX);
    }
}

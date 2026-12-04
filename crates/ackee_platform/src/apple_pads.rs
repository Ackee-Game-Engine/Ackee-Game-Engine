//! Gamepads through Apple's GameController framework (Phase 100A17), on macOS and iOS.
//!
//! gilrs has no iOS backend, and on a Mac it reads pads through IOKit without their haptics,
//! adaptive triggers or motion sensors. GameController has all of them for the pads Apple
//! supports: DualSense and DualShock 4, Xbox, Switch Pro and MFi pads. On iOS it is the only
//! way to read a pad; on a Mac it takes the pads it knows and gilrs keeps the rest
//! ([`ApplePads::claims`]).
//!
//! Each frame [`ApplePads::poll`] lists `GCController.controllers`, connects and disconnects
//! slots to match, and copies each pad's extended gamepad profile into [`Input`], only what
//! changed. Rumble and haptic pulses play through the pad's Core Haptics engines, one for each
//! handle; a DualSense's trigger effects through its adaptive triggers.
//!
//! Every call into the framework is made on the thread that runs the event loop, which on
//! both platforms is the main thread, as GameController asks.

use std::ffi::{CStr, c_char};
use std::ptr::NonNull;

use objc2::msg_send;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};

use crate::gamepad::{
    HapticPulse, MAX_PADS, PadAxis, PadButton, PadCapabilities, PadFamily, PadMotion, TriggerEffect,
};
use crate::{Input, Rumble};

#[link(name = "GameController", kind = "framework")]
unsafe extern "C" {
    static GCHapticsLocalityDefault: &'static AnyObject;
    static GCHapticsLocalityLeftHandle: &'static AnyObject;
    static GCHapticsLocalityRightHandle: &'static AnyObject;
}

#[link(name = "CoreHaptics", kind = "framework")]
unsafe extern "C" {
    static CHHapticEventTypeHapticContinuous: &'static AnyObject;
    static CHHapticEventParameterIDHapticIntensity: &'static AnyObject;
    static CHHapticEventParameterIDHapticSharpness: &'static AnyObject;
}

/// The standard gravity, to turn GameController's accelerations in g into m/s².
const GRAVITY: f32 = 9.806_65;

/// A pad GameController gave a slot.
struct Pad {
    controller: Retained<AnyObject>,
    /// Its extended gamepad profile, which every pad Ackee reads has.
    profile: Retained<AnyObject>,
    /// What the pad calls itself (`vendorName`): "DualSense Wireless Controller".
    name: String,
    /// What kind of pad GameController says it is (`productCategory`): "DualSense", "Xbox One".
    /// The iOS Simulator passes the Mac's pad through as "Gamepad", with this still telling.
    category: String,
    dualsense: bool,
    /// Core Haptics engines for the left and right handles, made when first played.
    engines: [Option<Retained<AnyObject>>; 2],
    /// What each engine is playing, kept so the next rumble can stop it.
    players: [Option<Retained<AnyObject>>; 2],
}

/// The pads GameController reads, by slot.
pub(crate) struct ApplePads {
    controller_class: Option<&'static AnyClass>,
    dualsense_class: Option<&'static AnyClass>,
    slots: [Option<Pad>; MAX_PADS],
}

impl std::fmt::Debug for ApplePads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApplePads")
            .field("available", &self.controller_class.is_some())
            .field(
                "pads",
                &self
                    .slots
                    .iter()
                    .map(|p| p.as_ref().map(|p| p.name.as_str()))
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl ApplePads {
    pub(crate) fn new() -> Self {
        let controller_class = AnyClass::get(c"GCController");
        if controller_class.is_none() {
            ackee_core::log::info!("GameController is not available: no pads through it");
        }
        Self {
            controller_class,
            dualsense_class: AnyClass::get(c"GCDualSenseGamepad"),
            slots: Default::default(),
        }
    }

    /// One that reads no pads, for runs that must not read the machine's.
    pub(crate) fn disabled() -> Self {
        Self {
            controller_class: None,
            dualsense_class: None,
            slots: Default::default(),
        }
    }

    /// Whether GameController is there to read pads.
    pub(crate) fn available(&self) -> bool {
        self.controller_class.is_some()
    }

    /// Whether the pad in `slot` is GameController's.
    pub(crate) fn holds(&self, slot: usize) -> bool {
        self.slots.get(slot).is_some_and(Option::is_some)
    }

    /// Whether a pad another backend sees is one of GameController's: the same name as one it
    /// reads, or a PlayStation pad, which GameController reads on every macOS Ackee supports
    /// (so the two never hold it at once, even in the frames before GameController lists it).
    pub(crate) fn claims(&self, os_name: &str, vendor: Option<u16>) -> bool {
        self.controller_class.is_some()
            && (vendor == Some(0x054C)
                || self.slots.iter().flatten().any(|pad| pad.name == os_name))
    }

    /// Matches the slots to `GCController.controllers` and, with `reading`, copies each pad's
    /// state into `input`. `taken` says which slots another backend holds.
    pub(crate) fn poll(&mut self, input: &mut Input, reading: bool, taken: impl Fn(usize) -> bool) {
        let Some(class) = self.controller_class else {
            return;
        };
        let controllers = controllers(class);
        // Pads that went.
        for (slot, held) in self.slots.iter_mut().enumerate() {
            let gone = held.as_ref().is_some_and(|pad| {
                !controllers
                    .iter()
                    .any(|c| Retained::as_ptr(c) == Retained::as_ptr(&pad.controller))
            });
            if gone {
                ackee_core::log::info!(slot, "gamepad disconnected");
                *held = None;
                input.disconnect_pad(slot);
            }
        }
        // Pads that came.
        for controller in controllers {
            let known = self
                .slots
                .iter()
                .flatten()
                .any(|pad| Retained::as_ptr(&pad.controller) == Retained::as_ptr(&controller));
            if known {
                continue;
            }
            let Some(slot) = (0..MAX_PADS).find(|&s| self.slots[s].is_none() && !taken(s)) else {
                continue;
            };
            let Some(pad) = self.connect(controller) else {
                continue;
            };
            let family = PadFamily::recognise(&format!("{} {}", pad.name, pad.category), None);
            let haptics = has_haptics(&pad.controller);
            let capabilities = PadCapabilities {
                motion: start_motion(&pad.controller),
                adaptive_triggers: pad.dualsense,
                hd_haptics: haptics,
            };
            ackee_core::log::info!(
                slot,
                name = pad.name,
                category = pad.category,
                ?family,
                rumble = haptics,
                ?capabilities,
                "gamepad connected through GameController"
            );
            input.connect_pad_identified(slot, family, haptics, Some(identity(&pad.name)));
            input.set_pad_capabilities(slot, capabilities);
            self.slots[slot] = Some(pad);
        }
        if !reading {
            return;
        }
        for (slot, pad) in self.slots.iter().enumerate() {
            if let Some(pad) = pad {
                sync(input, slot, pad);
            }
        }
    }

    fn connect(&self, controller: Retained<AnyObject>) -> Option<Pad> {
        // SAFETY: `extendedGamepad` and `vendorName` are GCController properties returning
        // an object or nil; `isKindOfClass:` is NSObject's, given a class.
        let (profile, name, category, dualsense) = unsafe {
            let profile: Option<Retained<AnyObject>> = msg_send![&*controller, extendedGamepad];
            let profile = profile?;
            let name: Option<Retained<AnyObject>> = msg_send![&*controller, vendorName];
            let category: Option<Retained<AnyObject>> = msg_send![&*controller, productCategory];
            let dualsense: bool = match self.dualsense_class {
                Some(class) => msg_send![&*profile, isKindOfClass: class],
                None => false,
            };
            (profile, name, category, dualsense)
        };
        Some(Pad {
            name: name.as_deref().map(string).unwrap_or_default(),
            category: category.as_deref().map(string).unwrap_or_default(),
            controller,
            profile,
            dualsense,
            engines: Default::default(),
            players: Default::default(),
        })
    }

    /// Plays what games asked of the pads this backend holds, at the end of a frame.
    pub(crate) fn play(&mut self, input: &mut Input) {
        for (slot, pad) in self.slots.iter_mut().enumerate() {
            let Some(pad) = pad else {
                continue;
            };
            let [left, right] = input.take_trigger_effects(slot);
            if pad.dualsense {
                for (trigger, effect) in [(LeftTrigger, left), (RightTrigger, right)] {
                    if let Some(effect) = effect {
                        set_trigger(&pad.profile, trigger, effect);
                    }
                }
            }
            for pulse in input.take_haptics(slot) {
                pad.pulse(pulse);
            }
            if let Some(rumble) = input.take_rumble(slot) {
                pad.rumble(rumble);
            }
        }
    }
}

impl Pad {
    /// A rumble: the strong motor's share on the left handle, low and dull, the weak one's on
    /// the right, higher. A new rumble replaces the last; a silent one stops it.
    fn rumble(&mut self, rumble: Rumble) {
        let seconds = f64::from(rumble.seconds.max(0.0));
        for (side, strength, sharpness) in [(0, rumble.strong, 0.15), (1, rumble.weak, 0.6)] {
            self.stop(side);
            if seconds > 0.0 && strength > 0.0 {
                self.play_side(side, strength.clamp(0.0, 1.0), sharpness, seconds);
            }
        }
    }

    /// A short, sharp pulse on one handle (the DualSense's voice coils).
    fn pulse(&mut self, pulse: HapticPulse) {
        let side = usize::from(pulse.right);
        self.stop(side);
        if pulse.seconds > 0.0 && pulse.strength > 0.0 {
            self.play_side(side, pulse.strength, 0.9, f64::from(pulse.seconds));
        }
    }

    fn stop(&mut self, side: usize) {
        if let Some(player) = self.players[side].take() {
            // SAFETY: `stopAtTime:error:` on a CHHapticPatternPlayer; time 0 is now, and a
            // null error pointer is allowed.
            let _: bool = unsafe {
                msg_send![&*player, stopAtTime: 0.0f64, error: std::ptr::null_mut::<*mut AnyObject>()]
            };
        }
    }

    fn play_side(&mut self, side: usize, intensity: f32, sharpness: f32, seconds: f64) {
        if self.engines[side].is_none() {
            self.engines[side] = engine(&self.controller, side);
        }
        let Some(engine) = &self.engines[side] else {
            return;
        };
        match continuous(engine, intensity, sharpness, seconds) {
            Some(player) => self.players[side] = Some(player),
            None => {
                // An engine the system stopped (the app went to the background) is made again
                // for the next rumble.
                ackee_core::log::debug!(side, "the pad's haptics did not play");
                self.engines[side] = None;
            }
        }
    }
}

/// The controllers GameController lists now, those with an extended gamepad profile.
fn controllers(class: &AnyClass) -> Vec<Retained<AnyObject>> {
    // SAFETY: `+[GCController controllers]` returns an NSArray of GCController, read within
    // its count.
    unsafe {
        let list: Retained<AnyObject> = msg_send![class, controllers];
        let count: usize = msg_send![&*list, count];
        (0..count)
            .map(|i| msg_send![&*list, objectAtIndex: i])
            .collect()
    }
}

fn has_haptics(controller: &AnyObject) -> bool {
    // SAFETY: `haptics` is a GCController property returning a GCDeviceHaptics or nil.
    let haptics: Option<Retained<AnyObject>> = unsafe { msg_send![controller, haptics] };
    haptics.is_some()
}

/// Turns the pad's motion sensors on where they wait to be asked (a DualSense's do). Whether
/// it has them.
fn start_motion(controller: &AnyObject) -> bool {
    // SAFETY: `motion` is a GCController property returning a GCMotion or nil; the two BOOL
    // properties are GCMotion's.
    unsafe {
        let motion: Option<Retained<AnyObject>> = msg_send![controller, motion];
        let Some(motion) = motion else {
            return false;
        };
        let manual: bool = msg_send![&*motion, sensorsRequireManualActivation];
        if manual {
            let _: () = msg_send![&*motion, setSensorsActive: true];
        }
        true
    }
}

/// A Core Haptics engine for one handle of the pad, started.
fn engine(controller: &AnyObject, side: usize) -> Option<Retained<AnyObject>> {
    // SAFETY: `haptics` returns a GCDeviceHaptics or nil; `createEngineWithLocality:` takes
    // one of the GCHapticsLocality strings and returns a CHHapticEngine or nil (a pad without
    // that handle); `startAndReturnError:` takes a null error pointer.
    unsafe {
        let haptics: Option<Retained<AnyObject>> = msg_send![controller, haptics];
        let haptics = haptics?;
        let handle = if side == 0 {
            GCHapticsLocalityLeftHandle
        } else {
            GCHapticsLocalityRightHandle
        };
        let engine: Option<Retained<AnyObject>> =
            msg_send![&*haptics, createEngineWithLocality: handle];
        let engine: Option<Retained<AnyObject>> = match engine {
            Some(engine) => Some(engine),
            None => msg_send![&*haptics, createEngineWithLocality: GCHapticsLocalityDefault],
        };
        let engine = engine?;
        let started: bool = msg_send![
            &*engine,
            startAndReturnError: std::ptr::null_mut::<*mut AnyObject>()
        ];
        started.then_some(engine)
    }
}

/// Plays one continuous haptic event on `engine` now, and returns its player.
fn continuous(
    engine: &AnyObject,
    intensity: f32,
    sharpness: f32,
    seconds: f64,
) -> Option<Retained<AnyObject>> {
    let parameter = AnyClass::get(c"CHHapticEventParameter")?;
    let event = AnyClass::get(c"CHHapticEvent")?;
    let pattern = AnyClass::get(c"CHHapticPattern")?;
    let array = AnyClass::get(c"NSArray")?;
    // SAFETY: each `init...` is the documented initializer of its Core Haptics class, given
    // the framework's own string constants; arrays are built from live objects; the error
    // pointers may be null.
    unsafe {
        let new_parameter = |id: &AnyObject, value: f32| -> Retained<AnyObject> {
            let allocated: Allocated<AnyObject> = msg_send![parameter, alloc];
            msg_send![allocated, initWithParameterID: id, value: value]
        };
        let parameters = [
            new_parameter(CHHapticEventParameterIDHapticIntensity, intensity),
            new_parameter(CHHapticEventParameterIDHapticSharpness, sharpness),
        ];
        let parameters = ns_array(array, &parameters);
        let allocated: Allocated<AnyObject> = msg_send![event, alloc];
        let haptic: Retained<AnyObject> = msg_send![
            allocated,
            initWithEventType: CHHapticEventTypeHapticContinuous,
            parameters: &*parameters,
            relativeTime: 0.0f64,
            duration: seconds
        ];
        let events = ns_array(array, &[haptic]);
        let none = ns_array(array, &[]);
        let allocated: Allocated<AnyObject> = msg_send![pattern, alloc];
        let made: Option<Retained<AnyObject>> = msg_send![
            allocated,
            initWithEvents: &*events,
            parameters: &*none,
            error: std::ptr::null_mut::<*mut AnyObject>()
        ];
        let made = made?;
        let player: Option<Retained<AnyObject>> = msg_send![
            engine,
            createPlayerWithPattern: &*made,
            error: std::ptr::null_mut::<*mut AnyObject>()
        ];
        let player = player?;
        let started: bool = msg_send![
            &*player,
            startAtTime: 0.0f64,
            error: std::ptr::null_mut::<*mut AnyObject>()
        ];
        started.then_some(player)
    }
}

/// An NSArray of `objects`.
///
/// # Safety
/// `array` must be the NSArray class.
unsafe fn ns_array(array: &AnyClass, objects: &[Retained<AnyObject>]) -> Retained<AnyObject> {
    let pointers: Vec<NonNull<AnyObject>> = objects.iter().map(|o| NonNull::from(&**o)).collect();
    // SAFETY: `arrayWithObjects:count:` reads `count` object pointers, which outlive the call
    // and are retained by the array.
    unsafe {
        msg_send![
            array,
            arrayWithObjects: pointers.as_ptr(),
            count: pointers.len()
        ]
    }
}

#[derive(Clone, Copy)]
enum TriggerSide {
    LeftTrigger,
    RightTrigger,
}
use TriggerSide::{LeftTrigger, RightTrigger};

/// Sets a DualSense trigger's resistance. Positions and strengths are 0 to 1 in both APIs;
/// Ackee's vibration frequency is in hertz, up to the pad's 255, and GameController's is that
/// range made 0 to 1.
fn set_trigger(profile: &AnyObject, side: TriggerSide, effect: TriggerEffect) {
    // SAFETY: on a GCDualSenseGamepad the triggers are GCDualSenseAdaptiveTrigger, whose
    // `setMode...` methods take floats.
    unsafe {
        let trigger: Retained<AnyObject> = match side {
            LeftTrigger => msg_send![profile, leftTrigger],
            RightTrigger => msg_send![profile, rightTrigger],
        };
        match effect {
            TriggerEffect::Off => {
                let _: () = msg_send![&*trigger, setModeOff];
            }
            TriggerEffect::Feedback { start, strength } => {
                let _: () = msg_send![
                    &*trigger,
                    setModeFeedbackWithStartPosition: start,
                    resistiveStrength: strength
                ];
            }
            TriggerEffect::Weapon {
                start,
                end,
                strength,
            } => {
                let _: () = msg_send![
                    &*trigger,
                    setModeWeaponWithStartPosition: start,
                    endPosition: end,
                    resistiveStrength: strength
                ];
            }
            TriggerEffect::Vibration {
                start,
                strength,
                frequency,
            } => {
                let _: () = msg_send![
                    &*trigger,
                    setModeVibrationWithStartPosition: start,
                    amplitude: strength,
                    frequency: (frequency / 255.0).clamp(0.0, 1.0)
                ];
            }
        }
    }
}

/// The profile's element for each digital button. The triggers are read as axes, and their
/// buttons follow from those.
const BUTTONS: [(&CStr, PadButton); 14] = [
    (c"buttonA", PadButton::South),
    (c"buttonB", PadButton::East),
    (c"buttonX", PadButton::West),
    (c"buttonY", PadButton::North),
    (c"leftShoulder", PadButton::LeftBumper),
    (c"rightShoulder", PadButton::RightBumper),
    (c"buttonOptions", PadButton::Select),
    (c"buttonMenu", PadButton::Start),
    (c"leftThumbstickButton", PadButton::LeftStick),
    (c"rightThumbstickButton", PadButton::RightStick),
    (c"up", PadButton::DPadUp),
    (c"down", PadButton::DPadDown),
    (c"left", PadButton::DPadLeft),
    (c"right", PadButton::DPadRight),
];

/// Copies a pad's sticks, triggers, buttons and motion into `input`, only what changed: a
/// value set again would count as the pad being used.
fn sync(input: &mut Input, slot: usize, pad: &Pad) {
    let profile = &*pad.profile;
    // SAFETY: the selectors are GCExtendedGamepad's elements: thumbsticks and the d-pad are
    // GCControllerDirectionPad (axes and buttons), the rest GCControllerButtonInput. The
    // optional buttons may be nil.
    unsafe {
        let stick = |name: &CStr| -> (f32, f32) {
            let pad: Retained<AnyObject> = element(profile, name).expect("a stick");
            let x: Retained<AnyObject> = msg_send![&*pad, xAxis];
            let y: Retained<AnyObject> = msg_send![&*pad, yAxis];
            (msg_send![&*x, value], msg_send![&*y, value])
        };
        let (lx, ly) = stick(c"leftThumbstick");
        let (rx, ry) = stick(c"rightThumbstick");
        let trigger =
            |name: &CStr| -> f32 { element(profile, name).map_or(0.0, |b| msg_send![&*b, value]) };
        let values = [
            (PadAxis::LeftStickX, lx),
            (PadAxis::LeftStickY, ly),
            (PadAxis::RightStickX, rx),
            (PadAxis::RightStickY, ry),
            (PadAxis::LeftTrigger, trigger(c"leftTrigger")),
            (PadAxis::RightTrigger, trigger(c"rightTrigger")),
        ];
        for (axis, value) in values {
            if input.pad(slot).map_or(0.0, |p| p.raw_axis(axis)) != value {
                input.set_pad_axis(slot, axis, value);
            }
        }
        let dpad: Option<Retained<AnyObject>> = element(profile, c"dpad");
        for (name, button) in BUTTONS {
            let is_dpad = matches!(
                button,
                PadButton::DPadUp
                    | PadButton::DPadDown
                    | PadButton::DPadLeft
                    | PadButton::DPadRight
            );
            let holder = if is_dpad {
                dpad.as_deref()
            } else {
                Some(profile)
            };
            let down = holder
                .and_then(|h| element(h, name))
                .is_some_and(|b| msg_send![&*b, isPressed]);
            if input
                .pad(slot)
                .is_some_and(|p| p.button_down(button) != down)
            {
                input.set_pad_button(slot, button, down);
            }
        }
    }
    if input.pad(slot).is_some_and(|p| p.capabilities().motion) {
        input.set_pad_motion(slot, motion(&pad.controller));
    }
}

/// One of an object's elements by its property name, or nil.
///
/// # Safety
/// `name` must be a property of `holder` that returns an object.
unsafe fn element(holder: &AnyObject, name: &CStr) -> Option<Retained<AnyObject>> {
    let selector = objc2::runtime::Sel::register(name);
    // SAFETY: the caller names an object property; `performSelector:` returns it unretained,
    // and `Retained::retain` takes a reference of our own.
    unsafe {
        let object: *mut AnyObject = msg_send![holder, performSelector: selector];
        Retained::retain(object)
    }
}

/// GameController's `GCAcceleration` and `GCRotationRate`: three doubles.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct Vector3 {
    x: f64,
    y: f64,
    z: f64,
}

// SAFETY: the same layout as the C structs, which are anonymous structs behind typedefs.
unsafe impl objc2::Encode for Vector3 {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "?",
        &[
            objc2::Encoding::Double,
            objc2::Encoding::Double,
            objc2::Encoding::Double,
        ],
    );
}

/// The pad's motion now: turn rates in rad/s, and acceleration in m/s² with gravity in it.
fn motion(controller: &AnyObject) -> Option<PadMotion> {
    // SAFETY: `motion` returns a GCMotion or nil; its vectors are the structs above.
    unsafe {
        let motion: Option<Retained<AnyObject>> = msg_send![controller, motion];
        let motion = motion?;
        let rate: Vector3 = msg_send![&*motion, rotationRate];
        let gravity: Vector3 = msg_send![&*motion, gravity];
        let user: Vector3 = msg_send![&*motion, userAcceleration];
        let f = |v: f64| v as f32;
        Some(PadMotion {
            gyro: [f(rate.x), f(rate.y), f(rate.z)],
            accel: [
                f(gravity.x + user.x) * GRAVITY,
                f(gravity.y + user.y) * GRAVITY,
                f(gravity.z + user.z) * GRAVITY,
            ],
        })
    }
}

/// A UTF-8 copy of an NSString.
pub(crate) fn string(object: &AnyObject) -> String {
    // SAFETY: `UTF8String` on an NSString returns a C string, or null, that lives as long as
    // the string; it is copied before that ends.
    unsafe {
        let text: *const c_char = msg_send![object, UTF8String];
        if text.is_null() {
            return String::new();
        }
        CStr::from_ptr(text).to_string_lossy().into_owned()
    }
}

/// Which pad this is across a disconnect: its name, folded to 64 bits. GameController gives
/// no serial number, so two pads of one model share it and the slot decides, as for gilrs.
fn identity(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_digital_button_but_the_triggers_has_an_element() {
        for button in PadButton::ALL {
            let count = BUTTONS.iter().filter(|(_, b)| *b == button).count();
            assert_eq!(
                count,
                usize::from(button.trigger_axis().is_none()),
                "{button:?}"
            );
        }
    }

    #[test]
    fn a_pads_identity_is_its_name() {
        assert_eq!(
            identity("DualSense Wireless Controller"),
            identity("DualSense Wireless Controller")
        );
        assert_ne!(
            identity("DualSense Wireless Controller"),
            identity("Xbox Wireless Controller")
        );
    }

    #[test]
    fn playstation_pads_are_left_to_gamecontroller() {
        let pads = ApplePads::new();
        assert!(pads.claims("Wireless Controller", Some(0x054C)));
        assert!(!pads.claims("Some Arcade Stick", Some(0x0F0D)));
    }
}

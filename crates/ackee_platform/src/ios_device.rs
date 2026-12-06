//! The iPhone's and iPad's own motion, haptics, orientation and lifecycle (Phases 100A16 and
//! 100A17): what fills [`Device`] on iOS.
//!
//! - **Motion:** Core Motion's accelerometer (in g, gravity included) and gyroscope (radians a
//!   second), in the device's own axes: x to the right of the screen held upright, y to its
//!   top, z out of it. A device without one leaves it `None`.
//! - **Haptics:** UIKit's feedback generators play [`HapticKind`]: the impacts at the game's
//!   intensity, the notifications and the selection tick. Core Haptics says whether the device
//!   can play them at all; no iPad can, so on an iPad the game is told there are none.
//! - **Orientation:** which way up the window's scene is turned, and the game's lock asked of
//!   it (`requestGeometryUpdate`, iOS 16). An iPad sharing its screen with another app turns
//!   as the system says, whatever the lock.
//! - **Lifecycle:** UIApplication's state: active, inactive (a call, the app switcher, a sheet)
//!   or in the background.
//!
//! Everything here runs on the main thread, where UIKit wants it and winit's loop runs.

use crate::device::{AppLifecycle, DeviceOrientation, OrientationLock};

/// UIKit's `UIInterfaceOrientationMask` bits.
const MASK_PORTRAIT: usize = 1 << 1;
const MASK_PORTRAIT_UPSIDE_DOWN: usize = 1 << 2;
const MASK_LANDSCAPE_RIGHT: usize = 1 << 3;
const MASK_LANDSCAPE_LEFT: usize = 1 << 4;

/// The orientations a lock allows, as UIKit's mask.
pub fn orientation_mask(lock: OrientationLock) -> usize {
    match lock {
        OrientationLock::Free => {
            MASK_PORTRAIT | MASK_PORTRAIT_UPSIDE_DOWN | MASK_LANDSCAPE_LEFT | MASK_LANDSCAPE_RIGHT
        }
        OrientationLock::Portrait => MASK_PORTRAIT | MASK_PORTRAIT_UPSIDE_DOWN,
        OrientationLock::Landscape => MASK_LANDSCAPE_LEFT | MASK_LANDSCAPE_RIGHT,
    }
}

/// Which way up the device is, from UIKit's `UIInterfaceOrientation`. UIKit names the
/// landscapes by where the home button would be: `LandscapeLeft` (4) has it on the left, so
/// the top of the device is on the right, which [`DeviceOrientation`] calls `LandscapeRight`.
pub fn interface_orientation(value: isize) -> Option<DeviceOrientation> {
    match value {
        1 => Some(DeviceOrientation::Portrait),
        2 => Some(DeviceOrientation::PortraitUpsideDown),
        3 => Some(DeviceOrientation::LandscapeLeft),
        4 => Some(DeviceOrientation::LandscapeRight),
        _ => None,
    }
}

/// The lifecycle from UIKit's `UIApplicationState`.
pub fn application_state(value: isize) -> AppLifecycle {
    match value {
        0 => AppLifecycle::Active,
        1 => AppLifecycle::Inactive,
        _ => AppLifecycle::Background,
    }
}

#[cfg(target_os = "ios")]
pub use platform::IosDevice;

#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "Core Motion, Core Haptics and UIKit are reached by Objective-C messages, which \
              objc2 cannot check (scripts/unsafe-allow.toml)"
)]
mod platform {
    use objc2::rc::{Allocated, Retained};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{Encode, Encoding, msg_send};

    use super::{application_state, interface_orientation, orientation_mask};
    use crate::device::{Device, HapticKind, OrientationLock};

    #[link(name = "CoreMotion", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreHaptics", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {}

    /// Core Motion's `CMAcceleration` and `CMRotationRate`: both `struct { double x, y, z; }`.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    struct Vector3 {
        x: f64,
        y: f64,
        z: f64,
    }

    // SAFETY: the layout above is the C struct's, and `?` is the name an anonymous typedef'd
    // struct is encoded with.
    unsafe impl Encode for Vector3 {
        const ENCODING: Encoding =
            Encoding::Struct("?", &[f64::ENCODING, f64::ENCODING, f64::ENCODING]);
    }

    /// UIKit's `CGRect`, in points.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    struct Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    // SAFETY: the layout above is CGRect's, a CGPoint then a CGSize of doubles.
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct(
            "CGRect",
            &[
                Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]),
                Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]),
            ],
        );
    }

    /// The device's motion sensors and haptics, made once with the window.
    #[derive(Debug)]
    pub struct IosDevice {
        /// The `CMMotionManager`, where the device has an accelerometer or a gyroscope.
        motion: Option<Retained<AnyObject>>,
        accelerometer: bool,
        gyroscope: bool,
        has_haptics: bool,
        /// UIKit's generators, made the first time each is wanted: light, medium and heavy
        /// impacts, notifications, and the selection tick.
        impacts: [Option<Retained<AnyObject>>; 3],
        notification: Option<Retained<AnyObject>>,
        selection: Option<Retained<AnyObject>>,
        /// The lock last asked of the scene.
        lock: Option<OrientationLock>,
        /// How tall the on-screen keyboard was at the last poll, in points; 0 while it is down.
        keyboard: std::cell::Cell<f64>,
    }

    impl IosDevice {
        /// Starts the motion sensors and asks whether the device plays haptics.
        pub fn start() -> Self {
            let motion = AnyClass::get(c"CMMotionManager").map(|class| {
                // SAFETY: `+new` on CMMotionManager returns an owned, initialised manager.
                let manager: Retained<AnyObject> = unsafe { msg_send![class, new] };
                manager
            });
            let (mut accelerometer, mut gyroscope) = (false, false);
            if let Some(manager) = &motion {
                // SAFETY: CMMotionManager's availability getters, interval setters (seconds, a
                // double) and start methods without a handler, which keep the latest reading in
                // `accelerometerData` and `gyroData` for `poll` to read.
                unsafe {
                    let has: Bool = msg_send![manager, isAccelerometerAvailable];
                    accelerometer = has.as_bool();
                    if accelerometer {
                        let _: () =
                            msg_send![manager, setAccelerometerUpdateInterval: 1.0f64 / 60.0];
                        let _: () = msg_send![manager, startAccelerometerUpdates];
                    }
                    let has: Bool = msg_send![manager, isGyroAvailable];
                    gyroscope = has.as_bool();
                    if gyroscope {
                        let _: () = msg_send![manager, setGyroUpdateInterval: 1.0f64 / 60.0];
                        let _: () = msg_send![manager, startGyroUpdates];
                    }
                }
            }
            let has_haptics = AnyClass::get(c"CHHapticEngine").is_some_and(|engine| {
                // SAFETY: `+capabilitiesForHardware` returns the device's CHHapticDeviceCapability,
                // whose `supportsHaptics` is a BOOL.
                unsafe {
                    let capabilities: Option<Retained<AnyObject>> =
                        msg_send![engine, capabilitiesForHardware];
                    capabilities.is_some_and(|capabilities| {
                        let supports: Bool = msg_send![&capabilities, supportsHaptics];
                        supports.as_bool()
                    })
                }
            });
            ackee_core::log::info!(
                accelerometer,
                gyroscope,
                haptics = has_haptics,
                "the device's motion sensors and haptics"
            );
            Self {
                motion,
                accelerometer,
                gyroscope,
                has_haptics,
                impacts: [None, None, None],
                notification: None,
                selection: None,
                lock: None,
                keyboard: std::cell::Cell::new(0.0),
            }
        }

        /// Fills `device` from the sensors, the window's scene and the application.
        pub fn poll(&self, device: &mut Device, window: &winit::window::Window) {
            let view = view_of(window);
            device.has_haptics = self.has_haptics;
            if let Some(manager) = &self.motion {
                // SAFETY: the readings CMMotionManager keeps (nil until the first arrives); their
                // `acceleration` and `rotationRate` are the structs `Vector3` is laid out as.
                unsafe {
                    if self.accelerometer {
                        let data: Option<Retained<AnyObject>> =
                            msg_send![manager, accelerometerData];
                        device.accelerometer = data.map(|data| {
                            let a: Vector3 = msg_send![&data, acceleration];
                            [a.x as f32, a.y as f32, a.z as f32]
                        });
                    }
                    if self.gyroscope {
                        let data: Option<Retained<AnyObject>> = msg_send![manager, gyroData];
                        device.gyroscope = data.map(|data| {
                            let r: Vector3 = msg_send![&data, rotationRate];
                            [r.x as f32, r.y as f32, r.z as f32]
                        });
                    }
                }
            }
            if let Some(view) = view {
                // SAFETY: UIView's `keyboardLayoutGuide` (iOS 15), a UIKeyboardLayoutGuide whose
                // `usesBottomSafeArea` (iOS 17) takes a BOOL and whose `layoutFrame` is a CGRect:
                // the keyboard's frame.
                // Left to itself the guide is as tall as the bottom safe area while the
                // keyboard is down; told not to use it (iOS 17), it is zero high then. iOS 16,
                // which cannot tell it so, is not watched.
                let height = unsafe {
                    let guide: Option<Retained<AnyObject>> = msg_send![view, keyboardLayoutGuide];
                    guide.map_or(0.0, |guide| {
                        let settable: Bool = msg_send![
                            &guide,
                            respondsToSelector: objc2::sel!(setUsesBottomSafeArea:)
                        ];
                        if !settable.as_bool() {
                            return 0.0;
                        }
                        let _: () = msg_send![&guide, setUsesBottomSafeArea: false];
                        let frame: Rect = msg_send![&guide, layoutFrame];
                        frame.height
                    })
                };
                let was = self.keyboard.replace(height);
                if (height > 1.0) != (was > 1.0) {
                    if height > 1.0 {
                        ackee_core::log::info!(height, "the on-screen keyboard is up, in points");
                    } else {
                        ackee_core::log::info!("the on-screen keyboard is down");
                    }
                }
            }
            if let Some(scene) = view.and_then(window_scene) {
                // SAFETY: UIWindowScene's `interfaceOrientation`, a UIInterfaceOrientation.
                let value: isize = unsafe { msg_send![&scene, interfaceOrientation] };
                device.orientation = interface_orientation(value).or(device.orientation);
            }
            if let Some(application) = AnyClass::get(c"UIApplication") {
                // SAFETY: `+sharedApplication` exists once UIApplicationMain has run, which is
                // before winit's loop calls the runner; `applicationState` is a UIApplicationState.
                let state: isize = unsafe {
                    let shared: Option<Retained<AnyObject>> =
                        msg_send![application, sharedApplication];
                    match shared {
                        Some(shared) => msg_send![&shared, applicationState],
                        None => 0,
                    }
                };
                device.lifecycle = application_state(state);
            }
        }

        /// Asks the window's scene to turn within `lock`, once each time it changes. winit's
        /// `set_valid_orientations` has already told the view controller what it supports; iOS 16
        /// turns the scene only when it is asked again, here.
        pub fn request_orientation(
            &mut self,
            lock: OrientationLock,
            window: &winit::window::Window,
        ) {
            use winit::platform::ios::{ValidOrientations, WindowExtIOS};
            if self.lock == Some(lock) {
                return;
            }
            let Some(view) = view_of(window) else {
                return;
            };
            window.set_valid_orientations(match lock {
                OrientationLock::Free => ValidOrientations::LandscapeAndPortrait,
                OrientationLock::Portrait => ValidOrientations::Portrait,
                OrientationLock::Landscape => ValidOrientations::Landscape,
            });
            let Some(scene) = window_scene(view) else {
                return;
            };
            self.lock = Some(lock);
            let Some(preferences) = AnyClass::get(c"UIWindowSceneGeometryPreferencesIOS") else {
                return;
            };
            let mask = orientation_mask(lock);
            // SAFETY: the root view controller's `setNeedsUpdateOfSupportedInterfaceOrientations`
            // (iOS 16), and UIWindowSceneGeometryPreferencesIOS made with an orientation mask and
            // handed to `requestGeometryUpdateWithPreferences:errorHandler:` with no handler, which
            // UIKit allows; a request the scene cannot meet (an iPad sharing its screen) is ignored.
            unsafe {
                let window: Option<Retained<AnyObject>> = msg_send![view, window];
                if let Some(window) = window {
                    let controller: Option<Retained<AnyObject>> =
                        msg_send![&window, rootViewController];
                    if let Some(controller) = controller {
                        let _: () =
                            msg_send![&controller, setNeedsUpdateOfSupportedInterfaceOrientations];
                    }
                }
                let made: Allocated<AnyObject> = msg_send![preferences, alloc];
                let made: Retained<AnyObject> =
                    msg_send![made, initWithInterfaceOrientations: mask];
                let none: *const AnyObject = std::ptr::null();
                let _: () = msg_send![&scene, requestGeometryUpdateWithPreferences: &*made, errorHandler: none];
            }
            ackee_core::log::info!(?lock, "the game's orientation lock is asked of the screen");
        }

        /// Plays the haptics the game queued this frame.
        pub fn play(&mut self, haptics: Vec<(HapticKind, f32)>) {
            if !self.has_haptics {
                return;
            }
            for (kind, intensity) in haptics {
                match kind {
                    HapticKind::Light | HapticKind::Medium | HapticKind::Heavy => {
                        let style = match kind {
                            HapticKind::Light => 0usize,
                            HapticKind::Medium => 1,
                            _ => 2,
                        };
                        let Some(generator) = generator(
                            &mut self.impacts[style],
                            c"UIImpactFeedbackGenerator",
                            Some(style as isize),
                        ) else {
                            continue;
                        };
                        // SAFETY: `impactOccurredWithIntensity:` takes a CGFloat from 0 to 1.
                        unsafe {
                            let _: () = msg_send![
                                generator,
                                impactOccurredWithIntensity: f64::from(intensity.clamp(0.0, 1.0))
                            ];
                        }
                    }
                    HapticKind::Success | HapticKind::Warning | HapticKind::Error => {
                        let kind = match kind {
                            HapticKind::Success => 0isize,
                            HapticKind::Warning => 1,
                            _ => 2,
                        };
                        let Some(generator) = generator(
                            &mut self.notification,
                            c"UINotificationFeedbackGenerator",
                            None,
                        ) else {
                            continue;
                        };
                        // SAFETY: `notificationOccurred:` takes a UINotificationFeedbackType.
                        unsafe {
                            let _: () = msg_send![generator, notificationOccurred: kind];
                        }
                    }
                    HapticKind::Selection => {
                        let Some(generator) =
                            generator(&mut self.selection, c"UISelectionFeedbackGenerator", None)
                        else {
                            continue;
                        };
                        // SAFETY: `selectionChanged` takes nothing.
                        unsafe {
                            let _: () = msg_send![generator, selectionChanged];
                        }
                    }
                }
            }
        }
    }

    /// The generator in `slot`, made the first time: an impact generator with `style`, or one
    /// made with `new`.
    fn generator<'a>(
        slot: &'a mut Option<Retained<AnyObject>>,
        class: &std::ffi::CStr,
        style: Option<isize>,
    ) -> Option<&'a AnyObject> {
        if slot.is_none() {
            let class = AnyClass::get(class)?;
            // SAFETY: `+new`, or `-initWithStyle:` with a UIImpactFeedbackStyle, on one of UIKit's
            // feedback generator classes; both return an owned generator.
            let made: Retained<AnyObject> = unsafe {
                match style {
                    Some(style) => {
                        let made: Allocated<AnyObject> = msg_send![class, alloc];
                        msg_send![made, initWithStyle: style]
                    }
                    None => msg_send![class, new],
                }
            };
            *slot = Some(made);
        }
        slot.as_deref()
    }

    /// The window scene `view` is on, once it is on one.
    /// The window's `UIView`, from winit's UIKit handle.
    fn view_of(window: &winit::window::Window) -> Option<&AnyObject> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let RawWindowHandle::UiKit(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: winit's UIKit handle is the window's UIView, alive as long as the window,
        // which the caller's borrow outlives the reference by.
        Some(unsafe { handle.ui_view.cast::<AnyObject>().as_ref() })
    }

    fn window_scene(view: &AnyObject) -> Option<Retained<AnyObject>> {
        // SAFETY: UIView's `window` and UIWindow's `windowScene`, either nil before the window is
        // on a scene.
        unsafe {
            let window: Option<Retained<AnyObject>> = msg_send![view, window];
            let window = window?;
            msg_send![&window, windowScene]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uikits_numbers_name_the_ways_up_the_device_is() {
        assert_eq!(interface_orientation(1), Some(DeviceOrientation::Portrait));
        // Home button on the left: the top of the device is on the right.
        assert_eq!(
            interface_orientation(4),
            Some(DeviceOrientation::LandscapeRight)
        );
        assert_eq!(
            interface_orientation(3),
            Some(DeviceOrientation::LandscapeLeft)
        );
        assert_eq!(interface_orientation(0), None);
        assert_eq!(orientation_mask(OrientationLock::Landscape), 24);
        assert_eq!(orientation_mask(OrientationLock::Portrait), 6);
        assert_eq!(orientation_mask(OrientationLock::Free), 30);
        assert_eq!(application_state(1), AppLifecycle::Inactive);
        assert_eq!(application_state(2), AppLifecycle::Background);
    }
}

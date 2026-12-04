//! Reads this machine's gamepads through the engine's backend for a few seconds and prints
//! what it finds; with a pad on, rumbles it, stiffens its right trigger where it has an
//! adaptive one, and prints its motion.
//!
//! ```text
//! cargo run -p ackee_platform --example pads [seconds]
//! ```
//!
//! On macOS it runs the main run loop between frames, as a game's event loop does, since
//! GameController lists pads from there.

use ackee_platform::{GamepadBackend, Input, PadAxis, TriggerEffect};

fn main() {
    let seconds: f64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(4.0);
    let frames = (seconds * 60.0) as u32;
    let mut backend = GamepadBackend::new();
    let mut input = Input::default();
    println!("pads available: {}", backend.available());
    for frame in 0..frames {
        wait(1.0 / 60.0);
        backend.poll(&mut input, true);
        if frame == 60 {
            match input.pad(0).filter(|p| p.connected()) {
                Some(pad) => {
                    println!(
                        "slot 0: {:?}, rumble {}, {:?}",
                        input.pad_family(),
                        pad.can_rumble(),
                        pad.capabilities()
                    );
                    input.rumble(0, 0.8, 0.4, 0.4);
                    let stiff = input.set_trigger_effect(
                        0,
                        true,
                        TriggerEffect::Feedback {
                            start: 0.2,
                            strength: 0.9,
                        },
                    );
                    println!("rumbling for 0.4 s; right trigger stiffened: {stiff}");
                }
                None => println!("no pad in slot 0"),
            }
        }
        if frame + 1 == frames {
            input.set_trigger_effect(0, true, TriggerEffect::Off);
        }
        if frame % 60 == 59
            && let Some(pad) = input.pad(0).filter(|p| p.connected())
        {
            println!(
                "left stick ({:+.2}, {:+.2}), right trigger {:.2}, motion {:?}",
                pad.raw_axis(PadAxis::LeftStickX),
                pad.raw_axis(PadAxis::LeftStickY),
                pad.raw_axis(PadAxis::RightTrigger),
                pad.motion()
            );
        }
        backend.play_rumble(&mut input);
        input.end_frame();
    }
    println!("{} pads", input.pad_count());
}

/// Lets the main run loop deliver the system's notifications, as the event loop does.
#[cfg(target_vendor = "apple")]
fn wait(seconds: f64) {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    let date = AnyClass::get(c"NSDate").expect("Foundation");
    let run_loop = AnyClass::get(c"NSRunLoop").expect("Foundation");
    // SAFETY: Foundation's class methods, with their documented arguments.
    #[expect(unsafe_code, reason = "Foundation's run loop, by Objective-C messages")]
    unsafe {
        let until: Retained<AnyObject> = msg_send![date, dateWithTimeIntervalSinceNow: seconds];
        let current: Retained<AnyObject> = msg_send![run_loop, currentRunLoop];
        let _: () = msg_send![&*current, runUntilDate: &*until];
    }
}

#[cfg(not(target_vendor = "apple"))]
fn wait(seconds: f64) {
    std::thread::sleep(std::time::Duration::from_secs_f64(seconds));
}

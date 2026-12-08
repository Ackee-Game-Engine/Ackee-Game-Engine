//! What a phone or tablet tells a game (Phases 100A16 and 100A17), written to the log once a
//! second so a run on the device can be read back: `ackee run samples/handheld_rust --device`.
//!
//! Over its first fifteen seconds it also asks for each thing a device does:
//!
//! - **1 s:** a text field takes focus, so the on-screen keyboard comes up; at 20 s it lets
//!   go. What is typed, what an input method is composing (switch to a Japanese or Chinese
//!   keyboard to see it) and Backspace and Return are logged as they come.
//! - **22 s on:** the microphone, the camera and notifications are asked for every second, so
//!   each of the system's prompts comes up once, whatever the player answers.
//! - **2 s:** each of the seven haptics, saying which the device played.
//! - **6 s:** the game locks to portrait, at 9 s to landscape, and at 12 s lets the device
//!   turn freely again.
//!
//! Left for another app, the game is saved by the engine to the slot `background`; started
//! again after the system ended it, it goes on from there, and says so.
//!
//! Each second it also says how many frames it drew, and at what size, which changes as an
//! iPad's window does. Each second's line has the safe area, which way up the device is, the lifecycle, the
//! accelerometer (g) and the gyroscope (radians a second), and the text typed so far.

use ackee::prelude::*;
use ackee::{Haptic, OrientationLock, Permission, PurchaseEvent, Sensor};

/// Logs the device once a second, and asks for its keyboard, haptics and orientations.
#[derive(Component, Debug, Default)]
pub struct Handheld {
    /// The whole seconds logged so far.
    second: u32,
    /// Frames since the last line.
    frames: u32,
    /// What the player typed while the field had focus.
    typed: String,
    /// What an input method was composing at the last frame.
    composing: Option<(String, usize)>,
}

impl Handheld {
    fn ask(&mut self, ctx: &mut Context<'_>, second: u32) {
        match second {
            1 => {
                ctx.set_text_capture(true);
                ctx.info(format_args!("handheld: a text field has focus"));
            }
            2 => {
                let played: Vec<String> = [
                    Haptic::Light,
                    Haptic::Medium,
                    Haptic::Heavy,
                    Haptic::Success,
                    Haptic::Warning,
                    Haptic::Error,
                    Haptic::Selection,
                ]
                .into_iter()
                .map(|haptic| format!("{haptic:?}={}", ctx.haptic(haptic, 0.8)))
                .collect();
                ctx.info(format_args!("handheld: haptics {}", played.join(" ")));
            }
            22..=60 => {
                let states: Vec<String> = [
                    Permission::Microphone,
                    Permission::Camera,
                    Permission::Notifications,
                ]
                .into_iter()
                .map(|permission| {
                    format!("{permission:?}={:?}", ctx.request_permission(permission))
                })
                .collect();
                ctx.info(format_args!("handheld: permissions {}", states.join(" ")));
            }
            3 => {
                ctx.request_products(&["dev.ackee.handheld.test"]);
                ctx.info(format_args!("handheld: asked the store what it sells"));
            }
            5 => {
                // Not for sale, so the store's sheet never comes up.
                ctx.buy_product("dev.ackee.handheld.test");
            }
            20 => {
                ctx.set_text_capture(false);
                ctx.info(format_args!("handheld: the text field lets go"));
            }
            6 | 9 | 12 => {
                let lock = match second {
                    6 => OrientationLock::Portrait,
                    9 => OrientationLock::Landscape,
                    _ => OrientationLock::Free,
                };
                let took = ctx.set_orientation(lock);
                ctx.info(format_args!("handheld: lock {lock:?} taken={took}"));
            }
            _ => {}
        }
    }
}

impl Behaviour for Handheld {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        ctx.info(format_args!(
            "handheld: started (mobile calls: {})",
            ctx.has_mobile()
        ));
        // As many frames as the display shows: 120 a second on an iPad Pro.
        ctx.set_graphics("frame_rate_limit", 0.0);
        // Once a run: the game the engine saved as the last run left the screen.
        static RESUMED: std::sync::Once = std::sync::Once::new();
        RESUMED.call_once(|| {
            if let Some(seconds) = ctx.save_peek("background", "seconds") {
                ctx.info(format_args!("handheld: going on from {seconds} s"));
                ctx.load_game("background");
            }
        });
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        while let Some(event) = ctx.next_purchase_event() {
            ctx.info(format_args!("handheld: the store said {event:?}"));
            if let PurchaseEvent::Purchased { transaction, .. } = event {
                ctx.finish_purchase(&transaction);
            }
        }
        let typed = ctx.input_text();
        if !typed.is_empty() {
            ctx.info(format_args!("handheld: typed {typed:?}"));
        }
        self.typed.push_str(&typed);
        let composing = ctx
            .input_composition()
            .map(|composition| (composition.text, composition.caret));
        if composing != self.composing {
            match &composing {
                Some((text, caret)) => ctx.info(format_args!(
                    "handheld: composing {text:?}, caret at byte {caret}"
                )),
                None => ctx.info(format_args!("handheld: composing nothing")),
            }
            self.composing = composing;
        }
        for (key, name) in [(Key::Backspace, "Backspace"), (Key::Enter, "Return")] {
            if ctx.key_pressed(key) {
                ctx.info(format_args!("handheld: {name}"));
            }
        }
        self.frames += 1;
        let second = ctx.elapsed() as u32;
        if second <= self.second && self.second != 0 {
            return;
        }
        if second == 0 {
            return;
        }
        self.second = second;
        let (width, height) = ctx.resolution();
        ctx.info(format_args!(
            "handheld: {} frames at {width}x{height}",
            std::mem::take(&mut self.frames)
        ));
        let played = ctx.global("seconds") + 1.0;
        ctx.set_global("seconds", played);
        ctx.info(format_args!("handheld: played {played} s in all"));
        self.ask(ctx, second);
        let safe = ctx.safe_area();
        let accelerometer = ctx.sensor(Sensor::Accelerometer);
        let gyroscope = ctx.sensor(Sensor::Gyroscope);
        let reading = |value: Option<Vec3>| match value {
            Some(v) => format!("{:.3},{:.3},{:.3}", v.x, v.y, v.z),
            None => "none".to_owned(),
        };
        ctx.info(format_args!(
            "handheld: t={second} safe=[{:.0},{:.0},{:.0},{:.0}] orientation={:?} lifecycle={:?} \
             accelerometer={} gyroscope={} typed={:?}",
            safe.left,
            safe.top,
            safe.right,
            safe.bottom,
            ctx.orientation(),
            ctx.lifecycle(),
            reading(accelerometer),
            reading(gyroscope),
            self.typed
        ));
    }
}

ackee::module!("handheld_rust", [Handheld]);

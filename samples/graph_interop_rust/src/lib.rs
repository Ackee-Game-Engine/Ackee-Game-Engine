//! The graph interop sample in Rust. `samples/graph_interop_cpp` implements the same `Keypad`
//! in C++20; both run the shared scene and the same door graphs in
//! `samples/graph_interop_assets` and behave identically.
//!
//! The keypad is native code that graphs use: the door graph calls `check_code` when Enter
//! is pressed and handles `code_accepted` and `code_rejected`. The keypad calls back into
//! the graph, reading the door's `Progress` every frame.

use ackee::prelude::*;

/// A code lock. Graphs (and any other component) try codes with `check_code`.
#[derive(Component, Debug)]
#[event(code_accepted(attempts: i32), code_rejected(attempts: i32))]
pub struct Keypad {
    /// The code that unlocks it.
    #[property]
    code: i32,
    /// Codes tried so far.
    #[property(read_only)]
    attempts: i32,
    #[property(read_only)]
    unlocked: bool,
    /// How far the door on this entity is open (0 to 1), read from its `Progress`.
    #[property(read_only)]
    door_progress: f32,
}

impl Default for Keypad {
    fn default() -> Self {
        Self {
            code: 4213,
            attempts: 0,
            unlocked: false,
            door_progress: 0.0,
        }
    }
}

#[ackee::functions]
impl Keypad {
    /// Tries a code: emits `code_accepted` and returns true for the right one while locked,
    /// otherwise emits `code_rejected`.
    #[function(graph)]
    fn check_code(&mut self, ctx: &mut Context<'_>, code: i32) -> bool {
        self.attempts += 1;
        ctx.set_global("keypad_attempts", f64::from(self.attempts));
        let accepted = !self.unlocked && code == self.code;
        if accepted {
            self.unlocked = true;
            ctx.emit_event("code_accepted", &[Value::I32(self.attempts)]);
        } else {
            ctx.emit_event("code_rejected", &[Value::I32(self.attempts)]);
        }
        accepted
    }
}

impl Behaviour for Keypad {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let entity = ctx.entity();
        if let Some(Some(Value::F32(progress))) = ctx.call_function(entity, "Door", "Progress", &[])
            && progress != self.door_progress
        {
            self.door_progress = progress;
            ctx.set_global("door_progress", f64::from(progress));
        }
    }
}

ackee::module!("graph_interop_rust", [Keypad]);

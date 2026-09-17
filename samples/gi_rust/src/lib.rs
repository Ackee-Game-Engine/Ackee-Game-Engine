//! The Cornell box global illumination sample in Rust. `samples/gi_cpp` implements the same
//! components in C++20; both run the shared scene in `samples/gi_assets` and render
//! identically.
//!
//! The room's red and green walls bleed their colour over everything, the sun swings across
//! the sky, and a door in the back wall lets the daylight in and out. None of the indirect
//! light is baked: the engine voxelizes the room every frame and traces probes through it, so
//! the bounce follows the door and the sun on its own. The gameplay here is only the door, the
//! sun and the display.

use ackee::prelude::*;

/// The door in the back wall. `E` (or space) swings it open and shut; the light that comes in
/// through it -- and the colour that bounces off the walls once it does -- follows by itself.
///
/// The entity is the hinge, and the panel is its child, so turning this transform swings the
/// panel about the edge rather than its middle.
#[derive(Component, Debug)]
pub struct Door {
    /// How wide the panel is, in meters (only for the display).
    #[property]
    width: f32,
    /// How tall it is, in meters (only for the display).
    #[property]
    height: f32,
    /// Degrees a second it swings.
    #[property]
    speed: f32,
    /// Where it is now, in degrees from shut.
    #[property]
    angle: f32,
    /// Whether it is heading open.
    #[property]
    opening: bool,
}

impl Default for Door {
    fn default() -> Self {
        Self {
            width: 2.4,
            height: 3.6,
            speed: 110.0,
            angle: 0.0,
            opening: false,
        }
    }
}

/// How far open the door swings, in degrees. Negative: it opens outward, away from the room,
/// so the panel doesn't stand in front of what the light is doing.
const DOOR_OPEN: f32 = -105.0;

impl Door {
    /// One step of the swing: the angle moves `step` degrees toward `target` and stops there
    /// rather than passing it. Whichever way the door opens.
    fn swung(angle: f32, target: f32, step: f32) -> f32 {
        if (angle - target).abs() <= step {
            target
        } else if angle < target {
            angle + step
        } else {
            angle - step
        }
    }
}

impl Behaviour for Door {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if ctx.action_pressed("Door") {
            self.opening = !self.opening;
            ctx.set_status(if self.opening {
                "The door opens: daylight, and the walls start to bleed"
            } else {
                "The door shuts: the lamp is all that is left"
            });
        }
        let target = if self.opening { DOOR_OPEN } else { 0.0 };
        self.angle = Self::swung(self.angle, target, self.speed * dt);
        let hinge = Transform {
            rotation: Quat::from_rotation_y(self.angle.to_radians()),
            ..ctx.transform()
        };
        ctx.set_transform(&hinge);
        ctx.set_global("door", f64::from(self.angle / DOOR_OPEN));
    }
}

/// Swings the sun back and forth across `swing_degrees`, so the daylight through the doorway
/// moves and the indirect light moves with it. It turns with the elapsed time rather than by
/// accumulating, so a replay puts the sun in the same place every run.
#[derive(Component, Debug)]
pub struct SunCycle {
    #[property]
    degrees_per_second: f32,
    #[property]
    start_degrees: f32,
    #[property]
    swing_degrees: f32,
    /// Which way the sun faces at the middle of its swing, in degrees. The doorway looks
    /// north, so the daylight that comes through it travels +Z.
    #[property]
    heading_degrees: f32,
}

impl Default for SunCycle {
    fn default() -> Self {
        Self {
            degrees_per_second: 6.0,
            start_degrees: -34.0,
            swing_degrees: 26.0,
            heading_degrees: 188.0,
        }
    }
}

impl Behaviour for SunCycle {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let phase = (ctx.elapsed() as f32 * self.degrees_per_second).to_radians();
        let pitch = self.start_degrees + phase.sin() * self.swing_degrees;
        let yaw = self.heading_degrees + phase.cos() * 18.0;
        let sun = Transform {
            rotation: Quat::from_rotation_y(yaw.to_radians())
                * Quat::from_rotation_x(pitch.to_radians()),
            ..ctx.transform()
        };
        ctx.set_transform(&sun);
        ctx.set_global("sun", f64::from(pitch));
    }
}

/// What is on: how far the door has swung and where the sun is, so a screenshot says what it
/// is showing.
#[derive(Component, Debug, Default)]
pub struct GiHud;

impl Behaviour for GiHud {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let door = (ctx.global("door") * 100.0) as i32;
        let sun = ctx.global("sun") as i32;
        let screen = ctx.ui_screen_size();
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 380.0, 64.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        ctx.ui_text(
            Vec2::new(40.0, 32.0),
            32.0,
            &format!("DYNAMIC GI   DOOR {door}%   SUN {sun} DEG"),
            Color::rgb(1.0, 0.95, 0.85),
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(screen.x - 24.0, screen.y - 44.0),
            22.0,
            "E opens the door",
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Right,
        );
    }
}

ackee::module!("gi_rust", [Door, SunCycle, GiHud]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_door_swings_between_shut_and_open_and_stops_there() {
        let door = Door::default();
        let step = door.speed / 60.0;
        // A second of swinging at 110 degrees a second passes the 105 it opens to, and the
        // door stops open rather than swinging past it.
        let mut angle = 0.0;
        for _ in 0..60 {
            angle = Door::swung(angle, DOOR_OPEN, step);
        }
        assert_eq!(angle, DOOR_OPEN);
        // And back, however far open it was: the swing works in both directions, which is what
        // a door opening outward (a negative angle) needs.
        for _ in 0..60 {
            angle = Door::swung(angle, 0.0, step);
        }
        assert_eq!(angle, 0.0);
        // Half a swing lands in between, in the direction the door opens.
        let half = Door::swung(0.0, DOOR_OPEN, step);
        assert!(half < 0.0 && half > DOOR_OPEN, "{half}");
    }
}

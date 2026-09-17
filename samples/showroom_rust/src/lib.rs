//! The showroom reflection sample in Rust. `samples/showroom_cpp` implements the same
//! components in C++20; both run the shared scene in `samples/showroom_assets` and render
//! identically.
//!
//! The hall has two mirrors facing each other, a chrome sphere between them, puddles that
//! spread and shrink, and the demo robot walking the length of it. On a GPU with ray queries
//! every reflection in it is traced against the scene, so what the mirrors show is what is
//! behind the camera and what the floor shows is the pose the robot is in. On a GPU without
//! them the same scene falls back to the screen-space trace and the reflection probe, which is
//! what the sample is for: the gameplay here only moves things, and the reflections follow.

use ackee::prelude::*;

/// Standing water that spreads and shrinks. The entity is a hinge with the puddle planes as
/// its children, and this scales it, so the water grows and drains on a cycle.
///
/// The roadmap called for a roughness map this animated, which would want an ABI call for
/// writing a material and there isn't one yet (the gameplay API can move an entity and not
/// much else about how it looks). Scaling the water is the same thing as far as the
/// reflections are concerned -- the room slides across the puddles as they grow -- and it
/// costs the sample nothing to say so.
#[derive(Component, Debug)]
pub struct Puddles {
    /// Seconds for a full cycle: dry, full, dry again.
    #[property]
    seconds: f32,
    /// How wide the water gets, as a scale on the puddle planes.
    #[property]
    max_scale: f32,
    /// The smallest it shrinks to. Never zero: a plane of scale 0 is a degenerate triangle,
    /// and a structure built over one is a structure over nothing.
    #[property]
    min_scale: f32,
}

impl Default for Puddles {
    fn default() -> Self {
        Self {
            seconds: 9.0,
            max_scale: 5.5,
            min_scale: 0.4,
        }
    }
}

impl Puddles {
    /// How full the water is at `elapsed`, from 0 (dry) to 1 (full). A cosine, so it does not
    /// snap from draining to filling.
    fn fullness(&self, elapsed: f32) -> f32 {
        let phase = elapsed / self.seconds.max(0.1) * std::f32::consts::TAU;
        0.5 - 0.5 * phase.cos()
    }
}

impl Behaviour for Puddles {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let fullness = self.fullness(ctx.elapsed() as f32);
        let scale = self.min_scale + (self.max_scale - self.min_scale) * fullness;
        // The children are the water; the hinge itself has no mesh, so scaling it scales them.
        let puddles = Transform {
            scale: Vec3::new(scale, 1.0, scale),
            ..ctx.transform()
        };
        ctx.set_transform(&puddles);
        ctx.set_global("puddles", f64::from(fullness));
    }
}

/// Walks the robot from one end of the hall to the other and back, turning at each end. Its
/// reflection is posed by the skinning pass, so the mirrors show it mid-stride.
#[derive(Component, Debug)]
pub struct Patrol {
    /// Where the walk starts and ends along Z, in meters.
    #[property]
    from: f32,
    #[property]
    to: f32,
    /// Meters a second.
    #[property]
    speed: f32,
    /// Which way it is heading: 1 toward `to`, -1 toward `from`.
    #[property]
    heading: f32,
    /// Where it is along Z. Kept here rather than read back from the transform so the walk is
    /// the same however the entity is placed.
    #[property]
    at: f32,
    /// Whether `at` has been set from the scene's placement yet.
    #[property]
    started: bool,
}

impl Default for Patrol {
    fn default() -> Self {
        Self {
            from: -9.0,
            to: 9.0,
            speed: 2.2,
            heading: 1.0,
            at: 0.0,
            started: false,
        }
    }
}

impl Patrol {
    /// One step: `at` moves `step` meters along `heading`, turning around at either end.
    /// Returns where it lands and which way it is then heading.
    fn stepped(at: f32, heading: f32, step: f32, from: f32, to: f32) -> (f32, f32) {
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        let moved = at + heading * step;
        if moved >= high {
            (high, -1.0)
        } else if moved <= low {
            (low, 1.0)
        } else {
            (moved, heading)
        }
    }
}

impl Behaviour for Patrol {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.started {
            self.at = ctx.transform().translation.z;
            self.started = true;
        }
        let (at, heading) =
            Self::stepped(self.at, self.heading, self.speed * dt, self.from, self.to);
        self.at = at;
        self.heading = heading;
        // Facing the way it walks: +Z is toward the camera, -Z away from it.
        let yaw = if heading > 0.0 { 0.0 } else { 180.0f32 };
        let walk = Transform {
            translation: Vec3::new(ctx.transform().translation.x, 0.0, at),
            rotation: Quat::from_rotation_y(yaw.to_radians()),
            ..ctx.transform()
        };
        ctx.set_transform(&walk);
        ctx.set_global("robot", f64::from(at));
    }
}

/// The camera, circling the hall so that over a run every wall, both mirrors and the sphere
/// come past. It turns with the elapsed time rather than by accumulating, so a replay puts the
/// camera in the same place every run.
#[derive(Component, Debug)]
pub struct Orbit {
    #[property]
    radius: f32,
    #[property]
    height: f32,
    #[property]
    start_degrees: f32,
    #[property]
    degrees_per_second: f32,
    /// How high up the middle of the hall the camera looks.
    #[property]
    look_height: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            radius: 11.0,
            height: 2.6,
            start_degrees: 0.0,
            degrees_per_second: 9.0,
            look_height: 1.4,
        }
    }
}

impl Behaviour for Orbit {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let angle =
            (self.start_degrees + ctx.elapsed() as f32 * self.degrees_per_second).to_radians();
        let position = Vec3::new(
            angle.sin() * self.radius,
            self.height,
            angle.cos() * self.radius,
        );
        let camera = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(Vec3::new(0.0, self.look_height, 0.0), Vec3::Y);
        ctx.set_transform(&camera);
    }
}

/// What is on: how full the puddles are and where the robot has walked to, so a screenshot
/// says what it is showing.
#[derive(Component, Debug, Default)]
pub struct ShowroomHud;

impl Behaviour for ShowroomHud {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let puddles = (ctx.global("puddles") * 100.0) as i32;
        let robot = ctx.global("robot") as i32;
        let screen = ctx.ui_screen_size();
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 420.0, 64.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        ctx.ui_text(
            Vec2::new(40.0, 32.0),
            32.0,
            &format!("REFLECTIONS   WATER {puddles}%   ROBOT {robot} M"),
            Color::rgb(0.85, 0.92, 1.0),
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(screen.x - 24.0, screen.y - 44.0),
            22.0,
            "Everything in the mirrors is traced",
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Right,
        );
    }
}

ackee::module!("showroom_rust", [Puddles, Patrol, Orbit, ShowroomHud]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_water_fills_and_drains_without_snapping() {
        let puddles = Puddles::default();
        assert!(puddles.fullness(0.0).abs() < 1e-6, "dry at the start");
        assert!(
            (puddles.fullness(puddles.seconds * 0.5) - 1.0).abs() < 1e-6,
            "full half way"
        );
        assert!(
            puddles.fullness(puddles.seconds).abs() < 1e-5,
            "dry again at the end"
        );
        // And in between it only ever moves a little at a time, which is what keeps the
        // denoiser's history worth reprojecting.
        let step = puddles.seconds / 120.0;
        let mut previous = puddles.fullness(0.0);
        for frame in 1..=120 {
            let next = puddles.fullness(frame as f32 * step);
            assert!((next - previous).abs() < 0.05, "frame {frame}: {next}");
            previous = next;
        }
    }

    #[test]
    fn the_robot_turns_around_at_both_ends() {
        let patrol = Patrol::default();
        let step = patrol.speed / 60.0;
        let (mut at, mut heading) = (0.0, 1.0);
        // Far enough to reach the end and be sent back.
        for _ in 0..600 {
            (at, heading) = Patrol::stepped(at, heading, step, patrol.from, patrol.to);
        }
        assert!(
            at >= patrol.from && at <= patrol.to,
            "{at} stays in the hall"
        );
        // At an end it turns rather than stopping or running on.
        let (at, heading) =
            Patrol::stepped(patrol.to - step * 0.5, 1.0, step, patrol.from, patrol.to);
        assert_eq!(at, patrol.to);
        assert_eq!(heading, -1.0);
        let (at, heading) =
            Patrol::stepped(patrol.from + step * 0.5, -1.0, step, patrol.from, patrol.to);
        assert_eq!(at, patrol.from);
        assert_eq!(heading, 1.0);
        // The ends may be given the other way round and the walk is the same.
        let (at, _) = Patrol::stepped(0.0, 1.0, step, 9.0, -9.0);
        assert!(at > 0.0 && at < 9.0, "{at}");
    }
}

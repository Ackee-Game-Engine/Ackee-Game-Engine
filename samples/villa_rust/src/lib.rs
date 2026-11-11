//! The villa sample in Rust. `samples/villa_cpp` implements the same components in C++20;
//! both run the shared scene in `samples/villa_assets` and render identically.
//!
//! There is not much gameplay here and that is deliberate. The villa is about what the
//! renderer does with a sky, some fog and a portico, and the three components exist to give
//! it something to be about: a camera that pulls focus and then climbs the steps and walks in
//! through the door, a visitor who walks in ahead of it, and an armillary sphere that turns.
//! Everything else -- the shafts, the coloured shadow under the glass, the two stops the hall
//! takes off the exposure -- is the scene and the renderer, and none of it is scripted.

use ackee::prelude::*;

/// The camera: a focus pull from the table in the foreground to the portico, then a move up
/// the steps, between the middle columns and through the door into the passage.
///
/// Both are functions of the elapsed time rather than accumulated, so a replay puts the camera
/// in the same place with the same lens on every run. The move is a quadratic curve from where
/// the camera was placed, through `via` (over the top step) to `to`, eased at both ends; the
/// point the camera looks at slides from `look` to `look_to` along with it. The focus pull is
/// the reason the camera is physical: `focus_distance` is a real distance in metres, and what
/// falls out of focus is whatever the circle of confusion says at that aperture.
#[derive(Component, Debug)]
pub struct Photographer {
    /// How long the move takes, and when it starts. After it the camera holds where it ended.
    #[property]
    seconds: f32,
    #[property]
    dolly_start: f32,
    /// The point the move bends through, and where it ends, in metres.
    #[property]
    via_x: f32,
    #[property]
    via_y: f32,
    #[property]
    via_z: f32,
    #[property]
    to_x: f32,
    #[property]
    to_y: f32,
    #[property]
    to_z: f32,
    /// What the camera looks at when the move starts, and when it ends.
    #[property]
    look_x: f32,
    #[property]
    look_y: f32,
    #[property]
    look_z: f32,
    #[property]
    look_to_x: f32,
    #[property]
    look_to_y: f32,
    #[property]
    look_to_z: f32,
    /// Where the lens starts and ends, in metres: the table, then the portico.
    #[property]
    from_focus: f32,
    #[property]
    to_focus: f32,
    /// When the pull starts and how long it takes, in seconds.
    #[property]
    pull_start: f32,
    #[property]
    pull_seconds: f32,
    /// Where the camera was placed in the scene, which is where the move starts, so moving
    /// the camera in the editor moves the start of the shot rather than breaking it.
    #[property]
    start_x: f32,
    #[property]
    start_y: f32,
    #[property]
    start_z: f32,
    #[property]
    started: bool,
}

impl Default for Photographer {
    fn default() -> Self {
        Self {
            seconds: 10.0,
            dolly_start: 8.0,
            via_x: 0.6,
            via_y: 2.6,
            via_z: 7.0,
            to_x: 0.3,
            to_y: 1.65,
            to_z: -5.5,
            look_x: 0.0,
            look_y: 2.4,
            look_z: 0.0,
            look_to_x: 0.0,
            look_to_y: 2.2,
            look_to_z: -16.0,
            from_focus: 4.0,
            to_focus: 17.0,
            pull_start: 5.0,
            pull_seconds: 6.0,
            start_x: 0.0,
            start_y: 0.0,
            start_z: 0.0,
            started: false,
        }
    }
}

impl Photographer {
    /// Smoothstep: a move that starts and ends at rest, which is what a focus puller's hand
    /// does and what a linear ramp does not.
    fn eased(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Where the lens is focused at `elapsed`, in metres.
    fn focus(&self, elapsed: f32) -> f32 {
        let t = (elapsed - self.pull_start) / self.pull_seconds.max(0.01);
        self.from_focus + (self.to_focus - self.from_focus) * Self::eased(t)
    }
}

impl Behaviour for Photographer {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let elapsed = ctx.elapsed() as f32;
        let mut camera = ctx.transform();
        if !self.started {
            self.start_x = camera.translation.x;
            self.start_y = camera.translation.y;
            self.start_z = camera.translation.z;
            self.started = true;
        }
        // The move, as a quadratic curve through `via`, eased so the first and last frames of
        // it are not moving.
        let s = Self::eased((elapsed - self.dolly_start) / self.seconds.max(0.01));
        let u = 1.0 - s;
        let (w0, w1, w2) = (u * u, 2.0 * u * s, s * s);
        camera.translation = Vec3::new(
            self.start_x * w0 + self.via_x * w1 + self.to_x * w2,
            self.start_y * w0 + self.via_y * w1 + self.to_y * w2,
            self.start_z * w0 + self.via_z * w1 + self.to_z * w2,
        );
        let look = Vec3::new(
            self.look_x + (self.look_to_x - self.look_x) * s,
            self.look_y + (self.look_to_y - self.look_y) * s,
            self.look_z + (self.look_to_z - self.look_z) * s,
        );
        let camera = camera.looking_at(look, Vec3::Y);
        ctx.set_transform(&camera);

        // The pull. The camera is the entity this component is on, so it focuses itself.
        let entity = ctx.entity();
        let focus = self.focus(elapsed);
        ctx.set_camera_focus(entity, focus);
        // And a third of a stop open as the shot moves into the villa's shadow, which is the
        // dial a camera operator turns rather than a change in the light.
        ctx.set_camera_exposure_compensation(entity, 0.33 * s);
        ctx.set_global("focus", f64::from(focus));
        ctx.set_global("dolly", f64::from(s));

        // The graphics option (Phase 72f): P switches the pipeline the opaque scene is drawn
        // with between forward and deferred (`render_pipeline`, ADR 0069), where the machine
        // can draw deferred. A replay never presses it, so a recorded run draws what the
        // project says.
        if ctx.key_pressed(Key::P) && ctx.graphics("render_pipeline_available_deferred") > 0.5 {
            let deferred = ctx.graphics("render_pipeline") > 0.5;
            ctx.set_graphics("render_pipeline", if deferred { 0.0 } else { 1.0 });
        }
    }
}

/// The armillary sphere on the terrace, turning at a fixed rate about its polar axis so its
/// chrome rings sweep the sun across the lens. (It was the ceiling fan of the villa's first
/// version, and keeps the name the scenes and the parity report know it by.)
#[derive(Component, Debug)]
pub struct FanSpin {
    #[property]
    turns_per_second: f32,
}

impl Default for FanSpin {
    fn default() -> Self {
        Self {
            turns_per_second: 0.45,
        }
    }
}

impl Behaviour for FanSpin {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let turns = ctx.elapsed() as f32 * self.turns_per_second;
        let angle = turns * std::f32::consts::TAU;
        let fan = Transform {
            rotation: Quat::from_rotation_y(angle),
            ..ctx.transform()
        };
        ctx.set_transform(&fan);
        ctx.set_global("fan", f64::from(turns.fract()));
    }
}

/// The visitor, walking in from the portico to the hall and back out again, turning at each
/// end.
///
/// He walks through the doorway, which is what the render volume is there for: the camera sees
/// him lit by the sun on the portico and by the oculus and the downlight indoors, two stops
/// apart, without anything switching over.
#[derive(Component, Debug)]
pub struct Stroll {
    /// Where the walk starts and ends along Z, in metres.
    #[property]
    from: f32,
    #[property]
    to: f32,
    /// Metres a second.
    #[property]
    speed: f32,
    /// Which way it is heading: 1 towards `to`, -1 towards `from`.
    #[property]
    heading: f32,
    /// Where it is along Z. Kept here rather than read back from the transform, so the walk is
    /// the same however the entity is placed.
    #[property]
    at: f32,
    /// Radians added to the heading: a model whose forward is +Z, as a glTF character's is,
    /// says pi here.
    #[property]
    turn: f32,
    #[property]
    started: bool,
}

impl Default for Stroll {
    fn default() -> Self {
        Self {
            from: 5.5,
            to: -5.5,
            speed: 1.1,
            heading: -1.0,
            at: 5.5,
            turn: 0.0,
            started: false,
        }
    }
}

impl Behaviour for Stroll {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.started {
            self.at = ctx.transform().translation.z;
            self.started = true;
        }
        self.at += self.heading * self.speed * dt;
        // Turn at each end. The walker faces the way it is going, which means half a turn
        // between the two headings.
        let (low, high) = (self.from.min(self.to), self.from.max(self.to));
        if self.at <= low {
            self.at = low;
            self.heading = 1.0;
        } else if self.at >= high {
            self.at = high;
            self.heading = -1.0;
        }
        let facing = match self.heading < 0.0 {
            true => 0.0,
            false => std::f32::consts::PI,
        };
        let mut walker = ctx.transform();
        walker.translation.z = self.at;
        walker.rotation = Quat::from_rotation_y(facing + self.turn);
        ctx.set_transform(&walker);
    }
}

// The order here is the order the components update in, and it matches the source list in
// samples/villa_cpp/CMakeLists.txt so both languages run the frame the same way round.
ackee::module!("villa_rust", [Photographer, FanSpin, Stroll]);

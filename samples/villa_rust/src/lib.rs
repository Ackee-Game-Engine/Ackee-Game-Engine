//! The villa sample in Rust. `samples/villa_cpp` implements the same components in C++20;
//! both run the shared scene in `samples/villa_assets` and render identically.
//!
//! There is not much gameplay here and that is deliberate. The villa is about what the
//! renderer does with a sky, some fog and a colonnade, and the three components exist to give
//! it something to be about: a camera that dollies and pulls focus, a robot that walks in from
//! the terrace, and a fan that turns. Everything else -- the shafts, the coloured shadow under
//! the glass, the two stops the room takes off the exposure -- is the scene and the renderer,
//! and none of it is scripted.

use ackee::prelude::*;

/// The camera: a slow dolly along the terrace, and a focus pull from the colonnade to the
/// robot part way through it.
///
/// Both are functions of the elapsed time rather than accumulated, so a replay puts the camera
/// in the same place with the same lens on every run. The focus pull is the reason the camera
/// is physical: `focus_distance` is a real distance in metres, and what falls out of focus is
/// whatever the circle of confusion says at that aperture.
#[derive(Component, Debug)]
pub struct Photographer {
    /// How long the whole move takes. After it the camera holds where it ended.
    #[property]
    seconds: f32,
    /// Where the lens starts and ends, in metres: the colonnade, then the robot.
    #[property]
    from_focus: f32,
    #[property]
    to_focus: f32,
    /// When the pull starts and how long it takes, in seconds.
    #[property]
    pull_start: f32,
    #[property]
    pull_seconds: f32,
    /// How far the camera travels along the terrace, in metres.
    #[property]
    dolly: f32,
    /// Where the camera was placed in the scene. The move is relative to it, so moving the
    /// camera in the editor moves the whole shot rather than breaking it.
    #[property]
    start_x: f32,
    #[property]
    started: bool,
}

impl Default for Photographer {
    fn default() -> Self {
        Self {
            seconds: 20.0,
            from_focus: 16.0,
            to_focus: 5.0,
            pull_start: 6.0,
            pull_seconds: 6.0,
            dolly: 5.0,
            start_x: 0.0,
            started: false,
        }
    }
}

impl Photographer {
    /// Smoothstep: a pull that starts and ends at rest, which is what a focus puller's hand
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
        if !self.started {
            self.start_x = ctx.transform().translation.x;
            self.started = true;
        }
        // The dolly: across the terrace, easing in and out so the first and last frames of a
        // capture are not moving.
        let travel = Self::eased(elapsed / self.seconds.max(0.01));
        let mut camera = ctx.transform();
        camera.translation.x = self.start_x - self.dolly * travel;
        let camera = camera.looking_at(Vec3::new(0.0, 1.4, -2.0), Vec3::Y);
        ctx.set_transform(&camera);

        // The pull. The camera is the entity this component is on, so it focuses itself.
        let entity = ctx.entity();
        let focus = self.focus(elapsed);
        ctx.set_camera_focus(entity, focus);
        // And a third of a stop open as the shot moves into the villa's shadow, which is the
        // dial a camera operator turns rather than a change in the light.
        ctx.set_camera_exposure_compensation(entity, 0.33 * travel);
        ctx.set_global("focus", f64::from(focus));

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

/// The ceiling fan, turning at a fixed rate. Its blades are its children, so turning the hinge
/// turns both of them, and the panel above throws their shadow across the sofa.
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

/// The robot, walking in from the terrace and back out again, turning at each end.
///
/// It walks through the doorway, which is what the render volume is there for: the camera sees
/// it lit by the sun on the terrace and by the panel and the downlight indoors, two stops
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
        // Turn at each end. The robot faces the way it is going, which for a model whose
        // forward is -Z means half a turn between the two headings.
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
        let mut robot = ctx.transform();
        robot.translation.z = self.at;
        robot.rotation = Quat::from_rotation_y(facing);
        ctx.set_transform(&robot);
    }
}

// The order here is the order the components update in, and it matches the source list in
// samples/villa_cpp/CMakeLists.txt so both languages run the frame the same way round.
ackee::module!("villa_rust", [Photographer, FanSpin, Stroll]);

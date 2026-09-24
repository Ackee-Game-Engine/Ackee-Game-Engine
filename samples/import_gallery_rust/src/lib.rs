//! The import gallery in Rust. `samples/import_gallery_cpp` implements the same components in
//! C++20; both run the shared scene in `samples/import_gallery_assets` and render identically.
//!
//! The gameplay is two small components, and deliberately so: the sample is about the assets,
//! which came in from an FBX, an OBJ, a compressed glTF and a folder of texture maps, and the
//! components only move the camera and the exhibits so that the light moves across them. The
//! ball that drops onto the right-hand plinth needs no code at all; the physics and the hull the
//! FBX named do that between them.

use ackee::prelude::*;

/// The camera: a slow sweep to and fro round the plinths, looking at their tops.
///
/// A function of the elapsed time rather than accumulated, so a replay puts the camera in the
/// same place on every run. The position is worked out with a sine and a cosine rather than by
/// turning a vector with a quaternion, so that the C++ version, which does the same arithmetic
/// in the same order, comes out bit for bit the same.
#[derive(Component, Debug)]
pub struct Orbit {
    /// The point on the floor the camera circles, in metres.
    #[property]
    centre_x: f32,
    #[property]
    centre_z: f32,
    /// How far from it the camera stays, and how high, in metres.
    #[property]
    radius: f32,
    #[property]
    height: f32,
    /// How high above the centre it looks.
    #[property]
    target_height: f32,
    /// How far either side of straight on the sweep goes, in degrees.
    #[property]
    sweep_degrees: f32,
    /// How long one sweep there and back takes, in seconds.
    #[property]
    period: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            centre_x: 0.0,
            centre_z: -0.8,
            radius: 4.6,
            height: 1.75,
            target_height: 1.2,
            sweep_degrees: 30.0,
            period: 24.0,
        }
    }
}

impl Behaviour for Orbit {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let elapsed = ctx.elapsed() as f32;
        let phase = std::f32::consts::TAU * elapsed / self.period.max(0.01);
        let degrees = self.sweep_degrees * phase.sin();
        let angle = degrees.to_radians();
        let mut camera = ctx.transform();
        camera.translation = Vec3::new(
            self.centre_x + self.radius * angle.sin(),
            self.height,
            self.centre_z + self.radius * angle.cos(),
        );
        let target = Vec3::new(self.centre_x, self.target_height, self.centre_z);
        ctx.set_transform(&camera.looking_at(target, Vec3::Y));
        ctx.set_global("orbit", f64::from(degrees));
    }
}

/// An exhibit turning on its plinth at a fixed rate, from the elapsed time.
#[derive(Component, Debug)]
pub struct Turntable {
    /// Whole turns a second; negative turns the other way.
    #[property]
    turns_per_second: f32,
}

impl Default for Turntable {
    fn default() -> Self {
        Self {
            turns_per_second: 0.05,
        }
    }
}

impl Behaviour for Turntable {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let turns = ctx.elapsed() as f32 * self.turns_per_second;
        let angle = turns * std::f32::consts::TAU;
        let exhibit = Transform {
            rotation: Quat::from_rotation_y(angle),
            ..ctx.transform()
        };
        ctx.set_transform(&exhibit);
        ctx.set_global("turn", f64::from(turns.fract()));
    }
}

// The order here is the order the components update in, and it matches the source list in
// samples/import_gallery_cpp/CMakeLists.txt so both languages run the frame the same way round.
ackee::module!("import_gallery_rust", [Orbit, Turntable]);

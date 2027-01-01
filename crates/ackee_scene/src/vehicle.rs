//! What a scene says about a vehicle (Phase 46): its wheels, engine, gears and brakes. The
//! engine's `ackee_physics::vehicle` drives them; this is only what a scene file says.
//!
//! The entity is the chassis: a dynamic `rigid_body` with a `collider`. Wheels are found by a
//! ray or a sphere cast down from where each is mounted on the chassis, held off the ground by
//! a spring and a damper, and grip by a friction curve; the driven ones are pushed by the
//! engine's torque through the gear in use, the steered ones turn, and the braked ones brake.

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

/// How a wheel finds the ground.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum WheelCast {
    /// A ray from the mount straight down the suspension: cheap, and right on smooth ground.
    #[default]
    Ray,
    /// A sphere of the wheel's radius swept down the suspension: it rides over kerbs and
    /// rocks a ray would drop into.
    Sphere,
}

/// One wheel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct WheelDesc {
    /// Where the suspension is mounted, in the chassis's space, metres.
    pub position: [f32; 3],
    #[reflect(range(0.05, 3.0), step = 0.01)]
    pub radius: f32,
    /// The suspension's length at rest, metres.
    #[reflect(range(0.0, 2.0), step = 0.01)]
    pub rest_length: f32,
    /// How far it may compress or stretch from rest, metres.
    #[reflect(range(0.0, 2.0), step = 0.01)]
    pub travel: f32,
    /// Spring stiffness, newtons a metre of compression per kilogram of chassis.
    #[reflect(range(0.0, 200.0), step = 0.5)]
    pub stiffness: f32,
    /// Damping while compressing and while stretching.
    #[reflect(range(0.0, 20.0), step = 0.05)]
    pub compression_damping: f32,
    #[reflect(range(0.0, 20.0), step = 0.05)]
    pub relaxation_damping: f32,
    /// The friction curve: grip grows with slip up to `peak_slip` and falls to `slide_grip`
    /// of itself once sliding. `grip` is the peak's coefficient.
    #[reflect(range(0.0, 5.0), step = 0.05)]
    pub grip: f32,
    #[reflect(range(0.01, 1.0), step = 0.01)]
    pub peak_slip: f32,
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub slide_grip: f32,
    /// Turned by the steering.
    pub steered: bool,
    /// Pushed by the engine.
    pub driven: bool,
    /// Held by the handbrake as well as the brake.
    pub handbrake: bool,
    pub cast: WheelCast,
}

impl Default for WheelDesc {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            radius: 0.35,
            rest_length: 0.35,
            travel: 0.2,
            stiffness: 40.0,
            compression_damping: 2.3,
            relaxation_damping: 4.4,
            grip: 1.4,
            peak_slip: 0.12,
            slide_grip: 0.7,
            steered: false,
            driven: true,
            handbrake: false,
            cast: WheelCast::Ray,
        }
    }
}

/// The engine: torque by engine speed, between idle and the rev limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct EngineDesc {
    /// `(rpm, newton-metres)`, rising rpm; torque between points is interpolated, and outside
    /// them held at the nearest end.
    pub torque_curve: Vec<[f32; 2]>,
    #[reflect(range(0.0, 5000.0), step = 50.0)]
    pub idle_rpm: f32,
    #[reflect(range(500.0, 20000.0), step = 100.0)]
    pub max_rpm: f32,
}

impl Default for EngineDesc {
    fn default() -> Self {
        Self {
            torque_curve: vec![[1000.0, 180.0], [3500.0, 260.0], [6500.0, 200.0]],
            idle_rpm: 900.0,
            max_rpm: 6500.0,
        }
    }
}

/// A `vehicle` entity section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct VehicleDesc {
    pub wheels: Vec<WheelDesc>,
    pub engine: EngineDesc,
    /// Forward gear ratios, first gear first.
    pub gears: Vec<f32>,
    /// The reverse gear's ratio (positive; the engine turns the other way).
    #[reflect(range(0.1, 10.0), step = 0.05)]
    pub reverse: f32,
    /// The ratio after the gearbox.
    #[reflect(range(0.1, 10.0), step = 0.05)]
    pub final_drive: f32,
    /// Engine rpm at which the automatic gearbox shifts up, and down.
    #[reflect(range(0.0, 20000.0), step = 100.0)]
    pub shift_up_rpm: f32,
    #[reflect(range(0.0, 20000.0), step = 100.0)]
    pub shift_down_rpm: f32,
    /// Newtons of braking at each braked wheel at full brake, and at the handbrake's wheels.
    #[reflect(range(0.0, 50000.0), step = 50.0)]
    pub brake_force: f32,
    #[reflect(range(0.0, 50000.0), step = 50.0)]
    pub handbrake_force: f32,
    /// The steered wheels' furthest turn, degrees.
    #[reflect(range(0.0, 80.0), step = 0.5)]
    pub max_steer_degrees: f32,
    /// How fast steering moves towards where it is asked to be, degrees a second.
    #[reflect(range(1.0, 1000.0), step = 1.0)]
    pub steer_speed: f32,
    /// How much of the tyres' sideways and driving forces tip the chassis: 1 pushes at the
    /// ground, as a real tyre does, 0 at the height of the centre of mass, which never rolls
    /// it. A game's cars sit between.
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub roll_influence: f32,
    /// Tyres, a drive, brakes, air and aids by physical inputs (ABI 1.66), in place of the grip,
    /// springs, brakes and steering tilt above. How far its wheels are and turn, its engine and its
    /// gears are still the ones here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamics: Option<crate::vehicle_dynamics::DynamicsDesc>,
}

impl Default for VehicleDesc {
    fn default() -> Self {
        let wheel = |x: f32, z: f32, front: bool| WheelDesc {
            position: [x, -0.1, z],
            steered: front,
            driven: !front,
            handbrake: !front,
            ..WheelDesc::default()
        };
        Self {
            wheels: vec![
                wheel(-0.8, -1.2, true),
                wheel(0.8, -1.2, true),
                wheel(-0.8, 1.2, false),
                wheel(0.8, 1.2, false),
            ],
            engine: EngineDesc::default(),
            gears: vec![3.2, 2.1, 1.5, 1.1, 0.85],
            reverse: 3.0,
            final_drive: 3.7,
            shift_up_rpm: 5800.0,
            shift_down_rpm: 2200.0,
            brake_force: 2500.0,
            handbrake_force: 4000.0,
            max_steer_degrees: 32.0,
            steer_speed: 180.0,
            roll_influence: 0.2,
            dynamics: None,
        }
    }
}

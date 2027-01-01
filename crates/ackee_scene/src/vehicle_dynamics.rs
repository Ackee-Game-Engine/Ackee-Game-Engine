//! What a scene says about a vehicle driven by physical inputs (ABI 1.66, ADR 0167): the
//! `dynamics` of a `vehicle`, the tyres it wears (`*.tyre.ron`) and what ground is like to drive on.
//!
//! Everything is in SI units but where a field says otherwise. A vehicle without `dynamics` is
//! solved as it always was.

use std::path::Path;

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::format::SceneError;

/// What a tyre's file is called after its own name.
pub const TYRE_SUFFIX: &str = ".tyre.ron";

/// The steps a second a vehicle is solved at, at most.
pub const MAX_RATE: f32 = 1000.0;

/// The `dynamics` of a [`VehicleDesc`](crate::vehicle::VehicleDesc).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DynamicsDesc {
    /// Steps the vehicle is solved in to each step of the physics, as many as make at most 1000 a
    /// second.
    #[reflect(range(4.0, 64.0), step = 1.0)]
    pub substeps: u32,
    /// The axles, front to rear. Wheels that are on none make axles of their own, by where they
    /// are along the vehicle.
    pub axles: Vec<AxleDesc>,
    pub drivetrain: DrivetrainDesc,
    pub brakes: BrakesDesc,
    pub steering: SteeringDesc,
    pub aero: AeroDesc,
    pub aids: AidsDesc,
    /// Impacts and overuse do it no harm without it.
    pub damage: Option<DamageDesc>,
    /// What a save keeps of its wear and harm; new without it.
    #[reflect(hidden)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<ConditionDesc>,
}

impl Default for DynamicsDesc {
    fn default() -> Self {
        Self {
            substeps: 8,
            axles: Vec::new(),
            drivetrain: DrivetrainDesc::default(),
            brakes: BrakesDesc::default(),
            steering: SteeringDesc::default(),
            aero: AeroDesc::default(),
            aids: AidsDesc::default(),
            damage: None,
            condition: None,
        }
    }
}

/// How worn and how harmed a vehicle is, in a save.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct ConditionDesc {
    pub wheels: Vec<WheelConditionDesc>,
    /// Degrees of its wings, where they were set.
    pub wings: Vec<f32>,
    /// From 0 to 1.
    pub aero: f32,
    pub engine: f32,
    pub gearbox: f32,
}

/// One wheel of a [`ConditionDesc`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct WheelConditionDesc {
    /// The `*.tyre.ron` it wears.
    pub tyre: String,
    /// Kilopascals when cold, degrees of its tread, its body and its brake, and its wear and harm,
    /// 0 to 1.
    pub pressure: f32,
    pub tread: f32,
    pub body: f32,
    pub brake: f32,
    pub wear: f32,
    pub harm: f32,
}

/// One or two wheels abreast, and what holds them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct AxleDesc {
    /// Which of the vehicle's wheels, left to right.
    pub wheels: Vec<u32>,
    /// A `*.tyre.ron`, relative to the asset directory; an ordinary road tyre without one.
    pub tyre: String,
    /// Kilopascals when cold; the tyre's own at 0.
    #[reflect(range(0.0, 1000.0), step = 1.0)]
    pub pressure: f32,
    /// Newtons a metre at each wheel.
    #[reflect(range(0.0, 1000000.0), step = 500.0)]
    pub spring: f32,
    /// Metres the springs stand higher.
    #[reflect(range(-0.5, 0.5), step = 0.001)]
    pub ride_height: f32,
    /// Newton-seconds a metre, pressed together and drawn apart.
    #[reflect(range(0.0, 100000.0), step = 50.0)]
    pub bump: f32,
    #[reflect(range(0.0, 100000.0), step = 50.0)]
    pub rebound: f32,
    /// Newtons a metre past the end of the suspension's travel.
    #[reflect(range(0.0, 5000000.0), step = 1000.0)]
    pub bump_stop: f32,
    /// The anti-roll bar: newtons a metre that one wheel is pressed further than the other.
    #[reflect(range(0.0, 1000000.0), step = 500.0)]
    pub bar: f32,
    /// How far the wheels lean, degrees, tops inwards below 0, and how many degrees more for each
    /// metre pressed.
    #[reflect(range(-15.0, 15.0), step = 0.1)]
    pub camber: f32,
    #[reflect(range(-100.0, 100.0), step = 1.0)]
    pub camber_gain: f32,
    /// How far each wheel points inwards, degrees.
    #[reflect(range(-10.0, 10.0), step = 0.05)]
    pub toe: f32,
    /// What moves with a wheel, kilograms, and how hard it is to spin, kilogram square metres.
    #[reflect(range(1.0, 1000.0), step = 1.0)]
    pub hub_mass: f32,
    #[reflect(range(0.01, 1000.0), step = 0.05)]
    pub spin_inertia: f32,
    /// What shares the drive between its wheels.
    pub differential: DifferentialDesc,
    /// Its share of the drive, among the driven axles.
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub drive_share: f32,
}

impl Default for AxleDesc {
    fn default() -> Self {
        Self {
            wheels: Vec::new(),
            tyre: String::new(),
            pressure: 0.0,
            spring: 35_000.0,
            ride_height: 0.0,
            bump: 2_500.0,
            rebound: 4_000.0,
            bump_stop: 200_000.0,
            bar: 12_000.0,
            camber: 0.0,
            camber_gain: 0.0,
            toe: 0.0,
            hub_mass: 25.0,
            spin_inertia: 1.2,
            differential: DifferentialDesc::default(),
            drive_share: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum DifferentialKind {
    /// Each side takes the same torque, whatever its speed.
    #[default]
    Open,
    /// Both turn as one.
    Locked,
    /// Both turn as one up to a torque, and slip past it.
    Limited,
}

/// What shares a torque between two sides, or several axles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DifferentialDesc {
    pub kind: DifferentialKind,
    /// A limited one: the newton-metres it holds at rest, and the share of the torque through it
    /// that it holds besides, driven and coasting.
    #[reflect(range(0.0, 5000.0), step = 5.0)]
    pub preload: f32,
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub power: f32,
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub coast: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum GearboxKind {
    /// It changes gear for itself.
    #[default]
    Automatic,
    /// Gears are asked for, and the clutch works itself.
    Sequential,
    /// Gears are asked for with the clutch down, or at matched revs; else they grind.
    Manual,
}

/// From the engine to the axles. The torque curve, the ratios and the shift points are the
/// vehicle's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DrivetrainDesc {
    pub gearbox: GearboxKind,
    /// Seconds between one gear and the next.
    #[reflect(range(0.0, 3.0), step = 0.01)]
    pub shift_time: f32,
    /// What the clutch holds, newton-metres.
    #[reflect(range(1.0, 20000.0), step = 10.0)]
    pub clutch: f32,
    /// The engine's own, kilogram square metres.
    #[reflect(range(0.005, 50.0), step = 0.005)]
    pub engine_inertia: f32,
    /// What holds the engine back with the throttle closed: newton-metres, and more for each
    /// thousand revolutions a minute.
    #[reflect(range(0.0, 1000.0), step = 1.0)]
    pub friction: f32,
    #[reflect(range(0.0, 1000.0), step = 1.0)]
    pub friction_by_speed: f32,
    /// The share of the torque that reaches the wheels.
    #[reflect(range(0.1, 1.0), step = 0.01)]
    pub efficiency: f32,
    /// What shares the drive between the driven axles, where there are several.
    pub centre: DifferentialDesc,
}

impl Default for DrivetrainDesc {
    fn default() -> Self {
        Self {
            gearbox: GearboxKind::Automatic,
            shift_time: 0.2,
            clutch: 600.0,
            engine_inertia: 0.16,
            friction: 18.0,
            friction_by_speed: 8.0,
            efficiency: 0.92,
            centre: DifferentialDesc::default(),
        }
    }
}

/// The brakes, all wheels together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct BrakesDesc {
    /// Newton-metres of all the wheels together with the pedal down, and the share of them at the
    /// front axle. Axles behind it share the rest.
    #[reflect(range(0.0, 200000.0), step = 50.0)]
    pub torque: f32,
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub bias: f32,
    /// Newton-metres at each wheel the handbrake holds.
    #[reflect(range(0.0, 50000.0), step = 50.0)]
    pub handbrake: f32,
    /// What warms one brake by a degree, joules.
    #[reflect(range(100.0, 1000000.0), step = 100.0)]
    pub heat_capacity: f32,
    /// Watts one loses for each degree over the air, at rest, and more for each metre a second.
    #[reflect(range(0.0, 1000.0), step = 1.0)]
    pub cooling: f32,
    #[reflect(range(0.0, 100.0), step = 0.1)]
    pub cooling_by_speed: f32,
    /// `(degrees Celsius, share)`: what is left of its bite as it warms.
    pub fade: Vec<[f32; 2]>,
}

impl Default for BrakesDesc {
    fn default() -> Self {
        Self {
            torque: 7_000.0,
            bias: 0.62,
            handbrake: 2_200.0,
            heat_capacity: 5_000.0,
            cooling: 10.0,
            cooling_by_speed: 1.6,
            fade: vec![[0.0, 0.9], [80.0, 1.0], [500.0, 1.0], [800.0, 0.55]],
        }
    }
}

/// How the steering reaches the wheels. How far they turn, and how fast, are the vehicle's own.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct SteeringDesc {
    /// How many times further the steering wheel turns than the road wheels.
    #[reflect(range(1.0, 40.0), step = 0.1)]
    pub ratio: f32,
    /// How far the inner wheel turns more than the outer: 1 as much as rolls them both freely.
    #[reflect(range(-1.0, 2.0), step = 0.05)]
    pub ackermann: f32,
    /// Metres the tyre meets the ground behind the axis it is steered about.
    #[reflect(range(-0.2, 0.2), step = 0.001)]
    pub trail: f32,
}

impl Default for SteeringDesc {
    fn default() -> Self {
        Self {
            ratio: 14.0,
            ackermann: 0.5,
            trail: 0.02,
        }
    }
}

/// What the air does to it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct AeroDesc {
    /// Square metres of drag, and of push downwards at the front axle and at the rear: each a
    /// coefficient times an area.
    #[reflect(range(0.0, 50.0), step = 0.01)]
    pub drag: f32,
    #[reflect(range(-50.0, 50.0), step = 0.01)]
    pub down_front: f32,
    #[reflect(range(-50.0, 50.0), step = 0.01)]
    pub down_rear: f32,
    /// Square metres of push against going sideways.
    #[reflect(range(0.0, 50.0), step = 0.01)]
    pub side: f32,
    /// `(metres, share)`: what is left of an axle's push downwards at its height over the ground.
    pub by_height: Vec<[f32; 2]>,
    /// `(degrees, share)`: what is left of both by how far the nose is down, and by how far the air
    /// comes from the side.
    pub by_pitch: Vec<[f32; 2]>,
    pub by_yaw: Vec<[f32; 2]>,
    /// Wings and flaps.
    pub surfaces: Vec<AeroSurfaceDesc>,
}

/// A wing or a flap whose angle can be set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct AeroSurfaceDesc {
    pub name: String,
    /// Degrees, and how far it goes.
    pub angle: f32,
    pub least: f32,
    pub most: f32,
    /// Square metres of push downwards and of drag that each degree adds.
    pub down: f32,
    pub drag: f32,
    /// The share of its push that the front axle takes.
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub front: f32,
}

impl Default for AeroSurfaceDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            angle: 0.0,
            least: 0.0,
            most: 20.0,
            down: 0.05,
            drag: 0.006,
            front: 0.0,
        }
    }
}

/// What helps whoever drives (the query term `VehicleAids`). Each is a share, 0 without it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct AidsDesc {
    /// Closes the throttle as driven wheels spin past `traction_slip`.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub traction: f32,
    /// Lets go of a brake as its wheel locks past `brake_slip`.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub antilock: f32,
    /// Brakes a wheel of its own as the vehicle turns more or less than it is steered.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub stability: f32,
    /// How much faster or slower than the ground a wheel may turn, as a share.
    #[reflect(range(0.01, 1.0), step = 0.01)]
    pub traction_slip: f32,
    #[reflect(range(0.01, 1.0), step = 0.01)]
    pub brake_slip: f32,
}

impl Default for AidsDesc {
    fn default() -> Self {
        Self {
            traction: 0.0,
            antilock: 0.0,
            stability: 0.0,
            traction_slip: 0.1,
            brake_slip: 0.1,
        }
    }
}

/// What it takes to harm it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DamageDesc {
    /// The change of speed of the whole vehicle, in metres a second, that an impact does no harm
    /// below, and the one that wrecks what it hits.
    #[reflect(range(0.0, 100.0), step = 0.1)]
    pub harmless: f32,
    #[reflect(range(0.1, 200.0), step = 0.1)]
    pub wrecked: f32,
    /// How much an engine turned past its limit, and a gear forced in, do: 1 as much as in a real
    /// one, 0 nothing.
    #[reflect(range(0.0, 10.0), step = 0.1)]
    pub overuse: f32,
}

impl Default for DamageDesc {
    fn default() -> Self {
        Self {
            harmless: 1.5,
            wrecked: 22.0,
            overuse: 1.0,
        }
    }
}

/// A tyre (`*.tyre.ron`). Its forces follow Pacejka's curves, both ways at once.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct TyreDesc {
    /// The newtons on it that the rest is given at.
    pub load: f32,
    /// The most it holds along and across, as shares of what is on it, and how much less for each
    /// `load` more.
    pub grip_along: f32,
    pub grip_across: f32,
    pub load_sensitivity: f32,
    /// How stiff it is along, newtons for each newton on it at a slip of 1, and across, for each
    /// radian.
    pub stiffness_along: f32,
    pub stiffness_across: f32,
    /// The shape of the curves past their start, and how sharply they go over their peak.
    pub shape_along: f32,
    pub shape_across: f32,
    pub curvature: f32,
    /// The push across that each radian of lean gives, for each newton on it.
    pub camber_stiffness: f32,
    /// Metres it rolls before a slip is a force.
    pub relaxation: f32,
    /// Metres behind its middle that it pushes across at small slips, which turns it straight.
    pub trail: f32,
    /// Newtons a metre, and newton-seconds a metre.
    pub rate: f32,
    pub damping: f32,
    /// The share of what is on it that holds it back as it rolls.
    pub rolling: f32,
    /// Kilopascals it is best at when warm, and the grip lost at twice or none of it.
    pub pressure: f32,
    pub pressure_loss: f32,
    /// Degrees Celsius it is best at, how far to each side its grip falls by `heat_loss`, and the
    /// least share left of it.
    pub best_heat: f32,
    pub heat_width: f32,
    pub heat_loss: f32,
    pub heat_least: f32,
    /// What warms its tread, and its body, by a degree, joules.
    pub tread_heat: f32,
    pub body_heat: f32,
    /// Watts for each degree between the two, from the tread to the ground and the air at rest, and
    /// more for each metre a second.
    pub conduction: f32,
    pub cooling: f32,
    pub cooling_by_speed: f32,
    /// Megajoules of sliding that wear it out, and the grip lost by then.
    pub life: f32,
    pub wear_loss: f32,
    /// The share of its grip left on wet ground.
    pub wet_grip: f32,
}

impl Default for TyreDesc {
    fn default() -> Self {
        Self {
            load: 4_000.0,
            grip_along: 1.15,
            grip_across: 1.1,
            load_sensitivity: 0.08,
            stiffness_along: 20.0,
            stiffness_across: 16.0,
            shape_along: 1.6,
            shape_across: 1.4,
            curvature: -0.5,
            camber_stiffness: 0.9,
            relaxation: 0.25,
            trail: 0.035,
            rate: 220_000.0,
            damping: 300.0,
            rolling: 0.011,
            pressure: 230.0,
            pressure_loss: 0.35,
            best_heat: 65.0,
            heat_width: 60.0,
            heat_loss: 0.12,
            heat_least: 0.6,
            tread_heat: 5_000.0,
            body_heat: 18_000.0,
            conduction: 60.0,
            cooling: 12.0,
            cooling_by_speed: 2.5,
            life: 60.0,
            wear_loss: 0.25,
            wet_grip: 0.72,
        }
    }
}

impl TyreDesc {
    pub fn load_file(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// Reads one and sees that it can be driven on.
    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let parse = |message: String| SceneError::Parse {
            path: path.into(),
            message,
        };
        let tyre: Self = ron::from_str(text).map_err(|e| parse(e.to_string()))?;
        match tyre.problem() {
            Some(problem) => Err(parse(problem.to_owned())),
            None => Ok(tyre),
        }
    }

    /// What is wrong with it.
    pub fn problem(&self) -> Option<&'static str> {
        let more_than_none = [
            self.load,
            self.grip_along,
            self.grip_across,
            self.stiffness_along,
            self.stiffness_across,
            self.relaxation,
            self.rate,
            self.pressure,
            self.heat_width,
            self.tread_heat,
            self.body_heat,
            self.life,
        ];
        if !more_than_none.iter().all(|v| v.is_finite() && *v > 0.0) {
            return Some(
                "`load`, the grips, the stiffnesses, `relaxation`, `rate`, `pressure`, \
                 `heat_width`, the heats and `life` must be over 0",
            );
        }
        let rest = [
            self.load_sensitivity,
            self.camber_stiffness,
            self.trail,
            self.damping,
            self.rolling,
            self.pressure_loss,
            self.heat_loss,
            self.conduction,
            self.cooling,
            self.cooling_by_speed,
        ];
        if !rest.iter().all(|v| v.is_finite() && *v >= 0.0) || !self.best_heat.is_finite() {
            return Some("a number is negative or none");
        }
        let share = |v: f32| (0.0..=1.0).contains(&v);
        if !(share(self.heat_least) && share(self.wear_loss) && share(self.wet_grip)) {
            return Some("`heat_least`, `wear_loss` and `wet_grip` are shares, 0 to 1");
        }
        let shape = |v: f32| (1.0..=2.0).contains(&v);
        if !(shape(self.shape_along) && shape(self.shape_across)) {
            return Some("the shapes go from 1 to 2");
        }
        (!(self.curvature.is_finite() && self.curvature <= 1.0))
            .then_some("`curvature` is at most 1")
    }
}

/// What ground is like to drive on: the `surface` of a `*.physmat.ron`, which colliders and a
/// terrain's layers name.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct SurfaceMaterial {
    /// The share of a tyre's grip that it takes, and the share left of that when it is wet, besides
    /// what the tyre loses.
    pub grip: f32,
    pub wet_grip: f32,
    /// How many times harder it is to roll on than a road.
    pub rolling: f32,
    /// How high its bumps are, metres, and how far apart.
    pub roughness: f32,
    pub bump_length: f32,
}

impl Default for SurfaceMaterial {
    fn default() -> Self {
        Self {
            grip: 1.0,
            wet_grip: 1.0,
            rolling: 1.0,
            roughness: 0.0,
            bump_length: 1.0,
        }
    }
}

/// The quickest way along a route (ABI 1.66): found once the entity is there, and followed by the
/// drivers that name it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DrivingLineDesc {
    /// The middle of the route, in the world and not from the entity.
    pub points: Vec<RoutePointDesc>,
    /// Its end is its beginning.
    pub closed: bool,
    /// The share of its weight a vehicle holds across, and how much more for each square metre a
    /// second squared of speed.
    pub grip: f32,
    pub grip_by_speed: f32,
    /// Metres a second squared it speeds up by from rest, and brakes by.
    pub accelerate: f32,
    pub brake: f32,
    /// Metres a second at most.
    pub top: f32,
    /// Metres it keeps from the route's edges: half a vehicle's width and a little.
    pub margin: f32,
}

impl Default for DrivingLineDesc {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            closed: false,
            grip: 1.0,
            grip_by_speed: 0.0,
            accelerate: 6.0,
            brake: 9.0,
            top: 70.0,
            margin: 1.2,
        }
    }
}

/// A place on the middle of a route.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct RoutePointDesc {
    pub at: [f64; 3],
    /// Metres to its edges.
    pub left: f32,
    pub right: f32,
    /// Degrees its right side is turned up.
    pub bank: f32,
}

impl Default for RoutePointDesc {
    fn default() -> Self {
        Self {
            at: [0.0; 3],
            left: 4.0,
            right: 4.0,
            bank: 0.0,
        }
    }
}

/// Who drives a vehicle along a [`DrivingLineDesc`] (ABI 1.66).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct DriverAgentDesc {
    /// The name of the entity with the line.
    pub line: String,
    /// 1 drives as fast as the line says, 0 a fifth slower and less near it.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub skill: f32,
    /// How close behind and beside others they go.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub aggression: f32,
    /// How often and how badly they go wrong.
    #[reflect(range(0.0, 1.0), step = 0.05)]
    pub mistakes: f32,
    /// Times the line's speeds.
    #[reflect(range(0.0, 2.0), step = 0.05)]
    pub pace: f32,
    /// What makes their mistakes theirs; the same for every run.
    pub seed: u32,
    /// The rounds made, in a save.
    #[reflect(hidden)]
    #[serde(skip_serializing_if = "is_zero")]
    pub rounds: u32,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

impl Default for DriverAgentDesc {
    fn default() -> Self {
        Self {
            line: String::new(),
            skill: 0.8,
            aggression: 0.5,
            mistakes: 0.0,
            pace: 1.0,
            seed: 1,
            rounds: 0,
        }
    }
}

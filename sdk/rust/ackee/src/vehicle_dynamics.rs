//! Vehicle dynamics, driving lines, drivers and dents (ABI 1.66, ADR 0167).
//!
//! A vehicle whose scene gives it `dynamics` has tyres, a drive, wings, brakes and aids of its own,
//! which the query terms [`Drivetrain`](crate::Drivetrain), [`VehicleAids`](crate::VehicleAids) and
//! [`VehicleDamage`](crate::VehicleDamage) show. A driving line is the quickest way along a route,
//! and a driver takes a vehicle along one. An entity that dents does so by what it hits.
//!
//! On an older host every call does nothing and answers `false`, `None` or 0.

use ackee_script_api::*;

use crate::context::raw_vec3;
use crate::{Context, Entity, Vec3};

/// What a vehicle is asked to do (ABI 1.66, [`Context::vehicle_set_controls`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleControls {
    /// -1 to 1. Below 0 it brakes, and then drives backwards, where no gear is asked for.
    pub throttle: f32,
    /// 0 to 1.
    pub brake: f32,
    /// -1 (left) to 1 (right).
    pub steer: f32,
    pub handbrake: f32,
    /// How far down the clutch is, 0 to 1. Only a manual gearbox needs it.
    pub clutch: f32,
    /// -1 is reverse, 0 neutral; none leaves it to the gearbox.
    pub gear: Option<i32>,
}

/// A wheel's tyre and brake (ABI 1.66, [`Context::vehicle_tyre`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleTyre {
    /// Degrees Celsius of its tread, its body and its brake.
    pub tread: f32,
    pub body: f32,
    pub brake: f32,
    /// Kilopascals now, and when cold.
    pub pressure: f32,
    pub cold_pressure: f32,
    /// From 0, new, to 1.
    pub wear: f32,
    /// The share of its grip it has, with the ground it is on.
    pub grip: f32,
    /// Newtons on it, and that the ground pushes it with forwards and to its right.
    pub load: f32,
    pub along: f32,
    pub across: f32,
    /// How much faster than the ground it turns, as a share, and the radians it slides to the
    /// right.
    pub slip: f32,
    pub slip_angle: f32,
    /// How far along its curve it is: it holds the most at about 2, and slides past that.
    pub slide: f32,
    /// Radians a second.
    pub spin: f32,
    /// How badly the wheel is bent, 0 to 1.
    pub harm: f32,
}

/// How a tyre is (ABI 1.66, [`Context::vehicle_tyre_set_condition`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TyreCondition {
    /// Kilopascals when cold.
    pub pressure: f32,
    /// Degrees Celsius.
    pub tread: f32,
    pub body: f32,
    /// 0 to 1.
    pub wear: f32,
}

impl Default for TyreCondition {
    fn default() -> Self {
        Self {
            pressure: 230.0,
            tread: 20.0,
            body: 20.0,
            wear: 0.0,
        }
    }
}

/// A place on the middle of a route (ABI 1.66, [`Context::driving_line_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoutePoint {
    pub position: Vec3,
    /// Metres to its edges.
    pub left: f32,
    pub right: f32,
    /// Radians its right side is turned up.
    pub bank: f32,
}

impl Default for RoutePoint {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            left: 4.0,
            right: 4.0,
            bank: 0.0,
        }
    }
}

/// What is to drive a line (ABI 1.66, [`Context::driving_line_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinePace {
    /// The share of its weight a vehicle holds across, and how much more for each square metre a
    /// second squared of speed.
    pub grip: f32,
    pub grip_by_speed: f32,
    /// Metres a second squared it speeds up by from rest, and brakes by.
    pub accelerate: f32,
    pub brake: f32,
    /// Metres a second at most.
    pub top: f32,
    /// Metres it keeps from the edges: half its width and a little.
    pub margin: f32,
}

impl Default for LinePace {
    fn default() -> Self {
        Self {
            grip: 1.0,
            grip_by_speed: 0.0,
            accelerate: 6.0,
            brake: 9.0,
            top: 70.0,
            margin: 1.2,
        }
    }
}

/// A place on a driving line (ABI 1.66, [`Context::driving_line_at`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LinePlace {
    pub position: Vec3,
    /// The way it goes.
    pub heading: Vec3,
    /// Metres along the line.
    pub distance: f32,
    /// One over the radius it bends with, below 0 to the left.
    pub bend: f32,
    /// Metres a second, and metres a second squared it speeds up by there; below 0 it brakes.
    pub speed: f32,
    pub gains: f32,
    /// Metres to the route's edges.
    pub left: f32,
    pub right: f32,
}

/// How somebody drives (ABI 1.66, [`Context::driver_agent_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriverStyle {
    /// 1 drives as fast as the line says, 0 a fifth slower and less near it.
    pub skill: f32,
    /// How close behind and beside others they go, 0 to 1.
    pub aggression: f32,
    /// How often and how badly they go wrong, 0 to 1.
    pub mistakes: f32,
    /// Times the line's speeds.
    pub pace: f32,
    /// What makes their mistakes theirs.
    pub seed: u32,
}

impl Default for DriverStyle {
    fn default() -> Self {
        Self {
            skill: 0.8,
            aggression: 0.5,
            mistakes: 0.0,
            pace: 1.0,
            seed: 1,
        }
    }
}

/// How an entity dents (ABI 1.66, [`Context::deformable_set`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeformableProfile {
    /// The change of speed an impact does nothing below, metres a second.
    pub harmless: f32,
    /// Metres it gives for each metre a second past that.
    pub give: f32,
    /// How far about an impact it is dented, and how deep at most, metres.
    pub radius: f32,
    pub deepest: f32,
}

impl Default for DeformableProfile {
    fn default() -> Self {
        Self {
            harmless: 1.5,
            give: 0.03,
            radius: 0.7,
            deepest: 0.35,
        }
    }
}

/// A part of an entity that dents (ABI 1.66, [`Context::deformable_add_part`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeformPart {
    /// The changes of speed past the harmless one, added up, that it takes near it; any number at
    /// 0.
    pub holds: f32,
    /// It breaks and is seen no more, where another comes off as a body.
    pub glass: bool,
    /// Half the size of that body, and its mass in kilograms. A part with a collider keeps that.
    pub half_extents: Vec3,
    pub mass: f32,
}

impl Default for DeformPart {
    fn default() -> Self {
        Self {
            holds: 10.0,
            glass: false,
            half_extents: Vec3::new(0.3, 0.1, 0.3),
            mass: 15.0,
        }
    }
}

fn vec3(v: AckeeVec3) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

impl Context<'_> {
    /// Whether the host has the ABI 1.66 calls.
    pub fn has_vehicle_dynamics(&self) -> bool {
        self.api().abi_minor >= ACKEE_DYNAMICS_MINOR
    }

    /// Sets what a vehicle is asked to do from the next physics step, clutch and gears too; it
    /// takes the place of [`Context::set_vehicle_input`]. Whether it is a vehicle.
    pub fn vehicle_set_controls(&mut self, vehicle: Entity, controls: VehicleControls) -> bool {
        if !self.has_vehicle_dynamics() {
            return false;
        }
        let raw = AckeeVehicleControls {
            throttle: controls.throttle,
            brake: controls.brake,
            steer: controls.steer,
            handbrake: controls.handbrake,
            clutch: controls.clutch,
            gear: controls.gear.unwrap_or(ACKEE_GEAR_ANY),
        };
        host_call!(self, vehicle_set_controls, vehicle.0, &raw)
    }

    /// Sets how many steps a vehicle with `dynamics` is solved in to each step of the physics: 1 to
    /// as many as make 1000 a second. Whether it is such a vehicle.
    pub fn vehicle_set_substeps(&mut self, vehicle: Entity, substeps: u32) -> bool {
        self.has_vehicle_dynamics() && host_call!(self, vehicle_set_substeps, vehicle.0, substeps)
    }

    /// Puts a new tyre from a `*.tyre.ron` on a wheel, or on all of them at `None`; an ordinary one
    /// for an empty name. False, with the reason in the log, where the file cannot be used.
    pub fn vehicle_set_tyre(&mut self, vehicle: Entity, wheel: Option<u32>, file: &str) -> bool {
        if !self.has_vehicle_dynamics() {
            return false;
        }
        let wheel = wheel.unwrap_or(ACKEE_ALL_WHEELS);
        let (at, length) = (file.as_ptr().cast(), file.len());
        host_call!(self, vehicle_set_tyre, vehicle.0, wheel, at, length)
    }

    /// A wheel's tyre and brake as the last physics step left them.
    pub fn vehicle_tyre(&self, vehicle: Entity, wheel: u32) -> Option<VehicleTyre> {
        if !self.has_vehicle_dynamics() {
            return None;
        }
        let mut out = AckeeVehicleTyre::default();
        host_call!(self, vehicle_tyre, vehicle.0, wheel, &mut out).then(|| VehicleTyre {
            tread: out.tread,
            body: out.body,
            brake: out.brake,
            pressure: out.pressure,
            cold_pressure: out.cold_pressure,
            wear: out.wear,
            grip: out.grip,
            load: out.load,
            along: out.along,
            across: out.across,
            slip: out.slip,
            slip_angle: out.slip_angle,
            slide: out.slide,
            spin: out.spin,
            harm: out.harm,
        })
    }

    /// Sets how warm, how worn and how hard blown up a wheel's tyre is, or all of them at `None`.
    pub fn vehicle_tyre_set_condition(
        &mut self,
        vehicle: Entity,
        wheel: Option<u32>,
        condition: TyreCondition,
    ) -> bool {
        if !self.has_vehicle_dynamics() {
            return false;
        }
        let wheel = wheel.unwrap_or(ACKEE_ALL_WHEELS);
        let raw = AckeeTyreCondition {
            pressure: condition.pressure,
            tread: condition.tread,
            body: condition.body,
            wear: condition.wear,
        };
        host_call!(self, vehicle_tyre_set_condition, vehicle.0, wheel, &raw)
    }

    /// The newton-metres that turn the steering wheel to the right, for whatever a player steers
    /// with. 0 for what is no vehicle with `dynamics`.
    pub fn vehicle_steering_force(&self, vehicle: Entity) -> f32 {
        if !self.has_vehicle_dynamics() {
            return 0.0;
        }
        host_call!(self, vehicle_steering_force, vehicle.0)
    }

    /// Sets the angle of a wing or flap, by its number in the scene, in degrees and within its
    /// limits. Whether there is one.
    pub fn vehicle_set_aero_surface(
        &mut self,
        vehicle: Entity,
        surface: u32,
        degrees: f32,
    ) -> bool {
        self.has_vehicle_dynamics()
            && host_call!(self, vehicle_set_aero_surface, vehicle.0, surface, degrees)
    }

    /// Finds the quickest way along a route and gives it to an entity, which has the query term
    /// [`DrivingLine`](crate::DrivingLine) from then on. `points` are the middle of the route, the
    /// last joined to the first where `closed`. Whether they make one: two points or more, a little
    /// apart.
    pub fn driving_line_set(
        &mut self,
        entity: Entity,
        points: &[RoutePoint],
        closed: bool,
        pace: LinePace,
    ) -> bool {
        if !self.has_vehicle_dynamics() {
            return false;
        }
        let points: Vec<_> = (points.iter())
            .map(|p| AckeeRoutePoint {
                position: raw_vec3(p.position),
                left: p.left,
                right: p.right,
                bank: p.bank,
            })
            .collect();
        let pace = AckeeLinePace {
            grip: pace.grip,
            grip_by_speed: pace.grip_by_speed,
            accelerate: pace.accelerate,
            brake: pace.brake,
            top: pace.top,
            margin: pace.margin,
        };
        host_call!(
            self,
            driving_line_set,
            entity.0,
            points.as_ptr(),
            points.len() as u32,
            closed,
            &pace
        )
    }

    /// The place so many metres along an entity's driving line, round and round a closed one.
    pub fn driving_line_at(&self, line: Entity, distance: f32) -> Option<LinePlace> {
        if !self.has_vehicle_dynamics() {
            return None;
        }
        let mut out = AckeeLinePlace::default();
        host_call!(self, driving_line_at, line.0, distance, &mut out).then(|| LinePlace {
            position: vec3(out.position),
            heading: vec3(out.heading),
            distance: out.distance,
            bend: out.bend,
            speed: out.speed,
            gains: out.gains,
            left: out.left,
            right: out.right,
        })
    }

    /// How far along an entity's driving line a point is, and how far to its right. `near` is where
    /// it was last, so that a line that crosses itself is not mistaken.
    pub fn driving_line_nearest(
        &self,
        line: Entity,
        point: Vec3,
        near: Option<f32>,
    ) -> Option<(f32, f32)> {
        if !self.has_vehicle_dynamics() {
            return None;
        }
        let near = near.unwrap_or(-1.0);
        let mut out = AckeeLineNearest::default();
        host_call!(
            self,
            driving_line_nearest,
            line.0,
            raw_vec3(point),
            near,
            &mut out
        )
        .then_some((out.distance, out.offset))
    }

    /// Has somebody drive a vehicle along the driving line of `line` from the next physics step.
    /// The vehicle has the query term [`DriverAgent`](crate::DriverAgent) while they do. Whether
    /// both are there.
    pub fn driver_agent_set(&mut self, vehicle: Entity, line: Entity, style: DriverStyle) -> bool {
        if !self.has_vehicle_dynamics() {
            return false;
        }
        let raw = AckeeDriverStyle {
            skill: style.skill,
            aggression: style.aggression,
            mistakes: style.mistakes,
            pace: style.pace,
            seed: style.seed,
        };
        host_call!(self, driver_agent_set, vehicle.0, line.0, &raw)
    }

    /// Takes the driver of a vehicle away, and lets go of the pedals. Whether it had one.
    pub fn driver_agent_remove(&mut self, vehicle: Entity) -> bool {
        self.has_vehicle_dynamics() && host_call!(self, driver_agent_remove, vehicle.0)
    }

    /// Lets an entity be dented by what it hits; it has the query term
    /// [`DeformableMesh`](crate::DeformableMesh) from then on. Its collider keeps its shape.
    pub fn deformable_set(&mut self, entity: Entity, profile: DeformableProfile) -> bool {
        if !self.has_vehicle_dynamics() {
            return false;
        }
        let raw = AckeeDeformableDesc {
            harmless: profile.harmless,
            give: profile.give,
            radius: profile.radius,
            deepest: profile.deepest,
        };
        host_call!(self, deformable_set, entity.0, &raw)
    }

    /// Makes an entity below one that dents a part, which dents with it and comes off, or breaks.
    /// Whether it is below one.
    pub fn deformable_add_part(&mut self, entity: Entity, part: Entity, desc: DeformPart) -> bool {
        if !self.has_vehicle_dynamics() {
            return false;
        }
        let raw = AckeeDeformPartDesc {
            holds: desc.holds,
            glass: u32::from(desc.glass),
            half_extents: raw_vec3(desc.half_extents),
            mass: desc.mass,
        };
        host_call!(self, deformable_add_part, entity.0, part.0, &raw)
    }

    /// Dents an entity at a place in the world, `push` metres its way, within `radius`.
    pub fn deform_dent(&mut self, entity: Entity, at: Vec3, push: Vec3, radius: f32) -> bool {
        self.has_vehicle_dynamics()
            && host_call!(
                self,
                deform_dent,
                entity.0,
                raw_vec3(at),
                raw_vec3(push),
                radius
            )
    }

    /// Takes an entity's dents out and puts back the parts that are still in the world. Whether it
    /// is one that dents.
    pub fn deform_repair(&mut self, entity: Entity) -> bool {
        self.has_vehicle_dynamics() && host_call!(self, deform_repair, entity.0)
    }

    /// Takes a part off at once, as an impact would. Whether it was one that was on.
    pub fn deform_part_off(&mut self, part: Entity) -> bool {
        self.has_vehicle_dynamics() && host_call!(self, deform_part_off, part.0)
    }
}

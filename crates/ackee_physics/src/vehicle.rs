//! Vehicles (Phase 46a): wheels on a dynamic chassis, solved inside the physics step.
//!
//! An entity with a [`Vehicle`] and a dynamic body is a chassis. Each fixed step, before
//! rapier's, every wheel finds the ground with a ray or a sphere cast down its suspension from
//! where it is mounted; the spring and damper push the chassis up at the contact, and the tyre
//! pushes it along and across the ground: the engine's torque through the gear in use at the
//! driven wheels, the brakes against the way each wheel rolls, and a friction curve against
//! sliding sideways, all inside the tyre's friction circle. The forces are impulses on the
//! chassis, so everything else -- collisions, joints, the solver -- is rapier's as it is for
//! any body.
//!
//! **Determinism and rewinding.** Gameplay sets a [`VehicleInput`] on the component; the
//! physics takes it at [`Physics::sync`](crate::Physics::sync), which is also what a predicting
//! client's re-simulation calls, and keeps the vehicle's own state (gear, engine speed,
//! steering, each wheel's turn) in the physics, so it is inside a
//! [`PhysicsSnapshot`](crate::PhysicsSnapshot) and in [`Physics::world_hash`]. Vehicles are
//! solved in entity order with no clock but the step, and nothing here reads the thread count.

use std::collections::HashMap;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity};
pub use ackee_scene::vehicle::{EngineDesc, VehicleDesc, WheelCast, WheelDesc};

pub use ackee_scene::vehicle_dynamics::{SurfaceMaterial, TyreDesc};
pub use ackee_vehicle::tyre::Condition;
use ackee_vehicle::{Chassis, Controls, Spec, State, Under};

use crate::{LayerMask, Physics, ShapeDesc};

/// What gameplay asks of a vehicle this step.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleInput {
    /// -1 to 1: forward drives (in a forward gear, from rest or rolling); backward brakes
    /// while rolling forward and drives in reverse once nearly stopped.
    pub throttle: f32,
    /// 0 to 1: the brake pedal.
    pub brake: f32,
    /// -1 (left) to 1 (right).
    pub steer: f32,
    pub handbrake: bool,
    /// What only a vehicle with `dynamics` has (ABI 1.66): how far the handbrake is up where it is
    /// not all the way, how far down the clutch is, and the gear, which the gearbox chooses
    /// without one.
    pub handbrake_share: f32,
    pub clutch: f32,
    pub gear: Option<i32>,
}

/// One wheel as the last step left it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WheelState {
    /// Whether it found the ground.
    pub contact: bool,
    /// The suspension's length, metres: from the mount to the wheel's centre.
    pub suspension_length: f32,
    /// Where it touches the ground, and the ground's normal there (zero without contact).
    pub contact_point: Vec3,
    pub contact_normal: Vec3,
    /// How far it has turned about its axle, radians, rolling forward positive.
    pub rotation: f32,
    /// Its steering angle, radians, right positive.
    pub steer: f32,
    /// Its slip angle, radians: how far it slides sideways against where it points.
    pub slip: f32,
    /// What the suspension pushes with, newtons.
    pub load: f32,
    /// Whether the tyre is past its grip, skidding.
    pub sliding: bool,
}

/// The vehicle as the last step left it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VehicleState {
    /// 1 and up forward, -1 reverse, 0 neutral (before the first throttle).
    pub gear: i32,
    pub rpm: f32,
    /// Metres a second along the chassis's forward (-Z).
    pub speed: f32,
    /// The steering angle, radians, right positive.
    pub steer: f32,
    pub wheels: Vec<WheelState>,
    /// What one with `dynamics` keeps (ABI 1.66).
    pub dynamics: Option<Box<ackee_vehicle::State>>,
}

impl VehicleState {
    /// A wheel's centre and rotation in the world, for drawing it: down its suspension from
    /// where it is mounted, turned by its steering and rolled by its rotation.
    pub fn wheel_pose(
        &self,
        desc: &VehicleDesc,
        chassis: (Vec3, Quat),
        wheel: usize,
    ) -> Option<(Vec3, Quat)> {
        let w = desc.wheels.get(wheel)?;
        let state = self.wheels.get(wheel).copied().unwrap_or_default();
        let (position, rotation) = chassis;
        let mount = position + rotation * Vec3::from_array(w.position);
        let length = if state.suspension_length > 0.0 {
            state.suspension_length
        } else {
            w.rest_length
        };
        let centre = mount + rotation * Vec3::NEG_Y * length;
        let turn =
            rotation * Quat::from_rotation_y(-state.steer) * Quat::from_rotation_x(-state.rotation);
        Some((centre, turn))
    }
}

/// A vehicle: what the scene says it is, what gameplay asks of it, and what the physics made
/// of that last step (written back after each step; gameplay's writes to it are ignored).
#[derive(Debug, Clone, PartialEq)]
pub struct Vehicle {
    pub desc: VehicleDesc,
    pub input: VehicleInput,
    pub state: VehicleState,
    /// With `dynamics`: the tyre each wheel wears, an ordinary one where the list ends.
    pub tyres: Vec<TyreDesc>,
    /// What each wheel was over when the step began: how wet it is, and what the terrain is made of
    /// there. Dry road where the list ends.
    pub over: Vec<WheelOver>,
    /// Degrees Celsius of the air about it.
    pub air: f32,
    /// Changes gameplay made to what the physics keeps, taken at the next sync.
    pub edits: Vec<VehicleEdit>,
}

impl Component for Vehicle {}

/// The ground under a wheel as the world about the physics knows it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WheelOver {
    pub terrain: Option<SurfaceMaterial>,
    pub wetness: f32,
}

/// What a collider is like to drive on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface(pub SurfaceMaterial);

impl Component for Surface {}

/// A change to what the physics keeps of a vehicle with `dynamics`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VehicleEdit {
    /// A wheel's tyre, and the heat of its brake.
    Tyre(usize, Condition, f32),
    /// A wing's angle, degrees.
    Wing(usize, f32),
    Harm(VehicleHarm),
    /// A wheel's harm.
    WheelHarm(usize, f32),
}

impl VehicleEdit {
    /// Makes the change. One that names no wheel or wing of the vehicle's makes none.
    fn apply(&self, desc: &VehicleDesc, state: &mut State) {
        match *self {
            Self::Tyre(wheel, tyre, brake) => {
                if let Some(wheel) = state.wheels.get_mut(wheel) {
                    (wheel.tyre, wheel.brake_heat) = (tyre, brake);
                }
            }
            Self::Wing(wing, angle) => {
                let wings = desc.dynamics.as_ref().map_or(&[][..], |d| &d.aero.surfaces);
                if state.wings.len() != wings.len() {
                    state.wings = wings.iter().map(|w| w.angle).collect();
                }
                if let Some(own) = state.wings.get_mut(wing) {
                    *own = angle;
                }
            }
            Self::Harm(harm) => {
                state.aero_harm = harm.aero;
                state.engine_harm = harm.engine;
                state.gearbox_harm = harm.gearbox;
            }
            Self::WheelHarm(wheel, harm) => {
                if let Some(wheel) = state.wheels.get_mut(wheel) {
                    wheel.harm = harm;
                }
            }
        }
    }
}

impl Vehicle {
    /// Changes what the physics keeps from its next sync on, and what is read here at once. Whether
    /// it is a vehicle with `dynamics`.
    pub fn edit(&mut self, edit: VehicleEdit) -> bool {
        let Some(dynamics) = &self.desc.dynamics else {
            return false;
        };
        let spec = Spec::new(&self.desc, dynamics, &self.tyres);
        let air = self.air;
        let state = (self.state.dynamics).get_or_insert_with(|| Box::new(State::new(&spec, air)));
        edit.apply(&self.desc, state);
        self.edits.push(edit);
        true
    }
}

/// How badly the parts of a vehicle are harmed, 0 to 1.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleHarm {
    pub aero: f32,
    pub engine: f32,
    pub gearbox: f32,
}

/// The parts of a vehicle's step that are done for it, each by a rule that a game can switch off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VehicleParts {
    /// Steering, clutch, gears and aids are worked from what is asked.
    pub input: bool,
    /// Wheels, drive and air push the chassis.
    pub solve: bool,
    /// Tyres and brakes warm and wear, and impacts harm.
    pub wear: bool,
}

impl Default for VehicleParts {
    fn default() -> Self {
        Self {
            input: true,
            solve: true,
            wear: true,
        }
    }
}

/// An impact that harmed a vehicle in the last step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleImpact {
    pub entity: Entity,
    /// Where, in the world.
    pub point: Vec3,
    /// How much it changed the vehicle's speed by, metres a second, and how bad that was, 0 to 1.
    pub change: f32,
    pub harm: f32,
}

impl Vehicle {
    pub fn new(desc: VehicleDesc) -> Self {
        let wheels = vec![WheelState::default(); desc.wheels.len()];
        Self {
            desc,
            input: VehicleInput::default(),
            state: VehicleState {
                wheels,
                ..VehicleState::default()
            },
            tyres: Vec::new(),
            over: Vec::new(),
            air: AIR,
            edits: Vec::new(),
        }
    }
}

/// The physics' copy of a vehicle: its description and input as of the last sync, and its
/// state, which lives here so a snapshot holds it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VehicleRecord {
    pub(crate) desc: VehicleDesc,
    pub(crate) input: VehicleInput,
    pub(crate) state: VehicleState,
    tyres: Vec<TyreDesc>,
    over: Vec<WheelOver>,
    air: f32,
    /// The velocity its last step should have left it with, had it hit nothing.
    left: Option<Vec3>,
}

/// The air where nobody says, degrees Celsius.
const AIR: f32 = 20.0;

/// The torque at `rpm` on a curve of `(rpm, torque)` points, held at the ends.
pub fn torque_at(curve: &[[f32; 2]], rpm: f32) -> f32 {
    match curve {
        [] => 0.0,
        [only] => only[1],
        _ => {
            if rpm <= curve[0][0] {
                return curve[0][1];
            }
            for pair in curve.windows(2) {
                let ([r0, t0], [r1, t1]) = (pair[0], pair[1]);
                if rpm <= r1 {
                    let f = if r1 > r0 { (rpm - r0) / (r1 - r0) } else { 1.0 };
                    return t0 + (t1 - t0) * f;
                }
            }
            curve[curve.len() - 1][1]
        }
    }
}

/// The tyre's grip at a slip angle (radians), as a share of the load: rising to `grip` at
/// `peak_slip`, falling to `grip × slide_grip` over as much again, and flat beyond.
pub fn grip_at(wheel: &WheelDesc, slip: f32) -> f32 {
    let slip = slip.abs();
    let peak = wheel.peak_slip.max(1e-4);
    if slip <= peak {
        wheel.grip * slip / peak
    } else if slip <= 2.0 * peak {
        let f = (slip - peak) / peak;
        wheel.grip * (1.0 + (wheel.slide_grip - 1.0) * f)
    } else {
        wheel.grip * wheel.slide_grip
    }
}

/// Radians a second to revolutions a minute.
const RPM_PER_RADIAN_SECOND: f32 = 60.0 / std::f32::consts::TAU;
/// Below this forward speed (m/s) backward throttle selects reverse rather than braking, and
/// forward throttle selects first from reverse.
const CREEP: f32 = 1.0;
/// Slip angles are taken against at least this forward speed (m/s), so a car at rest does not
/// read sideways creep as a full slide.
const SLIP_SPEED: f32 = 0.5;

/// What a wheel found below it.
struct Ground {
    point: Vec3,
    normal: Vec3,
    length: f32,
}

impl Physics {
    /// Brings the vehicles in line with the world: new ones get a record, gone ones lose it,
    /// and every one takes its description and input.
    pub(crate) fn sync_vehicles(&mut self, world: &ackee_ecs::World) {
        let mut seen = Vec::new();
        self.surfaces.clear();
        for (entity, vehicle) in world.query_ref::<(Entity, &Vehicle)>() {
            seen.push(entity);
            let record = self
                .vehicles
                .entry(entity)
                .or_insert_with(|| VehicleRecord {
                    desc: vehicle.desc.clone(),
                    input: VehicleInput::default(),
                    state: VehicleState {
                        wheels: vec![WheelState::default(); vehicle.desc.wheels.len()],
                        ..VehicleState::default()
                    },
                    tyres: Vec::new(),
                    over: Vec::new(),
                    air: AIR,
                    left: None,
                });
            if record.desc != vehicle.desc {
                record.desc = vehicle.desc.clone();
                record
                    .state
                    .wheels
                    .resize(record.desc.wheels.len(), WheelState::default());
            }
            record.input = vehicle.input;
            record.take(vehicle);
        }
        self.vehicles.retain(|entity, _| seen.contains(entity));
        if self.vehicles.values().any(|r| r.desc.dynamics.is_some()) {
            self.surfaces = world
                .query_ref::<(Entity, &Surface)>()
                .map(|(entity, surface)| (entity, surface.0))
                .collect();
        }
    }

    /// Hands each vehicle's state back to its component.
    pub(crate) fn write_back_vehicles(&self, world: &mut ackee_ecs::World) {
        for (entity, record) in &self.vehicles {
            if let Some(vehicle) = world.get_mut::<Vehicle>(*entity) {
                vehicle.state = record.state.clone();
                vehicle.edits.clear();
            }
        }
    }

    /// A hash of one vehicle: its chassis body's pose and velocities and its own state, by
    /// their exact bits. `None` for an entity that is not a vehicle.
    pub fn vehicle_hash(&self, entity: Entity) -> Option<u64> {
        let record = self.vehicles.get(&entity)?;
        let body = self.world.bodies.get(self.records.get(&entity)?.body)?;
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut write = |x: u32| {
            for b in x.to_le_bytes() {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        let pose = body.position();
        for v in [pose.translation, body.linvel(), body.angvel()] {
            v.to_array().iter().for_each(|x| write(x.to_bits()));
        }
        pose.rotation
            .to_array()
            .iter()
            .for_each(|x| write(x.to_bits()));
        let single: HashMap<Entity, VehicleRecord> = [(entity, record.clone())].into();
        hash_vehicles(&single, &mut write);
        Some(hash)
    }

    /// A vehicle's state as of the last step.
    pub fn vehicle_state(&self, entity: Entity) -> Option<&VehicleState> {
        self.vehicles.get(&entity).map(|r| &r.state)
    }

    /// One step of every vehicle, in entity order, before rapier's step.
    pub(crate) fn update_vehicles(&mut self, dt: f32) {
        if self.vehicles.is_empty() || dt <= 0.0 {
            return;
        }
        let mut entities: Vec<Entity> = self.vehicles.keys().copied().collect();
        entities.sort_by_key(|e| e.to_bits());
        for entity in entities {
            let Some(mut record) = self.vehicles.remove(&entity) else {
                continue;
            };
            match record.desc.dynamics.is_some() {
                true => self.update_dynamics(entity, &mut record, dt),
                false if self.parts.solve => self.update_vehicle(entity, &mut record, dt),
                false => {}
            }
            self.vehicles.insert(entity, record);
        }
    }

    fn update_vehicle(&mut self, entity: Entity, record: &mut VehicleRecord, dt: f32) {
        let Some(handle) = self.records.get(&entity).map(|r| r.body) else {
            return;
        };
        let Some(body) = self.world.bodies.get(handle) else {
            return;
        };
        if !body.is_dynamic() {
            return;
        }
        let pose = *body.position();
        let (position, rotation) = (pose.translation, pose.rotation);
        let mass = body.mass();
        let linvel = body.linvel();
        let centre = body.center_of_mass();
        let desc = &record.desc;
        let input = record.input;
        let state = &mut record.state;
        state
            .wheels
            .resize(desc.wheels.len(), WheelState::default());
        let forward = rotation * Vec3::NEG_Z;
        let up = rotation * Vec3::Y;
        let speed = linvel.dot(forward);

        // Steering moves towards where it is asked to be.
        let target = input.steer.clamp(-1.0, 1.0) * desc.max_steer_degrees.to_radians();
        let reach = desc.steer_speed.to_radians() * dt;
        state.steer += (target - state.steer).clamp(-reach, reach);

        // The gearbox: forward throttle drives forward, backward throttle brakes while rolling
        // forward and drives in reverse from (nearly) rest.
        let throttle = input.throttle.clamp(-1.0, 1.0);
        let mut braking = input.brake.clamp(0.0, 1.0);
        let mut drive = 0.0;
        if throttle > 0.0 {
            if state.gear <= 0 {
                if speed > -CREEP {
                    state.gear = 1;
                } else {
                    braking = braking.max(throttle);
                }
            }
            if state.gear >= 1 {
                drive = throttle;
            }
        } else if throttle < 0.0 {
            if state.gear >= 1 && speed > CREEP {
                braking = braking.max(-throttle);
            } else {
                state.gear = -1;
                drive = throttle;
            }
        }
        let driven: Vec<usize> = (0..desc.wheels.len())
            .filter(|&i| desc.wheels[i].driven)
            .collect();
        let drive_radius = driven
            .first()
            .map_or(0.35, |&i| desc.wheels[i].radius.max(0.05));
        let ratio = |gear: i32| match gear {
            g if g >= 1 => desc.gears.get(g as usize - 1).copied().unwrap_or(0.0),
            -1 => desc.reverse,
            _ => 0.0,
        };
        let engine_rpm = |gear: i32| {
            let wheel_rpm = speed.abs() / drive_radius * RPM_PER_RADIAN_SECOND;
            (wheel_rpm * ratio(gear) * desc.final_drive).clamp(
                desc.engine.idle_rpm,
                desc.engine.max_rpm.max(desc.engine.idle_rpm),
            )
        };
        let mut rpm = engine_rpm(state.gear);
        if state.gear >= 1 {
            let top = desc.gears.len() as i32;
            if rpm > desc.shift_up_rpm && state.gear < top {
                state.gear += 1;
            } else if rpm < desc.shift_down_rpm && state.gear > 1 {
                state.gear -= 1;
            }
            rpm = engine_rpm(state.gear);
        }
        let limited = rpm >= desc.engine.max_rpm;
        let torque = if limited {
            0.0
        } else {
            torque_at(&desc.engine.torque_curve, rpm) * drive.abs()
        };
        let wheel_force = if driven.is_empty() {
            0.0
        } else {
            torque * ratio(state.gear) * desc.final_drive / drive_radius / driven.len() as f32
                * drive.signum()
        };
        state.rpm = rpm;
        state.speed = speed;

        // Each wheel finds the ground.
        let grounds: Vec<Option<Ground>> = desc
            .wheels
            .iter()
            .map(|w| {
                let mount = position + rotation * Vec3::from_array(w.position);
                let down = -up;
                let longest = w.rest_length + w.travel;
                match w.cast {
                    WheelCast::Ray => self
                        .raycast_layers(
                            mount,
                            down,
                            longest + w.radius,
                            Some(entity),
                            LayerMask::ALL,
                        )
                        .map(|hit| Ground {
                            point: hit.point,
                            normal: hit.normal,
                            length: hit.distance - w.radius,
                        }),
                    WheelCast::Sphere => self
                        .shape_cast(
                            &ShapeDesc::Ball { radius: w.radius },
                            mount,
                            Quat::IDENTITY,
                            down,
                            longest,
                            Some(entity),
                            LayerMask::ALL,
                        )
                        .map(|hit| Ground {
                            point: hit.point,
                            normal: hit.normal,
                            length: hit.distance,
                        }),
                }
            })
            .collect();
        let touching = grounds.iter().filter(|g| g.is_some()).count();
        let share = mass / touching.max(1) as f32;

        let mut impulses: Vec<(Vec3, Vec3)> = Vec::new();
        let body = &self.world.bodies[handle];
        for (i, (w, ground)) in desc.wheels.iter().zip(grounds).enumerate() {
            let wheel = &mut state.wheels[i];
            wheel.steer = if w.steered { state.steer } else { 0.0 };
            let pointing = rotation * Quat::from_rotation_y(-wheel.steer) * Vec3::NEG_Z;
            let Some(ground) = ground else {
                *wheel = WheelState {
                    suspension_length: w.rest_length + w.travel,
                    rotation: wheel.rotation,
                    steer: wheel.steer,
                    ..WheelState::default()
                };
                continue;
            };
            let length = ground.length.clamp(
                (w.rest_length - w.travel).max(0.0),
                w.rest_length + w.travel,
            );
            let compression = w.rest_length - length;
            let velocity = body.velocity_at_point(ground.point);
            let normal_speed = velocity.dot(ground.normal);
            let damping = if normal_speed < 0.0 {
                w.compression_damping
            } else {
                w.relaxation_damping
            };
            let load = (mass * (w.stiffness * compression - damping * normal_speed)).max(0.0);

            // The tyre's frame on the ground.
            let along =
                (pointing - ground.normal * pointing.dot(ground.normal)).normalize_or_zero();
            let across = ground.normal.cross(along);
            let v_long = velocity.dot(along);
            let v_lat = velocity.dot(across);

            let mut f_long = if w.driven { wheel_force } else { 0.0 };
            let mut brake = braking * desc.brake_force;
            if input.handbrake && w.handbrake {
                brake += desc.handbrake_force;
            }
            if brake > 0.0 {
                // Never more than stops the wheel's share this step: a brake does not reverse.
                let stop = v_long.abs() * share / dt;
                f_long -= v_long.signum() * brake.min(stop);
            }
            let slip = v_lat.atan2(v_long.abs().max(SLIP_SPEED));
            let mut grip = grip_at(w, slip);
            if input.handbrake && w.handbrake {
                grip *= w.slide_grip;
            }
            let cancel = v_lat.abs() * share / dt;
            let mut f_lat = -v_lat.signum() * (grip * load).min(cancel);
            // The friction circle, cornering first: what is left of the tyre's grip after
            // holding the line goes to driving and braking, as a car with ABS keeps steering.
            let limit = w.grip * load;
            f_lat = f_lat.clamp(-limit, limit);
            let left = (limit * limit - f_lat * f_lat).max(0.0).sqrt();
            let sliding = f_long.abs() > left || slip.abs() > w.peak_slip;
            f_long = f_long.clamp(-left, left);
            // The springs push at the contact; the tyre's grip pushes at a point raised towards
            // the centre of mass by `roll_influence`, so cornering and braking tip the chassis
            // as much as the game wants.
            let height = (ground.point - centre).dot(up);
            let grip_point = ground.point - up * height * (1.0 - desc.roll_influence);
            impulses.push((ground.normal * load * dt, ground.point));
            impulses.push(((along * f_long + across * f_lat) * dt, grip_point));
            *wheel = WheelState {
                contact: true,
                suspension_length: length,
                contact_point: ground.point,
                contact_normal: ground.normal,
                rotation: wheel.rotation + v_long / w.radius.max(0.05) * dt,
                steer: wheel.steer,
                slip,
                load,
                sliding,
            };
        }
        if let Some(body) = self.world.bodies.get_mut(handle) {
            for (impulse, point) in impulses {
                body.apply_impulse_at_point(impulse, point, true);
            }
        }
    }
}

impl VehicleRecord {
    /// Takes what a vehicle with `dynamics` has besides its description.
    fn take(&mut self, vehicle: &Vehicle) {
        let Some(dynamics) = &self.desc.dynamics else {
            self.state.dynamics = None;
            return;
        };
        if self.tyres != vehicle.tyres {
            self.tyres.clone_from(&vehicle.tyres);
        }
        self.over.clone_from(&vehicle.over);
        self.air = vehicle.air;
        let spec = Spec::new(&self.desc, dynamics, &self.tyres);
        // A vehicle that comes with a state is one that a save had.
        let state = self.state.dynamics.get_or_insert_with(|| {
            (vehicle.state.dynamics.clone())
                .unwrap_or_else(|| Box::new(State::new(&spec, vehicle.air)))
        });
        state.fit(&spec, vehicle.air);
        for edit in &vehicle.edits {
            edit.apply(&self.desc, state);
        }
    }
}

/// The ground as the physics finds it.
struct Found<'a> {
    physics: &'a Physics,
    entity: Entity,
    record: &'a VehicleRecord,
}

impl ackee_vehicle::Ground for Found<'_> {
    fn under(&self, wheel: usize, mount: Vec3, down: Vec3, reach: f32) -> Option<Under> {
        let desc = &self.record.desc.wheels[wheel];
        let (point, normal, entity) = match desc.cast {
            WheelCast::Ray => (self.physics)
                .raycast_layers(
                    mount,
                    down,
                    reach + desc.radius,
                    Some(self.entity),
                    LayerMask::ALL,
                )
                .map(|hit| (hit.point, hit.normal, hit.entity)),
            WheelCast::Sphere => (self.physics)
                .shape_cast(
                    &ShapeDesc::Ball {
                        radius: desc.radius,
                    },
                    mount,
                    Quat::IDENTITY,
                    down,
                    reach,
                    Some(self.entity),
                    LayerMask::ALL,
                )
                .map(|hit| (hit.point, hit.normal, hit.entity)),
        }?;
        let over = self.record.over.get(wheel).copied().unwrap_or_default();
        let surface = (self.physics.surfaces.get(&entity).copied())
            .or(over.terrain.filter(|_| self.physics.is_terrain(entity)))
            .unwrap_or_default();
        Some(Under {
            point,
            normal,
            surface,
            wetness: over.wetness,
        })
    }
}

impl Physics {
    /// Which parts of a vehicle's step are done for it.
    pub fn set_vehicle_parts(&mut self, parts: VehicleParts) {
        self.parts = parts;
    }

    pub fn vehicle_parts(&self) -> VehicleParts {
        self.parts
    }

    /// The impacts that harmed vehicles in the steps since they were last taken.
    pub fn take_vehicle_impacts(&mut self) -> Vec<VehicleImpact> {
        std::mem::take(&mut self.impacts)
    }

    fn update_dynamics(&mut self, entity: Entity, record: &mut VehicleRecord, dt: f32) {
        let Some(handle) = self.records.get(&entity).map(|r| r.body) else {
            return;
        };
        let Some(body) = self.world.bodies.get(handle).filter(|b| b.is_dynamic()) else {
            return;
        };
        let Some(mut state) = record.state.dynamics.take() else {
            return;
        };
        let desc = record.desc.clone();
        let dynamics = desc.dynamics.as_ref().expect("looked at by the caller");
        let tyres = record.tyres.clone();
        let spec = Spec::new(&desc, dynamics, &tyres);
        let pose = *body.position();
        let inertia = body.mass_properties().effective_world_inv_inertia;
        let axis = |v: Vec3| inertia * v;
        let mut chassis = Chassis {
            position: pose.translation,
            rotation: pose.rotation,
            velocity: body.linvel(),
            spin: body.angvel(),
            centre: body.center_of_mass(),
            mass: body.mass(),
            inverse_inertia: ackee_core::math::Mat3::from_cols(
                axis(Vec3::X),
                axis(Vec3::Y),
                axis(Vec3::Z),
            ),
        };
        let gravity = self.world.gravity * body.gravity_scale();
        let asleep = body.is_sleeping();
        let hit = record.left.map_or(0.0, |v| v.distance(chassis.velocity));
        if self.parts.wear && dynamics.damage.is_some() && hit > 0.0 {
            self.harm(entity, &spec, &mut state, &chassis, hit);
        }
        let input = record.input;
        if self.parts.solve {
            let controls = Controls {
                throttle: input.throttle,
                brake: input.brake,
                steer: input.steer,
                handbrake: if input.handbrake {
                    1.0
                } else {
                    input.handbrake_share
                },
                clutch: input.clutch,
                gear: input.gear,
                helped: self.parts.input,
            };
            let before = chassis;
            let ground = Found {
                physics: self,
                entity,
                record,
            };
            ackee_vehicle::solve(
                &spec,
                &controls,
                &mut state,
                &mut chassis,
                gravity,
                dt,
                &ground,
            );
            // Rapier adds gravity itself.
            let velocity = chassis.velocity - gravity * dt;
            let moved = velocity.distance(before.velocity) > 1e-4
                || chassis.spin.distance(before.spin) > 1e-4;
            if (moved || !asleep)
                && let Some(body) = self.world.bodies.get_mut(handle)
            {
                body.set_linvel(velocity, true);
                body.set_angvel(chassis.spin, true);
            }
        }
        record.left = Some(match self.parts.solve {
            true => chassis.velocity,
            false => chassis.velocity + gravity * dt,
        });
        let forward = chassis.rotation * Vec3::NEG_Z;
        if self.parts.wear {
            let speed = chassis.velocity.length();
            ackee_vehicle::wear(&spec, &mut state, record.air, speed, dt);
        }
        // As every vehicle tells it.
        record.state.gear = state.gear;
        record.state.rpm = state.engine * RPM_PER_RADIAN_SECOND;
        record.state.speed = chassis.velocity.dot(forward);
        record.state.steer = state.steer;
        for (wheel, own) in record.state.wheels.iter_mut().zip(&state.wheels) {
            let under = own.under.filter(|_| own.load > 0.0);
            *wheel = WheelState {
                contact: under.is_some(),
                suspension_length: own.length,
                contact_point: under.map_or(Vec3::ZERO, |u| u.point),
                contact_normal: under.map_or(Vec3::ZERO, |u| u.normal),
                rotation: own.turned,
                steer: own.steer,
                slip: -libm::atanf(own.drift),
                load: own.load,
                sliding: own.slide > 3.0,
            };
        }
        record.state.dynamics = Some(state);
    }

    /// Harms a vehicle by what its chassis hit in the last step, which changed its speed by `hit`.
    /// The impulses share that out and no more: a contact keeps its last one while the two part.
    fn harm(
        &mut self,
        entity: Entity,
        spec: &Spec<'_>,
        state: &mut State,
        chassis: &Chassis,
        hit: f32,
    ) {
        for contact in self.contacts(entity) {
            let push: f32 = contact.points.iter().map(|p| p.impulse).sum();
            if push <= 0.0 {
                continue;
            }
            let at: Vec3 = (contact.points.iter())
                .map(|p| p.point * p.impulse)
                .sum::<Vec3>()
                / push;
            let change = (contact.impulse.length() / chassis.mass.max(1.0)).min(hit);
            let local = chassis.rotation.inverse() * (at - chassis.position);
            let harm = ackee_vehicle::impact(spec, state, local, change);
            if harm > 0.0 {
                self.impacts.push(VehicleImpact {
                    entity,
                    point: at,
                    change,
                    harm,
                });
            }
        }
    }
}

/// What a vehicle adds to [`Physics::world_hash`]: its gear, engine speed, steering and each
/// wheel's length and turn, by their bits.
pub(crate) fn hash_vehicles(
    vehicles: &HashMap<Entity, VehicleRecord>,
    write: &mut impl FnMut(u32),
) {
    let mut entities: Vec<&Entity> = vehicles.keys().collect();
    entities.sort_by_key(|e| e.to_bits());
    for entity in entities {
        let state = &vehicles[entity].state;
        write(state.gear as u32);
        write(state.rpm.to_bits());
        write(state.steer.to_bits());
        for wheel in &state.wheels {
            write(wheel.suspension_length.to_bits());
            write(wheel.rotation.to_bits());
        }
        if let Some(own) = &state.dynamics {
            let whole = [
                own.engine,
                own.clutch,
                own.shifting,
                own.aero_harm,
                own.engine_harm,
                own.gearbox_harm,
            ];
            whole.iter().for_each(|v| write(v.to_bits()));
            for w in &own.wheels {
                let wheel = [w.spin, w.slip, w.drift, w.tyre.tread, w.tyre.wear, w.harm];
                wheel.iter().for_each(|v| write(v.to_bits()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_torque_curve_holds_at_its_ends() {
        let curve = [[1000.0, 100.0], [3000.0, 300.0]];
        assert_eq!(torque_at(&curve, 500.0), 100.0);
        assert_eq!(torque_at(&curve, 2000.0), 200.0);
        assert_eq!(torque_at(&curve, 9000.0), 300.0);
    }

    #[test]
    fn grip_peaks_then_falls_to_sliding() {
        let wheel = WheelDesc {
            grip: 1.0,
            peak_slip: 0.1,
            slide_grip: 0.6,
            ..WheelDesc::default()
        };
        assert_eq!(grip_at(&wheel, 0.05), 0.5);
        assert_eq!(grip_at(&wheel, 0.1), 1.0);
        assert!((grip_at(&wheel, 0.15) - 0.8).abs() < 1e-6);
        assert!((grip_at(&wheel, 1.0) - 0.6).abs() < 1e-6);
    }
}

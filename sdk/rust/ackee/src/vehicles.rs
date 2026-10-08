//! Vehicles (ABI 1.32, Phase 46).
//!
//! An entity with a `vehicle` section on a dynamic chassis is driven by the physics: gameplay
//! sets what it asks of it each fixed step ([`Context::set_vehicle_input`]) and reads what the
//! last step made of that ([`Context::vehicle_state`], [`Context::vehicle_wheel`]).
//!
//! On an engine older than 1.32 every call does nothing and answers `false` or `None`.

use ackee_script_api::*;

use crate::{Context, Entity, Quat, Vec3};

/// What a vehicle is asked to do.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleInput {
    /// -1 to 1: forward drives; backward brakes while rolling forward, then reverses.
    pub throttle: f32,
    /// 0 to 1.
    pub brake: f32,
    /// -1 (left) to 1 (right).
    pub steer: f32,
    pub handbrake: bool,
}

/// A vehicle as its last physics step left it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleState {
    /// 1 and up forward, -1 reverse, 0 neutral.
    pub gear: i32,
    pub rpm: f32,
    /// Metres a second along the chassis's forward.
    pub speed: f32,
    /// Radians, right positive.
    pub steer: f32,
    pub wheel_count: u32,
    pub wheels_on_ground: u32,
}

/// One wheel: where to draw it, and how it grips.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleWheel {
    pub position: Vec3,
    pub rotation: Quat,
    pub suspension_length: f32,
    pub slip: f32,
    pub load: f32,
    pub contact: bool,
    pub sliding: bool,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.32 calls.
    pub fn has_vehicles(&self) -> bool {
        self.api().abi_minor >= ACKEE_VEHICLE_MINOR
    }

    /// Sets what `vehicle` is asked to do from the next physics step. Whether it is a vehicle.
    pub fn set_vehicle_input(&mut self, vehicle: Entity, input: VehicleInput) -> bool {
        let raw = AckeeVehicleInput {
            throttle: input.throttle,
            brake: input.brake,
            steer: input.steer,
            handbrake: input.handbrake,
        };
        // SAFETY: a readable input.
        self.has_vehicles()
            && unsafe { (self.api().vehicle_set_input)(self.raw.host, vehicle.0, &raw) }
    }

    /// `vehicle` as its last physics step left it.
    pub fn vehicle_state(&self, vehicle: Entity) -> Option<VehicleState> {
        if !self.has_vehicles() {
            return None;
        }
        let mut out = AckeeVehicleState::default();
        // SAFETY: `out` is writable.
        unsafe { (self.api().vehicle_state)(self.raw.host, vehicle.0, &mut out) }.then_some(
            VehicleState {
                gear: out.gear,
                rpm: out.rpm,
                speed: out.speed,
                steer: out.steer,
                wheel_count: out.wheel_count,
                wheels_on_ground: out.wheels_on_ground,
            },
        )
    }

    /// One of `vehicle`'s wheels.
    pub fn vehicle_wheel(&self, vehicle: Entity, wheel: u32) -> Option<VehicleWheel> {
        if !self.has_vehicles() {
            return None;
        }
        let mut out = AckeeVehicleWheel::default();
        // SAFETY: `out` is writable.
        unsafe { (self.api().vehicle_wheel)(self.raw.host, vehicle.0, wheel, &mut out) }.then(
            || VehicleWheel {
                position: Vec3::new(out.position.x, out.position.y, out.position.z),
                rotation: Quat::from_xyzw(
                    out.rotation.x,
                    out.rotation.y,
                    out.rotation.z,
                    out.rotation.w,
                ),
                suspension_length: out.suspension_length,
                slip: out.slip,
                load: out.load,
                contact: out.contact,
                sliding: out.sliding,
            },
        )
    }
}

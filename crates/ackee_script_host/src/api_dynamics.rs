//! ABI 1.66 engine functions (ADR 0167): vehicles with `dynamics`, their tyres, wings, aids and harm.
//!
//! The physics solves them ([`ackee_physics::Vehicle`]). Here are the calls, and the three query
//! terms: [`take_vehicle_data`] hands what a system wrote to the vehicles before a step of the
//! physics and [`show_vehicle_data`] says what became of it after one.

use std::collections::HashMap;

use ackee_abi_core::OptOut;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{
    Condition, Physics, TyreDesc, Vehicle, VehicleDesc, VehicleEdit, VehicleHarm, VehicleInput,
};
use ackee_scene::vehicle_dynamics::{
    AidsDesc, ConditionDesc, DynamicsDesc, GearboxKind, MAX_RATE, WheelConditionDesc,
};
use ackee_script_api::*;
use ackee_vehicle::{Spec, State};

use crate::api::HostState;
use crate::api_gameplay::abi_vec3;
use crate::from_abi_entity;

/// The event raised on a vehicle that was harmed, with an [`AckeeVehicleDamaged`].
pub const VEHICLE_DAMAGED: &str = "vehicle.Damaged";

const RPM: f32 = ackee_vehicle::drive::RPM;

/// The query term `"Drivetrain"` ([`AckeeDrivetrainData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DrivetrainData {
    pub gearbox: u32,
    pub gear: i32,
    pub next_gear: i32,
    pub shifting: f32,
    pub rpm: f32,
    pub throttle: f32,
    pub clutch: f32,
    pub torque: f32,
}

/// The query term `"VehicleAids"` ([`AckeeVehicleAidsData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleAidsData {
    pub traction: f32,
    pub antilock: f32,
    pub stability: f32,
    pub traction_slip: f32,
    pub brake_slip: f32,
}

/// The query term `"VehicleDamage"` ([`AckeeVehicleDamageData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleDamageData {
    pub suspension: f32,
    pub aero: f32,
    pub engine: f32,
    pub gearbox: f32,
}

impl Component for DrivetrainData {}
impl Component for VehicleAidsData {}
impl Component for VehicleDamageData {}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<DrivetrainData>() == size_of::<AckeeDrivetrainData>());
    assert!(offset_of!(DrivetrainData, torque) == offset_of!(AckeeDrivetrainData, torque));
    assert!(size_of::<VehicleAidsData>() == size_of::<AckeeVehicleAidsData>());
    assert!(
        offset_of!(VehicleAidsData, brake_slip) == offset_of!(AckeeVehicleAidsData, brake_slip)
    );
    assert!(size_of::<VehicleDamageData>() == size_of::<AckeeVehicleDamageData>());
    assert!(offset_of!(VehicleDamageData, gearbox) == offset_of!(AckeeVehicleDamageData, gearbox));
};

/// What the terms last said, so that what a system wrote is told from it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Told {
    drive: DrivetrainData,
    aids: VehicleAidsData,
    damage: VehicleDamageData,
}

impl Component for Told {}

/// The file of the tyre on each wheel.
#[derive(Debug, Clone, Default, PartialEq)]
struct TyreFiles(Vec<String>);

impl Component for TyreFiles {}

/// The tyres that were read, by file (a resource).
#[derive(Debug, Default)]
struct Tyres(HashMap<String, TyreDesc>);

/// Forgets what was read from files under a folder, as others take their place.
pub(crate) fn forget_files(world: &mut World, folder: &str) {
    if let Some(files) = world.resource_mut::<Tyres>() {
        files.0.retain(|name, _| !name.starts_with(folder));
    }
}

/// A tyre, read once. An ordinary one for an empty name; `None`, logged, for a file that is none.
fn tyre(world: &mut World, file: &str) -> Option<TyreDesc> {
    if file.is_empty() {
        return Some(TyreDesc::default());
    }
    if let Some(tyre) = world.resource::<Tyres>().and_then(|all| all.0.get(file)) {
        return Some(*tyre);
    }
    let root = world.resource::<ackee_scene::AssetRoot>();
    let path = root.map_or_else(|| file.into(), |root| root.0.join(file));
    match TyreDesc::load_file(&path) {
        Ok(tyre) => {
            if world.resource::<Tyres>().is_none() {
                world.insert_resource(Tyres::default());
            }
            let all = world.resource_mut::<Tyres>().expect("inserted above");
            all.0.insert(file.to_owned(), tyre);
            Some(tyre)
        }
        Err(error) => {
            ackee_core::log::error!(%error, "a tyre cannot be used");
            None
        }
    }
}

/// Makes an entity the vehicle its scene says, with its tyres on and in the condition it was saved
/// in.
pub fn load_vehicle(world: &mut World, entity: Entity, desc: &VehicleDesc) {
    let mut vehicle = Vehicle::new(desc.clone());
    let Some(dynamics) = &mut vehicle.desc.dynamics else {
        let _ = world.insert(entity, vehicle);
        return;
    };
    let condition = dynamics.condition.take();
    let dynamics = dynamics.clone();
    let worn = |w: usize| condition.as_ref().and_then(|c| c.wheels.get(w));
    let spec = Spec::new(desc, &dynamics, &[]);
    let files: Vec<String> = (0..desc.wheels.len())
        .map(|w| match worn(w) {
            Some(worn) => worn.tyre.clone(),
            None => spec.axles[spec.axle_of[w]].tyre.clone(),
        })
        .collect();
    vehicle.tyres = (files.iter())
        .map(|file| tyre(world, file).unwrap_or_default())
        .collect();
    if let Some(saved) = &condition {
        let spec = Spec::new(desc, &dynamics, &vehicle.tyres);
        let mut state = State::new(&spec, vehicle.air);
        for (wheel, saved) in state.wheels.iter_mut().zip(&saved.wheels) {
            wheel.tyre = Condition {
                tread: saved.tread,
                body: saved.body,
                pressure: saved.pressure,
                wear: saved.wear,
            };
            (wheel.brake_heat, wheel.harm) = (saved.brake, saved.harm);
        }
        state.wings.clone_from(&saved.wings);
        (state.aero_harm, state.engine_harm) = (saved.aero, saved.engine);
        state.gearbox_harm = saved.gearbox;
        vehicle.state.dynamics = Some(Box::new(state));
    }
    let told = told(&vehicle, &dynamics);
    let _ = world.insert(entity, vehicle);
    let _ = world.insert(entity, TyreFiles(files));
    show(world, entity, told);
}

/// What a scene says of a vehicle, as it is now.
pub fn save_vehicle(world: &World, entity: Entity) -> Option<VehicleDesc> {
    let vehicle = world.get::<Vehicle>(entity)?;
    // One that parts set up is saved without them, and they beside it.
    let mut desc = crate::api_assembly::vehicle_base(world, entity).map_or_else(
        || vehicle.desc.clone(),
        |base| {
            let mut desc = base.clone();
            if let (Some(own), Some(now)) = (&mut desc.dynamics, &vehicle.desc.dynamics) {
                (own.substeps, own.aids) = (now.substeps, now.aids);
                own.drivetrain.gearbox = now.drivetrain.gearbox;
            }
            desc
        },
    );
    if let (Some(dynamics), Some(state)) = (&mut desc.dynamics, &vehicle.state.dynamics) {
        let files = world.get::<TyreFiles>(entity);
        let file = |w: usize| files.and_then(|files| files.0.get(w)).cloned();
        dynamics.condition = Some(ConditionDesc {
            wheels: (state.wheels.iter().enumerate())
                .map(|(w, wheel)| WheelConditionDesc {
                    tyre: file(w).unwrap_or_default(),
                    pressure: wheel.tyre.pressure,
                    tread: wheel.tyre.tread,
                    body: wheel.tyre.body,
                    brake: wheel.brake_heat,
                    wear: wheel.tyre.wear,
                    harm: wheel.harm,
                })
                .collect(),
            wings: state.wings.clone(),
            aero: state.aero_harm,
            engine: state.engine_harm,
            gearbox: state.gearbox_harm,
        });
    }
    Some(desc)
}

fn told(vehicle: &Vehicle, dynamics: &DynamicsDesc) -> Told {
    let aids = dynamics.aids;
    let mut drive = DrivetrainData {
        gearbox: dynamics.drivetrain.gearbox as u32,
        rpm: vehicle.desc.engine.idle_rpm,
        clutch: 1.0,
        ..DrivetrainData::default()
    };
    let mut damage = VehicleDamageData::default();
    if let Some(state) = &vehicle.state.dynamics {
        drive = DrivetrainData {
            gear: state.gear,
            next_gear: if state.shifting > 0.0 {
                state.next_gear
            } else {
                state.gear
            },
            shifting: state.shifting,
            rpm: state.engine * RPM,
            throttle: state.throttle,
            clutch: state.clutch,
            torque: state.carried,
            ..drive
        };
        damage = VehicleDamageData {
            suspension: state.wheels.iter().map(|w| w.harm).fold(0.0, f32::max),
            aero: state.aero_harm,
            engine: state.engine_harm,
            gearbox: state.gearbox_harm,
        };
    }
    Told {
        drive,
        aids: VehicleAidsData {
            traction: aids.traction,
            antilock: aids.antilock,
            stability: aids.stability,
            traction_slip: aids.traction_slip,
            brake_slip: aids.brake_slip,
        },
        damage,
    }
}

fn show(world: &mut World, entity: Entity, told: Told) {
    let _ = world.insert(entity, told.drive);
    let _ = world.insert(entity, told.aids);
    let _ = world.insert(entity, told.damage);
    let _ = world.insert(entity, told);
}

fn share(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn gearbox(kind: u32) -> Option<GearboxKind> {
    match kind {
        ACKEE_GEARBOX_AUTOMATIC => Some(GearboxKind::Automatic),
        ACKEE_GEARBOX_SEQUENTIAL => Some(GearboxKind::Sequential),
        ACKEE_GEARBOX_MANUAL => Some(GearboxKind::Manual),
        _ => None,
    }
}

/// Before a step of the physics: what systems wrote of the terms goes to the vehicles.
pub fn take_vehicle_data(world: &mut World) {
    let written: Vec<(Entity, Told, Told)> = (world.query_ref::<(Entity, &Told)>())
        .filter_map(|(entity, was)| {
            let now = Told {
                drive: *world.get(entity)?,
                aids: *world.get(entity)?,
                damage: *world.get(entity)?,
            };
            (now != *was).then_some((entity, *was, now))
        })
        .collect();
    for (entity, was, now) in written {
        let Some(vehicle) = world.get_mut::<Vehicle>(entity) else {
            continue;
        };
        let Some(dynamics) = &mut vehicle.desc.dynamics else {
            continue;
        };
        if now.drive.gearbox != was.drive.gearbox
            && let Some(kind) = gearbox(now.drive.gearbox)
        {
            dynamics.drivetrain.gearbox = kind;
        }
        if now.aids != was.aids {
            let slip = |v: f32, was: f32| if v.is_finite() && v > 0.0 { v } else { was };
            dynamics.aids = AidsDesc {
                traction: share(now.aids.traction),
                antilock: share(now.aids.antilock),
                stability: share(now.aids.stability),
                traction_slip: slip(now.aids.traction_slip, was.aids.traction_slip),
                brake_slip: slip(now.aids.brake_slip, was.aids.brake_slip),
            };
        }
        let (a, b) = (now.damage, was.damage);
        if (a.aero, a.engine, a.gearbox) != (b.aero, b.engine, b.gearbox) {
            vehicle.edit(VehicleEdit::Harm(VehicleHarm {
                aero: share(a.aero),
                engine: share(a.engine),
                gearbox: share(a.gearbox),
            }));
        }
        if a.suspension != b.suspension {
            for wheel in 0..vehicle.desc.wheels.len() {
                vehicle.edit(VehicleEdit::WheelHarm(wheel, share(a.suspension)));
            }
        }
    }
}

/// After a step of the physics: the terms say how the vehicles are, and those that were harmed hear
/// of it.
pub fn show_vehicle_data(world: &mut World) {
    let fresh: Vec<(Entity, Told)> = (world.query_ref::<(Entity, &Vehicle)>())
        .filter_map(|(entity, vehicle)| {
            let now = told(vehicle, vehicle.desc.dynamics.as_ref()?);
            (world.get::<Told>(entity) != Some(&now)).then_some((entity, now))
        })
        .collect();
    for (entity, now) in fresh {
        show(world, entity, now);
    }
    let impacts = (world.resource_mut::<Physics>()).map(Physics::take_vehicle_impacts);
    for impact in impacts.unwrap_or_default() {
        let words = [
            impact.point.x,
            impact.point.y,
            impact.point.z,
            impact.change,
            impact.harm,
        ];
        let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_ne_bytes()).collect();
        world.send_event(Some(impact.entity), VEHICLE_DAMAGED, &bytes);
    }
}

fn dynamic(world: &mut World, entity: AckeeEntity) -> Option<&mut Vehicle> {
    (world.get_mut::<Vehicle>(from_abi_entity(entity))).filter(|v| v.desc.dynamics.is_some())
}

/// The wheels a call means.
fn wheels(vehicle: &Vehicle, wheel: u32) -> std::ops::Range<usize> {
    let count = vehicle.desc.wheels.len();
    match wheel {
        ACKEE_ALL_WHEELS => 0..count,
        w if (w as usize) < count => w as usize..w as usize + 1,
        _ => 0..0,
    }
}

pub(crate) fn vehicle_set_controls(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    controls: AckeeVehicleControls,
) -> bool {
    let finite = |v: f32, least: f32| {
        if v.is_finite() {
            v.clamp(least, 1.0)
        } else {
            0.0
        }
    };
    let Some(vehicle) = world.get_mut::<Vehicle>(from_abi_entity(entity)) else {
        return false;
    };
    let handbrake = finite(controls.handbrake, 0.0);
    vehicle.input = VehicleInput {
        throttle: finite(controls.throttle, -1.0),
        brake: finite(controls.brake, 0.0),
        steer: finite(controls.steer, -1.0),
        // One without `dynamics` has it on or off.
        handbrake: if vehicle.desc.dynamics.is_some() {
            handbrake >= 1.0
        } else {
            handbrake > 0.5
        },
        handbrake_share: handbrake,
        clutch: finite(controls.clutch, 0.0),
        gear: (controls.gear != ACKEE_GEAR_ANY).then_some(controls.gear),
    };
    true
}

pub(crate) fn vehicle_set_substeps(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    substeps: u32,
) -> bool {
    let Some(vehicle) = dynamic(world, entity) else {
        return false;
    };
    let Some(dynamics) = &mut vehicle.desc.dynamics else {
        return false;
    };
    dynamics.substeps = substeps.clamp(1, MAX_RATE as u32);
    true
}

pub(crate) fn vehicle_set_tyre(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    wheel: u32,
    file: &str,
) -> bool {
    if dynamic(world, entity).is_none_or(|v| wheels(v, wheel).is_empty()) {
        return false;
    }
    let Some(vehicle) = dynamic(world, entity) else {
        return false;
    };
    let mut which = wheels(vehicle, wheel);
    let entity = from_abi_entity(entity);
    which.all(|wheel| fit_tyre(world, entity, wheel, file))
}

/// Puts a new tyre on one wheel. False, with the reason in the log, where its file cannot be used.
pub(crate) fn fit_tyre(world: &mut World, entity: Entity, wheel: usize, file: &str) -> bool {
    let Some(tyre) = tyre(world, file) else {
        return false;
    };
    let Some(vehicle) = world.get_mut::<Vehicle>(entity) else {
        return false;
    };
    (vehicle.tyres).resize(vehicle.desc.wheels.len(), TyreDesc::default());
    vehicle.tyres[wheel] = tyre;
    let mut new = Condition::new(&tyre, vehicle.air);
    if let Some(dynamics) = &vehicle.desc.dynamics {
        let spec = Spec::new(&vehicle.desc, dynamics, &[]);
        let pressure = spec.axles[spec.axle_of[wheel]].pressure;
        if pressure > 0.0 {
            new.pressure = pressure;
        }
    }
    let brake = brake_heat(vehicle, wheel);
    vehicle.edit(VehicleEdit::Tyre(wheel, new, brake));
    if let Some(own) = (world.get_mut::<TyreFiles>(entity)).and_then(|files| files.0.get_mut(wheel))
    {
        file.clone_into(own);
    }
    true
}

/// Blows one wheel's tyre up to a pressure when cold; to its own at 0.
pub(crate) fn set_pressure(world: &mut World, entity: Entity, wheel: usize, pressure: f32) {
    let Some(vehicle) = world.get_mut::<Vehicle>(entity) else {
        return;
    };
    let tyre = vehicle.tyres.get(wheel).copied().unwrap_or_default();
    let worn = (vehicle.state.dynamics.as_ref()).and_then(|s| s.wheels.get(wheel));
    let mut now = worn.map_or_else(|| Condition::new(&tyre, vehicle.air), |w| w.tyre);
    now.pressure = if pressure > 0.0 {
        pressure
    } else {
        tyre.pressure
    };
    let brake = brake_heat(vehicle, wheel);
    vehicle.edit(VehicleEdit::Tyre(wheel, now, brake));
}

fn brake_heat(vehicle: &Vehicle, wheel: usize) -> f32 {
    (vehicle.state.dynamics.as_ref())
        .and_then(|state| state.wheels.get(wheel))
        .map_or(vehicle.air, |wheel| wheel.brake_heat)
}

pub(crate) fn vehicle_tyre(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    wheel: u32,
    out: OptOut<'_, AckeeVehicleTyre>,
) -> bool {
    let wheel = dynamic(world, entity)
        .and_then(|vehicle| vehicle.state.dynamics.as_ref())
        .and_then(|state| state.wheels.get(wheel as usize));
    let Some(w) = wheel else {
        return false;
    };
    out.set(AckeeVehicleTyre {
        tread: w.tyre.tread,
        body: w.tyre.body,
        brake: w.brake_heat,
        pressure: w.tyre.pressure_now(),
        cold_pressure: w.tyre.pressure,
        wear: w.tyre.wear,
        grip: w.grip,
        load: w.load,
        along: w.along,
        across: w.across,
        slip: w.slip,
        slip_angle: -libm::atanf(w.drift),
        slide: w.slide,
        spin: w.spin,
        harm: w.harm,
    });
    true
}

pub(crate) fn vehicle_tyre_set_condition(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    wheel: u32,
    condition: AckeeTyreCondition,
) -> bool {
    let c = condition;
    let sound = [c.pressure, c.tread, c.body, c.wear];
    if !sound.iter().all(|v| v.is_finite()) || c.pressure < 0.0 {
        return false;
    }
    let Some(vehicle) = dynamic(world, entity) else {
        return false;
    };
    let which = wheels(vehicle, wheel);
    for w in which.clone() {
        let condition = Condition {
            tread: c.tread,
            body: c.body,
            pressure: c.pressure,
            wear: share(c.wear),
        };
        let brake = brake_heat(vehicle, w);
        vehicle.edit(VehicleEdit::Tyre(w, condition, brake));
    }
    !which.is_empty()
}

pub(crate) fn vehicle_steering_force(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> f32 {
    dynamic(world, entity)
        .and_then(|vehicle| vehicle.state.dynamics.as_ref())
        .map_or(0.0, |state| state.steer_force)
}

pub(crate) fn vehicle_set_aero_surface(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    surface: u32,
    degrees: f32,
) -> bool {
    let surface = surface as usize;
    let Some(vehicle) = dynamic(world, entity).filter(|_| degrees.is_finite()) else {
        return false;
    };
    let wings = (vehicle.desc.dynamics.as_ref()).map_or(&[][..], |d| &d.aero.surfaces);
    let Some(wing) = wings.get(surface) else {
        return false;
    };
    let degrees = degrees.clamp(wing.least.min(wing.most), wing.most.max(wing.least));
    vehicle.edit(VehicleEdit::Wing(surface, degrees))
}

/// A vector as its bytes go into an event.
pub(crate) fn vec3_bytes(v: Vec3) -> [u8; 12] {
    let v = abi_vec3(v);
    let mut out = [0; 12];
    out[0..4].copy_from_slice(&v.x.to_ne_bytes());
    out[4..8].copy_from_slice(&v.y.to_ne_bytes());
    out[8..12].copy_from_slice(&v.z.to_ne_bytes());
    out
}

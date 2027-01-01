//! ABI 1.67 engine functions (ADR 0168): things built from parts.
//!
//! An [`Assembly`] is what is on an entity and what that comes to ([`ackee_assembly::Built`]). Each
//! change works it out again, and sets the entity's vehicle and the mass of its body up by it. The
//! vehicle is always set up from what the scene says of it, so taking a part off puts back what it
//! changed.
//!
//! The query terms are the engine's own view of it: [`show_assemblies`] says what an engine does
//! after each step of the physics, [`wear_assemblies`] warms and wears it, and
//! [`take_vehicle_setup`] and [`show_vehicle_setup`] are a vehicle's numbers both ways.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ackee_abi_core::{OptOut, SliceOut, TextOut};
use ackee_assembly::{Built, Input, Parts, Use, setup};
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{BodyMass, Vehicle, VehicleDesc, VehicleEdit};
use ackee_scene::assembly::{
    AssemblyDesc, AssemblyFile, FittedDesc, LimitsDesc, MAX_DEPTH, MAX_PARTS, PartDesc,
    TuneCurveDesc, TuneDesc, is_curve,
};
use ackee_script_api::*;
use ackee_vfs::pack::normalize_name;

use crate::api::HostState;
use crate::api_gameplay::abi_vec3;
use crate::{from_abi_entity, to_abi_entity};

/// The event raised on an assembly as one of its parts fails, with an [`AckeePartFailed`].
pub const PART_FAILED: &str = "parts.Failed";

/// How much further a part wears before what that does is worked out again.
const WEAR_STEP: f32 = 0.02;

/// The numbers of the query term `"VehicleSetup"` ([`AckeeVehicleSetupData`]), in its order.
pub const SETUP: [&str; 32] = [
    "front.pressure",
    "rear.pressure",
    "front.camber",
    "rear.camber",
    "front.toe",
    "rear.toe",
    "front.spring",
    "rear.spring",
    "front.bump",
    "rear.bump",
    "front.rebound",
    "rear.rebound",
    "front.bar",
    "rear.bar",
    "front.ride_height",
    "rear.ride_height",
    "front.preload",
    "rear.preload",
    "vehicle.final_drive",
    "vehicle.gear1",
    "vehicle.gear2",
    "vehicle.gear3",
    "vehicle.gear4",
    "vehicle.gear5",
    "vehicle.gear6",
    "vehicle.gear7",
    "vehicle.gear8",
    "vehicle.brake_torque",
    "vehicle.brake_bias",
    "vehicle.steer_ratio",
    "vehicle.wing1",
    "vehicle.wing2",
];

/// The query term `"VehicleSetup"`: one number for each of [`SETUP`], 0 where it has none.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VehicleSetupData {
    pub values: [f32; SETUP.len()],
}

/// The query term `"EngineModel"` ([`AckeeEngineModelData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct EngineModelData {
    pub rpm: f32,
    pub throttle: f32,
    pub heat: f32,
    pub torque: f32,
    pub power: f32,
    pub boost: f32,
    pub mixture: f32,
    pub knock: f32,
    pub fuel: f32,
}

/// The query term `"Assembly"` ([`AckeeAssemblyData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AssemblyData {
    pub mass: f32,
    pub centre: [f32; 3],
    pub parts: u32,
    pub failed: u32,
    pub wear: f32,
}

impl Component for VehicleSetupData {}
impl Component for EngineModelData {}
impl Component for AssemblyData {}

const _: () = {
    use std::mem::offset_of;
    assert!(size_of::<VehicleSetupData>() == size_of::<AckeeVehicleSetupData>());
    assert!(offset_of!(AckeeVehicleSetupData, final_drive) == 18 * 4);
    assert!(offset_of!(AckeeVehicleSetupData, wing2) == (SETUP.len() - 1) * 4);
    assert!(size_of::<EngineModelData>() == size_of::<AckeeEngineModelData>());
    assert!(offset_of!(EngineModelData, fuel) == offset_of!(AckeeEngineModelData, fuel));
    assert!(size_of::<AssemblyData>() == size_of::<AckeeAssemblyData>());
    assert!(offset_of!(AssemblyData, wear) == offset_of!(AckeeAssemblyData, wear));
};

/// What the `VehicleSetup` of an entity last said.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SetupTold(VehicleSetupData);

impl Component for SetupTold {}

/// What is built on an entity.
#[derive(Debug, Clone)]
pub struct Assembly {
    pub desc: AssemblyDesc,
    pub built: Built,
    parts: Parts,
    /// The vehicle as the scene says it, without any of this.
    base: Option<VehicleDesc>,
    /// How worn each part was when this was worked out.
    at_wear: Vec<f32>,
    /// Degrees of its engine.
    heat: f32,
    /// Another with each change to what is on it, for whoever draws it.
    pub version: u64,
}

impl Component for Assembly {}

/// How many versions there were of assemblies and liveries (a resource). One that is built where
/// another was has a number that the other never had.
#[derive(Debug, Default)]
struct Versions(u64);

pub(crate) fn next_version(world: &mut World) -> u64 {
    if world.resource::<Versions>().is_none() {
        world.insert_resource(Versions::default());
    }
    let versions = world.resource_mut::<Versions>().expect("inserted above");
    versions.0 += 1;
    versions.0
}

/// A part of an assembly that is drawn: the entity made for it, which no save keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartModel {
    pub assembly: Entity,
    pub place: String,
    pub prefab: String,
}

impl Component for PartModel {}

/// The parts that were read, by file (a resource). `None` is one that cannot be used.
#[derive(Debug, Default)]
struct PartFiles(HashMap<String, Option<Arc<PartDesc>>>);

/// Forgets what was read from files under a folder, as others take their place.
pub(crate) fn forget_files(world: &mut World, folder: &str) {
    if let Some(files) = world.resource_mut::<PartFiles>() {
        files.0.retain(|name, _| !name.starts_with(folder));
    }
}

/// An asset's path, where its name stays inside the game's.
pub(crate) fn asset(world: &World, file: &str) -> Option<std::path::PathBuf> {
    if normalize_name(file).as_deref() != Some(file) {
        return None;
    }
    let root = world.resource::<ackee_scene::AssetRoot>();
    Some(root.map_or_else(|| file.into(), |root| root.0.join(file)))
}

/// Reads a file of the game's; the reason is logged where it cannot be used.
pub(crate) fn read<T: AssemblyFile>(world: &World, file: &str) -> Option<T> {
    let Some(path) = asset(world, file) else {
        ackee_core::log::error!(file, "this names no asset");
        return None;
    };
    T::load_file(&path)
        .map_err(|error| ackee_core::log::error!(%error, "a file cannot be used"))
        .ok()
}

/// A part, read once.
fn part(world: &mut World, file: &str) -> Option<Arc<PartDesc>> {
    if let Some(part) = world
        .resource::<PartFiles>()
        .and_then(|all| all.0.get(file))
    {
        return part.clone();
    }
    let part = read::<PartDesc>(world, file).map(Arc::new);
    if world.resource::<PartFiles>().is_none() {
        world.insert_resource(PartFiles::default());
    }
    let all = world.resource_mut::<PartFiles>().expect("inserted above");
    all.0.insert(file.to_owned(), part.clone());
    part
}

fn parts_of(world: &mut World, desc: &AssemblyDesc) -> Parts {
    (desc.parts.iter())
        .filter_map(|on| Some((on.part.clone(), part(world, &on.part)?)))
        .collect::<BTreeMap<_, _>>()
}

/// Works an assembly out again and sets the entity up by it. `keeps` is what is on a vehicle that
/// was saved as worn as it is: its tyres and wings are not new ones.
fn rebuild(world: &mut World, entity: Entity, desc: AssemblyDesc, keeps: bool) {
    let parts = parts_of(world, &desc);
    let was = world.remove::<Assembly>(entity);
    let vehicle = world.get::<Vehicle>(entity).map(|v| v.desc.clone());
    let base = was
        .as_ref()
        .map_or(vehicle.as_ref(), |was| was.base.as_ref())
        .cloned();
    let mut set_up = base.clone();
    // What was set while it ran, and is no part's, stays.
    if let (Some(new), Some(now)) = (
        set_up.as_mut().and_then(|v| v.dynamics.as_mut()),
        vehicle.as_ref().and_then(|v| v.dynamics.as_ref()),
    ) {
        (new.substeps, new.aids) = (now.substeps, now.aids);
        new.drivetrain.gearbox = now.drivetrain.gearbox;
    }
    let built = Built::new(&desc, &parts, set_up.as_mut());
    if let Some(set_up) = set_up {
        set_vehicle_up(world, entity, set_up, keeps);
    }
    // For a body it has now or gets later, as it does while its scene is loaded.
    if built.mass > 0.0 {
        let mass = BodyMass {
            mass: built.mass,
            centre: built.centre,
        };
        let _ = world.insert(entity, mass);
    } else {
        world.remove::<BodyMass>(entity);
    }
    if desc.parts.is_empty() {
        for_no_parts(world, entity);
        return;
    }
    let version = next_version(world);
    let air = world.get::<Vehicle>(entity).map_or(20.0, |v| v.air);
    let assembly = Assembly {
        at_wear: desc.parts.iter().map(|p| p.wear).collect(),
        heat: was.as_ref().map_or(air, |was| was.heat),
        version,
        desc,
        built,
        parts,
        base,
    };
    let _ = world.insert(entity, assembly);
    show(world, entity);
}

/// Nothing is left on it.
fn for_no_parts(world: &mut World, entity: Entity) {
    world.remove::<AssemblyData>(entity);
    world.remove::<EngineModelData>(entity);
}

/// Gives a vehicle what it is now set up as: new tyres on the axles that have others, and the air
/// and the wings where they were set.
fn set_vehicle_up(world: &mut World, entity: Entity, new: VehicleDesc, keeps: bool) {
    let Some(vehicle) = world.get_mut::<Vehicle>(entity) else {
        return;
    };
    let was = std::mem::replace(&mut vehicle.desc, new);
    let (Some(old), Some(now)) = (&was.dynamics, vehicle.desc.dynamics.clone()) else {
        return;
    };
    if keeps {
        return;
    }
    let old_spec = ackee_vehicle::Spec::new(&was, old, &[]);
    let new_spec = ackee_vehicle::Spec::new(&vehicle.desc, &now, &[]);
    let wheels = vehicle.desc.wheels.len();
    let axles: Vec<_> = (0..wheels)
        .map(|w| {
            let of = |spec: &ackee_vehicle::Spec<'_>| {
                (spec.axle_of.get(w)).map(|axle| spec.axles[*axle].clone())
            };
            (of(&old_spec), of(&new_spec))
        })
        .collect();
    for (wing, surface) in now.aero.surfaces.iter().enumerate() {
        if old.aero.surfaces.get(wing).map(|w| w.angle) != Some(surface.angle) {
            vehicle.edit(VehicleEdit::Wing(wing, surface.angle));
        }
    }
    for (w, axles) in axles.into_iter().enumerate() {
        let (Some(old), Some(new)) = axles else {
            continue;
        };
        if old.tyre != new.tyre {
            crate::api_dynamics::fit_tyre(world, entity, w, &new.tyre);
        } else if old.pressure != new.pressure {
            crate::api_dynamics::set_pressure(world, entity, w, new.pressure);
        }
    }
}

/// Puts on an entity what its scene says is built on it.
pub fn load_assembly(world: &mut World, entity: Entity, desc: &AssemblyDesc) -> bool {
    let mut desc = desc.clone();
    if desc.parts.is_empty() && !desc.file.is_empty() {
        let Some(read) = read::<AssemblyDesc>(world, &desc.file) else {
            return false;
        };
        // What the scene tunes counts over what the file does.
        desc = AssemblyDesc {
            tuning: merged(read.tuning, desc.tuning, |t| &t.name),
            curves: merged(read.curves, desc.curves, |t| &t.name),
            parts: read.parts,
            file: String::new(),
        };
    }
    if let Some(problem) = desc.problem() {
        ackee_core::log::error!(%problem, "an assembly cannot be used");
        return false;
    }
    let keeps = (world.get::<Vehicle>(entity)).is_some_and(|v| v.state.dynamics.is_some());
    rebuild(world, entity, desc, keeps);
    true
}

fn merged<T>(mut under: Vec<T>, over: Vec<T>, name: impl Fn(&T) -> &String) -> Vec<T> {
    under.retain(|own| !over.iter().any(|other| name(own) == name(other)));
    under.extend(over);
    under
}

/// What a scene says is built on an entity, as it is now.
pub fn save_assembly(world: &World, entity: Entity) -> Option<AssemblyDesc> {
    Some(world.get::<Assembly>(entity)?.desc.clone())
}

/// A vehicle as its scene says it, for one that parts set up.
pub(crate) fn vehicle_base(world: &World, entity: Entity) -> Option<&VehicleDesc> {
    world.get::<Assembly>(entity)?.base.as_ref()
}

// ----- The rules ------------------------------------------------------------------------------

/// Entities with an assembly, in order.
fn assemblies(world: &World) -> Vec<Entity> {
    let mut all: Vec<Entity> = (world.query_ref::<(Entity, &Assembly)>())
        .map(|(entity, _)| entity)
        .collect();
    all.sort_unstable_by_key(|entity| entity.to_bits());
    all
}

/// What an assembly's engine is doing: its vehicle says how fast it turns, and a game does where
/// there is none.
fn engine_now(world: &World, entity: Entity) -> Option<(EngineModelData, f32)> {
    let assembly = world.get::<Assembly>(entity)?;
    let engine = assembly.built.engine.as_ref()?;
    let own = world.get::<EngineModelData>(entity).copied();
    let mut now = own.unwrap_or(EngineModelData {
        heat: assembly.heat,
        ..EngineModelData::default()
    });
    let vehicle = world.get::<Vehicle>(entity);
    let air = vehicle.map_or(20.0, |v| v.air);
    if let Some(vehicle) = vehicle {
        let state = vehicle.state.dynamics.as_ref();
        (now.rpm, now.throttle) = match state {
            Some(state) => (
                state.engine * ackee_vehicle::drive::RPM,
                state.throttle.clamp(0.0, 1.0),
            ),
            None => (vehicle.state.rpm, vehicle.input.throttle.clamp(0.0, 1.0)),
        };
    }
    for v in [&mut now.rpm, &mut now.throttle, &mut now.heat] {
        if !v.is_finite() {
            *v = 0.0;
        }
    }
    let running = engine.run(now.rpm, now.throttle, now.heat, air);
    Some((
        EngineModelData {
            torque: running.torque,
            power: running.power,
            boost: running.boost,
            mixture: running.mixture,
            knock: running.knock,
            fuel: running.fuel,
            ..now
        },
        running.waste,
    ))
}

fn show(world: &mut World, entity: Entity) {
    match engine_now(world, entity) {
        Some((now, _)) if world.get::<EngineModelData>(entity) != Some(&now) => {
            let _ = world.insert(entity, now);
        }
        None => {
            world.remove::<EngineModelData>(entity);
        }
        _ => {}
    }
    let Some(assembly) = world.get::<Assembly>(entity) else {
        return;
    };
    let parts = &assembly.desc.parts;
    let data = AssemblyData {
        mass: assembly.built.mass,
        centre: assembly.built.centre.to_array(),
        parts: parts.len() as u32,
        failed: parts.iter().filter(|p| p.failed).count() as u32,
        wear: parts.iter().map(|p| p.wear).fold(0.0, f32::max),
    };
    if world.get::<AssemblyData>(entity) != Some(&data) {
        let _ = world.insert(entity, data);
    }
}

/// After a step of the physics: the terms say how the assemblies are.
pub fn show_assemblies(world: &mut World) {
    for entity in assemblies(world) {
        show(world, entity);
    }
}

/// The rule `parts.wear`: an engine warms by what it does, and parts wear by it, by the way and by
/// the time they are used for.
pub fn wear_assemblies(world: &mut World, seconds: f32) {
    for entity in assemblies(world) {
        let (mut heat, mut waste, mut running, mut rpm) = (0.0, 0.0, Default::default(), 0.0);
        if let Some((now, wasted)) = engine_now(world, entity) {
            (heat, waste, rpm) = (now.heat, wasted, now.rpm);
            running = ackee_assembly::Running {
                torque: now.torque,
                power: now.power,
                boost: now.boost,
                mixture: now.mixture,
                knock: now.knock,
                fuel: now.fuel,
                waste,
            };
        }
        let (speed, air) =
            (world.get::<Vehicle>(entity)).map_or((0.0, 20.0), |v| (v.state.speed, v.air));
        let Some(assembly) = world.get_mut::<Assembly>(entity) else {
            continue;
        };
        if let Some(engine) = &assembly.built.engine {
            heat = engine.warm(heat, waste, speed, air, seconds);
            assembly.heat = heat;
        }
        let used = Use {
            seconds,
            distance: speed.abs() * seconds,
            running,
            rpm,
            heat,
        };
        let failed =
            ackee_assembly::wear(&mut assembly.desc, &assembly.built, &assembly.parts, &used);
        let worn = (assembly.desc.parts.iter().zip(&assembly.at_wear))
            .any(|(part, was)| (part.wear - was).abs() >= WEAR_STEP);
        let places: Vec<u32> = (failed.iter())
            .filter_map(|part| {
                let mut all = assembly.built.places.values();
                all.position(|place| place.part == Some(*part))
                    .map(|i| i as u32)
            })
            .collect();
        let desc = (worn || !failed.is_empty()).then(|| assembly.desc.clone());
        if let Some(own) = world.get_mut::<EngineModelData>(entity) {
            own.heat = heat;
        }
        if let Some(desc) = desc {
            let version = world.get::<Assembly>(entity).map_or(0, |a| a.version);
            rebuild(world, entity, desc, false);
            // The same parts are on it.
            if let Some(assembly) = world.get_mut::<Assembly>(entity) {
                assembly.version = version;
            }
        }
        for place in places {
            world.send_event(Some(entity), PART_FAILED, &place.to_ne_bytes());
        }
    }
}

fn setup_of(vehicle: &Vehicle) -> Option<VehicleSetupData> {
    vehicle.desc.dynamics.as_ref()?;
    Some(VehicleSetupData {
        values: setup::many(&vehicle.desc, SETUP).map(|v| v.unwrap_or(0.0)),
    })
}

/// Before a step of the physics: what systems wrote of `VehicleSetup` goes to the vehicles. On one
/// that is built from parts it is tuning, which the parts must allow.
pub fn take_vehicle_setup(world: &mut World) {
    let written: Vec<(Entity, VehicleSetupData, VehicleSetupData)> =
        (world.query_ref::<(Entity, &SetupTold, &VehicleSetupData)>())
            .filter(|(_, told, now)| told.0 != **now)
            .map(|(entity, told, now)| (entity, told.0, *now))
            .collect();
    for (entity, was, now) in written {
        let changed = (SETUP.iter().zip(was.values.iter().zip(&now.values)))
            .filter(|(_, (was, now))| was != now && now.is_finite())
            .map(|(name, (_, now))| (*name, *now));
        if let Some(assembly) = world.get::<Assembly>(entity) {
            let mut desc = assembly.desc.clone();
            for (name, value) in changed {
                tune_in(&mut desc, &assembly.built, name, value);
            }
            if desc != assembly.desc {
                rebuild(world, entity, desc, false);
            }
        } else if let Some(vehicle) = world.get::<Vehicle>(entity) {
            let mut desc = vehicle.desc.clone();
            for (name, value) in changed {
                setup::set(&mut desc, name, value);
            }
            set_vehicle_up(world, entity, desc, false);
        }
        show_setup(world, entity);
    }
}

fn show_setup(world: &mut World, entity: Entity) {
    let Some(now) = world.get::<Vehicle>(entity).and_then(setup_of) else {
        return;
    };
    if world.get::<SetupTold>(entity) != Some(&SetupTold(now))
        || world.get::<VehicleSetupData>(entity) != Some(&now)
    {
        let _ = world.insert(entity, now);
        let _ = world.insert(entity, SetupTold(now));
    }
}

/// After a step of the physics: `VehicleSetup` says how the vehicles are set up.
pub fn show_vehicle_setup(world: &mut World) {
    let all: Vec<Entity> = (world.query_ref::<(Entity, &Vehicle)>())
        .filter(|(_, vehicle)| vehicle.desc.dynamics.is_some())
        .map(|(entity, _)| entity)
        .collect();
    for entity in all {
        show_setup(world, entity);
    }
}

// ----- The calls ------------------------------------------------------------------------------

fn assembly(world: &World, entity: AckeeEntity) -> Option<&Assembly> {
    world.get::<Assembly>(from_abi_entity(entity))
}

/// Takes off what is at a place and on it.
fn take_off(desc: &mut AssemblyDesc, place: &str) {
    let under = format!("{place}/");
    (desc.parts).retain(|p| !place.is_empty() && p.place != place && !p.place.starts_with(&under));
}

/// Takes off what is on no place, or on one that it does not fit, until all that is left is.
fn settle(world: &mut World, desc: &mut AssemblyDesc) {
    for _ in 0..MAX_DEPTH {
        let parts = parts_of(world, desc);
        let built = Built::new(desc, &parts, None);
        let count = desc.parts.len();
        let mut index = 0;
        desc.parts.retain(|on| {
            let place = built.places.get(&on.place);
            index += 1;
            place.is_some_and(|place| {
                place.part == Some(index - 1) && parts.get(&on.part).is_some_and(|p| place.fits(p))
            })
        });
        if desc.parts.len() == count {
            return;
        }
    }
}

pub(crate) fn assembly_fit(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    place: &str,
    file: &str,
) -> u32 {
    let entity = from_abi_entity(entity);
    if !world.is_alive(entity) {
        return ACKEE_FIT_NO_ENTITY;
    }
    let Some(new) = part(world, file) else {
        return ACKEE_FIT_NO_PART;
    };
    let mut desc = AssemblyDesc::default();
    if !place.is_empty() {
        let Some(assembly) = world.get::<Assembly>(entity) else {
            return ACKEE_FIT_NO_PLACE;
        };
        let Some(own) = assembly.built.places.get(place) else {
            return ACKEE_FIT_NO_PLACE;
        };
        if !own.fits(&new) {
            return ACKEE_FIT_WRONG_KIND;
        }
        if assembly.desc.parts.len() >= MAX_PARTS {
            return ACKEE_FIT_NO_PLACE;
        }
    }
    if let Some(assembly) = world.get::<Assembly>(entity) {
        desc = assembly.desc.clone();
    }
    desc.parts.retain(|p| p.place != place);
    desc.parts.push(FittedDesc {
        place: place.to_owned(),
        part: file.to_owned(),
        ..FittedDesc::default()
    });
    settle(world, &mut desc);
    rebuild(world, entity, desc, false);
    ACKEE_FIT_OK
}

pub(crate) fn assembly_take(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    place: &str,
) -> bool {
    let Some(own) = assembly(world, entity).filter(|a| a.built.part_at(place).is_some()) else {
        return false;
    };
    let mut desc = own.desc.clone();
    take_off(&mut desc, place);
    rebuild(world, from_abi_entity(entity), desc, false);
    true
}

pub(crate) fn assembly_place_count(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    assembly(world, entity).map_or(0, |a| a.built.places.len() as u32)
}

pub(crate) fn assembly_place_name(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
    out: TextOut<'_>,
) -> usize {
    (assembly(world, entity))
        .and_then(|a| a.built.places.keys().nth(index as usize))
        .map_or(0, |name| out.put(name))
}

pub(crate) fn assembly_place(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    place: &str,
    out: OptOut<'_, AckeeAssemblyPlace>,
) -> bool {
    let Some(assembly) = assembly(world, entity) else {
        return false;
    };
    let Some(own) = assembly.built.places.get(place) else {
        return false;
    };
    let on = own.part.map(|part| &assembly.desc.parts[part]);
    let mass = on
        .and_then(|on| assembly.parts.get(&on.part))
        .map_or(0.0, |p| p.mass);
    let model = (world.query_ref::<(Entity, &PartModel)>())
        .find(|(_, model)| model.assembly == from_abi_entity(entity) && model.place == place)
        .map_or(AckeeEntity::default(), |(model, _)| to_abi_entity(model));
    let turned = own.spot.rotation;
    out.set(AckeeAssemblyPlace {
        model,
        position: abi_vec3(own.spot.at),
        rotation: AckeeQuat {
            x: turned.x,
            y: turned.y,
            z: turned.z,
            w: turned.w,
        },
        needed: u32::from(own.needed),
        taken: u32::from(on.is_some()),
        failed: u32::from(on.is_some_and(|on| on.failed)),
        wear: on.map_or(0.0, |on| on.wear),
        mass,
    });
    true
}

pub(crate) fn assembly_place_text(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    place: &str,
    field: u32,
    out: TextOut<'_>,
) -> usize {
    let text = assembly(world, entity).and_then(|assembly| {
        let own = assembly.built.places.get(place)?;
        if field == ACKEE_PLACE_TAKES {
            return Some(own.takes.join("\n"));
        }
        let on = &assembly.desc.parts[own.part?];
        let part = assembly.parts.get(&on.part)?;
        match field {
            ACKEE_PLACE_PART => Some(on.part.clone()),
            ACKEE_PLACE_NAME => Some(part.name.clone()),
            ACKEE_PLACE_KIND => Some(part.kind.clone()),
            _ => None,
        }
    });
    text.map_or(0, |text| out.put(&text))
}

pub(crate) fn assembly_set_wear(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    place: &str,
    wear: f32,
    failed: bool,
) -> bool {
    let Some(own) = assembly(world, entity).filter(|_| wear.is_finite()) else {
        return false;
    };
    let Some(part) = own.built.part_at(place) else {
        return false;
    };
    let mut desc = own.desc.clone();
    (desc.parts[part].wear, desc.parts[part].failed) = (wear.clamp(0.0, 1.0), failed);
    rebuild(world, from_abi_entity(entity), desc, false);
    true
}

pub(crate) fn assembly_value(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    out: OptOut<'_, AckeeAssemblyValue>,
) -> bool {
    let Some(own) = assembly(world, entity) else {
        return false;
    };
    let Some(value) = own.built.values.get(name) else {
        return false;
    };
    let change = own.built.changes.get(name);
    let bounds = change.and_then(|c| c.bounds);
    let [least, most] = bounds.unwrap_or([*value; 2]);
    out.set(AckeeAssemblyValue {
        value: *value,
        least,
        most,
        tunable: u32::from(bounds.is_some()),
        tuned: u32::from(change.is_some_and(|c| c.tune.is_some())),
    });
    true
}

pub(crate) fn assembly_value_count(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    assembly(world, entity).map_or(0, |a| a.built.values.len() as u32)
}

pub(crate) fn assembly_value_name(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
    out: TextOut<'_>,
) -> usize {
    (assembly(world, entity))
        .and_then(|a| a.built.values.keys().nth(index as usize))
        .map_or(0, |name| out.put(name))
}

/// Tunes a number where a part says it may be.
fn tune_in(desc: &mut AssemblyDesc, built: &Built, name: &str, value: f32) -> bool {
    let Some([least, most]) = built.changes.get(name).and_then(|c| c.bounds) else {
        return false;
    };
    let value = value.clamp(least, most);
    match desc.tuning.iter_mut().find(|t| t.name == name) {
        Some(tune) => tune.value = value,
        None => desc.tuning.push(TuneDesc {
            name: name.to_owned(),
            value,
        }),
    }
    true
}

pub(crate) fn assembly_tune(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    value: f32,
) -> bool {
    let Some(own) = assembly(world, entity).filter(|_| value.is_finite()) else {
        return false;
    };
    let mut desc = own.desc.clone();
    if !tune_in(&mut desc, &own.built, name, value) {
        return false;
    }
    rebuild(world, from_abi_entity(entity), desc, false);
    true
}

pub(crate) fn assembly_tune_curve(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    points: &[AckeeVec2],
) -> bool {
    let points: Vec<[f32; 2]> = points.iter().map(|p| [p.x, p.y]).collect();
    let Some(own) = assembly(world, entity).filter(|_| is_curve(&points)) else {
        return false;
    };
    if !own.built.curve_bounds.contains_key(name) {
        return false;
    }
    let mut desc = own.desc.clone();
    desc.curves.retain(|c| c.name != name);
    desc.curves.push(TuneCurveDesc {
        name: name.to_owned(),
        points,
    });
    rebuild(world, from_abi_entity(entity), desc, false);
    true
}

pub(crate) fn assembly_untune(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
) -> bool {
    let Some(own) = assembly(world, entity) else {
        return false;
    };
    let mut desc = own.desc.clone();
    desc.tuning.retain(|t| !name.is_empty() && t.name != name);
    desc.curves.retain(|t| !name.is_empty() && t.name != name);
    if desc == own.desc {
        return false;
    }
    rebuild(world, from_abi_entity(entity), desc, false);
    true
}

pub(crate) fn assembly_validate(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    limits: &str,
    out: TextOut<'_>,
) -> i32 {
    let rules = match limits.is_empty() {
        true => Some(LimitsDesc::default()),
        false => read::<LimitsDesc>(world, limits),
    };
    let Some(rules) = rules else {
        out.put(&format!("the limits `{limits}` cannot be read"));
        return -1;
    };
    let Some(own) = assembly(world, entity) else {
        out.put("nothing is built there");
        return -1;
    };
    let problems = ackee_assembly::problems(&own.desc, &own.parts, &own.built, &rules);
    out.put(&problems.join("\n"));
    i32::try_from(problems.len()).unwrap_or(i32::MAX)
}

pub(crate) fn assembly_sample(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    what: &str,
    input: AckeeAssemblyInput,
    out: SliceOut<'_, AckeeVec2>,
) -> u32 {
    let asked = [input.from, input.to, input.throttle, input.heat, input.air];
    let Some(own) = assembly(world, entity).filter(|_| asked.iter().all(|v| v.is_finite())) else {
        return 0;
    };
    let vehicle = world
        .get::<Vehicle>(from_abi_entity(entity))
        .map(|v| &v.desc);
    let asked = Input {
        from: input.from,
        to: input.to,
        throttle: input.throttle,
        heat: input.heat,
        air: input.air,
        gear: input.gear,
    };
    let count = out.len().min(ACKEE_ASSEMBLY_SAMPLES as usize);
    let points = ackee_assembly::sample(&own.built, vehicle, what, &asked, count);
    out.fill(points.into_iter().map(|[x, y]| AckeeVec2 { x, y })) as u32
}

/// An assembly as a file has it.
pub(crate) fn written<T: serde::Serialize>(desc: &T) -> String {
    let config = ron::ser::PrettyConfig::new().struct_names(false);
    ron::ser::to_string_pretty(desc, config).unwrap_or_default()
}

pub(crate) fn assembly_export(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    what: u32,
    out: TextOut<'_>,
) -> usize {
    let Some(own) = assembly(world, entity) else {
        return 0;
    };
    let mut desc = own.desc.clone();
    match what {
        ACKEE_ASSEMBLY_WHOLE => {}
        ACKEE_ASSEMBLY_TUNING => desc.parts.clear(),
        _ => return 0,
    }
    out.put(&written(&desc))
}

pub(crate) fn assembly_import(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    text: &str,
) -> bool {
    let at = from_abi_entity(entity);
    let desc = match AssemblyDesc::parse(text, std::path::Path::new("an import")) {
        Ok(desc) if world.is_alive(at) && desc.file.is_empty() => desc,
        Ok(_) => return false,
        Err(error) => {
            ackee_core::log::warn!(%error, "an assembly is not taken");
            return false;
        }
    };
    let desc = match (desc.parts.is_empty(), assembly(world, entity)) {
        (false, _) => desc,
        // Tuning alone is for what is on it.
        (true, Some(own)) => AssemblyDesc {
            parts: own.desc.parts.clone(),
            ..desc
        },
        (true, None) => return false,
    };
    rebuild(world, at, desc, false);
    true
}

pub(crate) fn assembly_load(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    file: &str,
) -> bool {
    let at = from_abi_entity(entity);
    if !world.is_alive(at) {
        return false;
    }
    let Some(desc) = read::<AssemblyDesc>(world, file).filter(|desc| !desc.parts.is_empty()) else {
        return false;
    };
    let desc = AssemblyDesc {
        file: String::new(),
        ..desc
    };
    rebuild(world, at, desc, false);
    true
}

pub(crate) fn assembly_hash(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> u64 {
    assembly(world, entity).map_or(0, |own| ackee_assembly::hash(&own.desc, &own.parts))
}

/// Where a part of an assembly is, and the prefab it is drawn with.
pub fn models_of(assembly: &Assembly) -> Vec<(String, String, Vec3, ackee_core::math::Quat)> {
    (assembly.built.places.iter())
        .filter_map(|(path, place)| {
            let on = &assembly.desc.parts[place.part?];
            let prefab = &assembly.parts.get(&on.part)?.prefab;
            (!prefab.is_empty()).then(|| {
                (
                    path.clone(),
                    prefab.clone(),
                    place.spot.at,
                    place.spot.rotation,
                )
            })
        })
        .collect()
}

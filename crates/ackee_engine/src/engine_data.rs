//! Engine components as query data (ABI 1.57, ADR 0157).
//!
//! A module system's query hands out columns of components in place, so a component it names
//! needs a C layout that stays the same from one engine version to the next. Most engine
//! components are ordinary Rust structs whose layout may change (and some hold handles, options
//! or state another crate owns), so each one gameplay may query has a *data* component beside
//! it: a `#[repr(C)]` copy of the fields that make sense at runtime, frozen once published.
//!
//! Two rules keep a data component and its source in step:
//!
//! - **pull** copies the source into the data component, inserting it where it is missing and
//!   removing it where the source has gone;
//! - **apply** writes the fields a system changed since the copy back into the source. The other
//!   fields are left alone: a behaviour that dimmed the light or pushed the body meanwhile
//!   keeps its change.
//!
//! Lights and cameras are pulled at the start of the frame (pre-update) and applied at the end
//! (post-update). A body's velocity lives in the physics, so it is applied just before the
//! physics step and pulled just after it: a write made in the update reaches the next step.
//!
//! Each pull and apply is a rule (`engine data.*`), so a game can switch one off.

use ackee_ecs::{Component, Entity, World};
use ackee_physics::{Physics, RigidBody};
use ackee_render::{Camera, DirectionalLight, PointLight, SpotLight};
use ackee_script_api::*;
use ackee_script_host::{
    AssemblyData, DeformableData, DriverAgentData, DrivetrainData, DrivingLineData,
    EngineField as F, EngineModelData, EngineTerm, GateData, RoadData, RoadJunctionData,
    RoadNetworkData, SETUP, ScheduledRouteData, TrafficDriverData, TunnelData, VehicleAidsData,
    VehicleDamageData, VehicleSetupData, WaterBodyData,
};
use std::mem::offset_of;

use crate::schedule::{Schedule, Stage, system};

/// Rule labels.
pub mod labels {
    /// Pre-update, first: lights and cameras into their data components.
    pub const PULL: &str = "engine data.pull";
    /// Post-update: data components back into lights and cameras.
    pub const APPLY: &str = "engine data.apply";
    /// Fixed update, before the physics step: velocities into the bodies.
    pub const VELOCITY_IN: &str = "engine data.velocity in";
    /// Fixed update, after the physics step: the bodies' velocities out.
    pub const VELOCITY_OUT: &str = "engine data.velocity out";
}

/// A rigid body's velocity: the query term `"Velocity"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Velocity {
    /// Metres per second.
    pub linear: [f32; 3],
    /// Radians per second about each world axis.
    pub angular: [f32; 3],
}

/// A point light's runtime values: the query term `"PointLight"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PointLightData {
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub temperature: f32,
    pub radius: f32,
    pub shadows: u32,
}

/// A spot light's runtime values: the query term `"SpotLight"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpotLightData {
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub inner_angle: f32,
    pub outer_angle: f32,
    pub temperature: f32,
    pub radius: f32,
    pub volumetric: f32,
    pub shadows: u32,
}

/// A directional light's runtime values: the query term `"DirectionalLight"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DirectionalLightData {
    pub color: [f32; 3],
    pub intensity: f32,
    pub ambient: [f32; 3],
    pub temperature: f32,
    pub angular_diameter: f32,
    pub shadows: u32,
}

/// A camera's runtime values: the query term `"Camera"`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraData {
    pub fov_y_radians: f32,
    pub near: f32,
    pub far: f32,
    pub active: u32,
}

impl Component for Velocity {}
impl Component for PointLightData {}
impl Component for SpotLightData {}
impl Component for DirectionalLightData {}
impl Component for CameraData {}

const _: () = {
    assert!(size_of::<Velocity>() == size_of::<AckeeVelocityData>());
    assert!(offset_of!(Velocity, angular) == offset_of!(AckeeVelocityData, angular));
    assert!(size_of::<PointLightData>() == size_of::<AckeePointLightData>());
    assert!(offset_of!(PointLightData, shadows) == offset_of!(AckeePointLightData, shadows));
    assert!(size_of::<SpotLightData>() == size_of::<AckeeSpotLightData>());
    assert!(offset_of!(SpotLightData, shadows) == offset_of!(AckeeSpotLightData, shadows));
    assert!(size_of::<DirectionalLightData>() == size_of::<AckeeDirectionalLightData>());
    assert!(
        offset_of!(DirectionalLightData, shadows) == offset_of!(AckeeDirectionalLightData, shadows)
    );
    assert!(size_of::<CameraData>() == size_of::<AckeeCameraData>());
    assert!(offset_of!(CameraData, active) == offset_of!(AckeeCameraData, active));
};

/// What was last copied out of the engine into a data component. Where the component differs
/// from it, a system wrote; where only the source does, the engine or a behaviour did, and that
/// write stands.
#[derive(Debug, Clone, Copy)]
struct Copied<T>(T);

impl<T: Send + Sync + 'static> Component for Copied<T> {}

/// `take_changes(&mut self, wrote, was)`: takes each field that differs between the two.
macro_rules! take_changes {
    ($($field:ident),+) => {
        fn take_changes(&mut self, wrote: &Self, was: &Self) {
            $(if wrote.$field != was.$field {
                self.$field = wrote.$field;
            })+
        }
    };
}

/// A data component kept beside an engine component.
trait Mirror: Component + Copy + PartialEq {
    type Source: Component;
    fn take_changes(&mut self, wrote: &Self, was: &Self);
    fn read(source: &Self::Source) -> Self;
    fn write(&self, source: &mut Self::Source);
}

fn flag(on: bool) -> u32 {
    u32::from(on)
}

impl Mirror for PointLightData {
    take_changes!(color, intensity, range, temperature, radius, shadows);
    type Source = PointLight;
    fn read(l: &PointLight) -> Self {
        Self {
            color: l.color,
            intensity: l.intensity,
            range: l.range,
            temperature: l.temperature,
            radius: l.radius,
            shadows: flag(l.shadows),
        }
    }
    fn write(&self, l: &mut PointLight) {
        l.color = self.color;
        l.intensity = self.intensity.max(0.0);
        l.range = self.range.max(0.0);
        l.temperature = self.temperature;
        l.radius = self.radius.max(0.0);
        l.shadows = self.shadows != 0;
    }
}

impl Mirror for SpotLightData {
    take_changes!(
        color,
        intensity,
        range,
        inner_angle,
        outer_angle,
        temperature,
        radius,
        volumetric,
        shadows
    );
    type Source = SpotLight;
    fn read(l: &SpotLight) -> Self {
        Self {
            color: l.color,
            intensity: l.intensity,
            range: l.range,
            inner_angle: l.inner_angle,
            outer_angle: l.outer_angle,
            temperature: l.temperature,
            radius: l.radius,
            volumetric: l.volumetric,
            shadows: flag(l.shadows),
        }
    }
    fn write(&self, l: &mut SpotLight) {
        l.color = self.color;
        l.intensity = self.intensity.max(0.0);
        l.range = self.range.max(0.0);
        l.inner_angle = self.inner_angle.max(0.0);
        l.outer_angle = self.outer_angle.max(l.inner_angle);
        l.temperature = self.temperature;
        l.radius = self.radius.max(0.0);
        l.volumetric = self.volumetric.max(0.0);
        l.shadows = self.shadows != 0;
    }
}

impl Mirror for DirectionalLightData {
    take_changes!(
        color,
        intensity,
        ambient,
        temperature,
        angular_diameter,
        shadows
    );
    type Source = DirectionalLight;
    fn read(l: &DirectionalLight) -> Self {
        Self {
            color: l.color,
            intensity: l.intensity,
            ambient: l.ambient,
            temperature: l.temperature,
            angular_diameter: l.angular_diameter,
            shadows: flag(l.shadows),
        }
    }
    fn write(&self, l: &mut DirectionalLight) {
        l.color = self.color;
        l.intensity = self.intensity.max(0.0);
        l.ambient = self.ambient;
        l.temperature = self.temperature;
        l.angular_diameter = self.angular_diameter.max(0.0);
        l.shadows = self.shadows != 0;
    }
}

impl Mirror for CameraData {
    take_changes!(fov_y_radians, near, far, active);
    type Source = Camera;
    fn read(c: &Camera) -> Self {
        Self {
            fov_y_radians: c.fov_y_radians,
            near: c.near,
            far: c.far,
            active: flag(c.active),
        }
    }
    fn write(&self, c: &mut Camera) {
        c.fov_y_radians = self.fov_y_radians.clamp(0.01, 3.1);
        c.near = self.near.max(1e-4);
        c.far = self.far.max(c.near + 1e-3);
        c.active = self.active != 0;
    }
}

/// A value is finite in every lane.
fn finite<const N: usize>(v: [f32; N]) -> bool {
    v.iter().all(|x| x.is_finite())
}

/// Sets a data component and what it was copied from, touching neither where it is the same.
fn publish<T: Component + Copy + PartialEq>(world: &mut World, entity: Entity, value: T) {
    match world.get::<T>(entity) {
        Some(old) if *old == value => {}
        Some(_) => {
            if let Some(slot) = world.get_mut::<T>(entity) {
                *slot = value;
            }
        }
        None => {
            let _ = world.insert(entity, value);
        }
    }
    match world.get_mut::<Copied<T>>(entity) {
        Some(copied) => copied.0 = value,
        None => {
            let _ = world.insert(entity, Copied(value));
        }
    }
}

/// Removes a data component whose source has gone.
fn retract<T: Component>(world: &mut World, entity: Entity) {
    world.remove::<T>(entity);
    world.remove::<Copied<T>>(entity);
}

fn pull<M: Mirror>(world: &mut World) {
    // A write made after the last apply is not lost: it lands now.
    apply::<M>(world);
    let fresh: Vec<(Entity, M)> = world
        .query::<(Entity, &M::Source)>()
        .map(|(e, s)| (e, M::read(s)))
        .collect();
    for (entity, value) in fresh {
        publish(world, entity, value);
    }
    let with: Vec<Entity> = world.query::<(Entity, &M)>().map(|(e, _)| e).collect();
    let gone: Vec<Entity> = with
        .into_iter()
        .filter(|e| !world_has::<M::Source>(world, *e))
        .collect();
    for entity in gone {
        retract::<M>(world, entity);
    }
}

fn world_has<T: Component>(world: &World, entity: Entity) -> bool {
    world.get::<T>(entity).is_some()
}

/// Writes what systems changed in the data components into their sources, field by field.
fn apply<M: Mirror>(world: &mut World) {
    let changed: Vec<(Entity, M, M)> = world
        .query::<(Entity, &M, &Copied<M>)>()
        .filter(|(_, m, was)| **m != was.0)
        .map(|(e, m, was)| (e, *m, was.0))
        .collect();
    for (entity, wrote, was) in changed {
        if let Some(source) = world.get_mut::<M::Source>(entity) {
            let mut value = M::read(source);
            value.take_changes(&wrote, &was);
            value.write(source);
        }
        if let Some(copied) = world.get_mut::<Copied<M>>(entity) {
            copied.0 = wrote;
        }
    }
}

/// Before the physics step: velocities a system changed go into the bodies. A body pushed some
/// other way since (an impulse, `set_linear_velocity`) keeps its push.
pub(crate) fn velocity_in(world: &mut World) {
    let changed: Vec<(Entity, Velocity, Velocity)> = world
        .query::<(Entity, &Velocity, &Copied<Velocity>)>()
        .filter(|(_, v, was)| **v != was.0)
        .map(|(e, v, was)| (e, *v, was.0))
        .collect();
    let Some(physics) = world.resource_mut::<Physics>() else {
        return;
    };
    for (entity, v, was) in &changed {
        if v.linear != was.linear && finite(v.linear) {
            physics.set_linear_velocity(*entity, v.linear.into());
        }
        if v.angular != was.angular && finite(v.angular) {
            physics.set_angular_velocity(*entity, v.angular.into());
        }
    }
    for (entity, v, _) in changed {
        if let Some(copied) = world.get_mut::<Copied<Velocity>>(entity) {
            copied.0 = v;
        }
    }
}

/// After the physics step: every body's velocity comes out.
pub(crate) fn velocity_out(world: &mut World) {
    // A write made since the step's `velocity in` is not lost: the next step has it.
    velocity_in(world);
    let bodies: Vec<Entity> = world
        .query::<(Entity, &RigidBody)>()
        .map(|(e, _)| e)
        .collect();
    let fresh: Vec<(Entity, Velocity)> = match world.resource::<Physics>() {
        Some(physics) => bodies
            .into_iter()
            .filter_map(|e| {
                let linear = physics.linear_velocity(e)?;
                let angular = physics.angular_velocity(e).unwrap_or_default();
                Some((
                    e,
                    Velocity {
                        linear: linear.into(),
                        angular: angular.into(),
                    },
                ))
            })
            .collect(),
        None => Vec::new(),
    };
    for (entity, value) in fresh {
        publish(world, entity, value);
    }
    let with: Vec<Entity> = world
        .query::<(Entity, &Velocity)>()
        .map(|(e, _)| e)
        .collect();
    let gone: Vec<Entity> = with
        .into_iter()
        .filter(|e| !world_has::<RigidBody>(world, *e))
        .collect();
    for entity in gone {
        retract::<Velocity>(world, entity);
    }
}

/// Adds the pull and apply rules for lights and cameras. The velocities' two sit beside the
/// physics step in `add_game_systems`: registered any earlier, `velocity out` would draw the
/// step ahead of the module systems that go before it by default.
pub fn add_systems(schedule: &mut Schedule) {
    schedule.add_system(
        Stage::PreUpdate,
        system(|world: &mut World| {
            pull::<PointLightData>(world);
            pull::<SpotLightData>(world);
            pull::<DirectionalLightData>(world);
            pull::<CameraData>(world);
        })
        .label(labels::PULL),
    );
    schedule.add_system(
        Stage::PostUpdate,
        system(|world: &mut World| {
            apply::<PointLightData>(world);
            apply::<SpotLightData>(world);
            apply::<DirectionalLightData>(world);
            apply::<CameraData>(world);
        })
        .label(labels::APPLY),
    );
}

/// A vehicle's setup, as `AckeeVehicleSetupData` lays it out: the numbers of [`SETUP`] in order.
const SETUP_FIELDS: [F; SETUP.len()] = {
    const NAMES: [&str; SETUP.len()] = [
        "front_pressure",
        "rear_pressure",
        "front_camber",
        "rear_camber",
        "front_toe",
        "rear_toe",
        "front_spring",
        "rear_spring",
        "front_bump",
        "rear_bump",
        "front_rebound",
        "rear_rebound",
        "front_bar",
        "rear_bar",
        "front_ride_height",
        "rear_ride_height",
        "front_preload",
        "rear_preload",
        "final_drive",
        "gear1",
        "gear2",
        "gear3",
        "gear4",
        "gear5",
        "gear6",
        "gear7",
        "gear8",
        "brake_torque",
        "brake_bias",
        "steer_ratio",
        "wing1",
        "wing2",
    ];
    let mut fields = [F::new("", ACKEE_PROPERTY_F32, 0); SETUP.len()];
    let mut i = 0;
    while i < SETUP.len() {
        fields[i] = F::new(NAMES[i], ACKEE_PROPERTY_F32, i * size_of::<f32>());
        i += 1;
    }
    fields
};

macro_rules! term {
    ($name:literal, $ty:ty, $fields:expr) => {
        EngineTerm {
            name: $name,
            writable: true,
            insertable: false,
            size: size_of::<$ty>(),
            register: |world| world.register_component::<$ty>(),
            lookup: |world| world.component_id::<$ty>(),
            fields: {
                const FIELDS: &[F] = $fields;
                FIELDS
            },
        }
    };
}

/// The query terms this module adds, with their schemas.
pub fn engine_terms() -> [EngineTerm; 23] {
    const V3: u32 = ACKEE_PROPERTY_VEC3;
    const F32: u32 = ACKEE_PROPERTY_F32;
    const U32: u32 = ACKEE_PROPERTY_U32;
    const I32: u32 = ACKEE_PROPERTY_I32;
    [
        term!(
            "Velocity",
            Velocity,
            &[
                F::new("linear", V3, offset_of!(Velocity, linear)),
                F::new("angular", V3, offset_of!(Velocity, angular)),
            ]
        ),
        term!(
            "PointLight",
            PointLightData,
            &[
                F::new("color", V3, offset_of!(PointLightData, color)),
                F::new("intensity", F32, offset_of!(PointLightData, intensity)),
                F::new("range", F32, offset_of!(PointLightData, range)),
                F::new("temperature", F32, offset_of!(PointLightData, temperature)),
                F::new("radius", F32, offset_of!(PointLightData, radius)),
                F::new("shadows", U32, offset_of!(PointLightData, shadows)),
            ]
        ),
        term!(
            "SpotLight",
            SpotLightData,
            &[
                F::new("color", V3, offset_of!(SpotLightData, color)),
                F::new("intensity", F32, offset_of!(SpotLightData, intensity)),
                F::new("range", F32, offset_of!(SpotLightData, range)),
                F::new("inner_angle", F32, offset_of!(SpotLightData, inner_angle)),
                F::new("outer_angle", F32, offset_of!(SpotLightData, outer_angle)),
                F::new("temperature", F32, offset_of!(SpotLightData, temperature)),
                F::new("radius", F32, offset_of!(SpotLightData, radius)),
                F::new("volumetric", F32, offset_of!(SpotLightData, volumetric)),
                F::new("shadows", U32, offset_of!(SpotLightData, shadows)),
            ]
        ),
        term!(
            "DirectionalLight",
            DirectionalLightData,
            &[
                F::new("color", V3, offset_of!(DirectionalLightData, color)),
                F::new(
                    "intensity",
                    F32,
                    offset_of!(DirectionalLightData, intensity)
                ),
                F::new("ambient", V3, offset_of!(DirectionalLightData, ambient)),
                F::new(
                    "temperature",
                    F32,
                    offset_of!(DirectionalLightData, temperature)
                ),
                F::new(
                    "angular_diameter",
                    F32,
                    offset_of!(DirectionalLightData, angular_diameter)
                ),
                F::new("shadows", U32, offset_of!(DirectionalLightData, shadows)),
            ]
        ),
        term!(
            "Camera",
            CameraData,
            &[
                F::new("fov_y_radians", F32, offset_of!(CameraData, fov_y_radians)),
                F::new("near", F32, offset_of!(CameraData, near)),
                F::new("far", F32, offset_of!(CameraData, far)),
                F::new("active", U32, offset_of!(CameraData, active)),
            ]
        ),
        // Made and kept by the script host's roads (ABI 1.62, ADR 0162).
        term!(
            "Road",
            RoadData,
            &[
                F::new("length", F32, offset_of!(RoadData, length)),
                F::new("width", F32, offset_of!(RoadData, width)),
                F::new("raised", F32, offset_of!(RoadData, raised)),
                F::new("grade", F32, offset_of!(RoadData, grade)),
            ]
        ),
        term!(
            "RoadJunction",
            RoadJunctionData,
            &[
                F::new("reach", F32, offset_of!(RoadJunctionData, reach)),
                F::new("roads", U32, offset_of!(RoadJunctionData, roads)),
            ]
        ),
        // Counted by the rule `gates` (ABI 1.64, ADR 0165).
        term!(
            "RoadNetwork",
            RoadNetworkData,
            &[
                F::new("reach", F32, offset_of!(RoadNetworkData, reach)),
                F::new("length", F32, offset_of!(RoadNetworkData, length)),
                F::new("roads", U32, offset_of!(RoadNetworkData, roads)),
                F::new("junctions", U32, offset_of!(RoadNetworkData, junctions)),
                F::new("lanes", U32, offset_of!(RoadNetworkData, lanes)),
                F::new("built", U32, offset_of!(RoadNetworkData, built)),
            ]
        ),
        term!(
            "Gate",
            GateData,
            &[
                F::new("half_extents", V3, offset_of!(GateData, half_extents)),
                F::new("group", U32, offset_of!(GateData, group)),
                F::new("order", U32, offset_of!(GateData, order)),
                F::new("flags", U32, offset_of!(GateData, flags)),
                F::new("layers", U32, offset_of!(GateData, layers)),
                F::new("passes", U32, offset_of!(GateData, passes)),
                F::new("last", ACKEE_PROPERTY_ENTITY, offset_of!(GateData, last)),
            ]
        ),
        // Kept by the vehicles' rules and by `deform` (ABI 1.66, ADR 0167).
        term!(
            "Drivetrain",
            DrivetrainData,
            &[
                F::new("gearbox", U32, offset_of!(DrivetrainData, gearbox)),
                F::new("gear", I32, offset_of!(DrivetrainData, gear)),
                F::new("next_gear", I32, offset_of!(DrivetrainData, next_gear)),
                F::new("shifting", F32, offset_of!(DrivetrainData, shifting)),
                F::new("rpm", F32, offset_of!(DrivetrainData, rpm)),
                F::new("throttle", F32, offset_of!(DrivetrainData, throttle)),
                F::new("clutch", F32, offset_of!(DrivetrainData, clutch)),
                F::new("torque", F32, offset_of!(DrivetrainData, torque)),
            ]
        ),
        EngineTerm {
            writable: false,
            ..term!(
                "Assembly",
                AssemblyData,
                &[
                    F::new("mass", F32, offset_of!(AssemblyData, mass)),
                    F::new("centre", V3, offset_of!(AssemblyData, centre)),
                    F::new("parts", U32, offset_of!(AssemblyData, parts)),
                    F::new("failed", U32, offset_of!(AssemblyData, failed)),
                    F::new("wear", F32, offset_of!(AssemblyData, wear)),
                ]
            )
        },
        term!(
            "EngineModel",
            EngineModelData,
            &[
                F::new("rpm", F32, offset_of!(EngineModelData, rpm)),
                F::new("throttle", F32, offset_of!(EngineModelData, throttle)),
                F::new("heat", F32, offset_of!(EngineModelData, heat)),
                F::new("torque", F32, offset_of!(EngineModelData, torque)),
                F::new("power", F32, offset_of!(EngineModelData, power)),
                F::new("boost", F32, offset_of!(EngineModelData, boost)),
                F::new("mixture", F32, offset_of!(EngineModelData, mixture)),
                F::new("knock", F32, offset_of!(EngineModelData, knock)),
                F::new("fuel", F32, offset_of!(EngineModelData, fuel)),
            ]
        ),
        term!("VehicleSetup", VehicleSetupData, &SETUP_FIELDS),
        term!(
            "VehicleAids",
            VehicleAidsData,
            &[
                F::new("traction", F32, offset_of!(VehicleAidsData, traction)),
                F::new("antilock", F32, offset_of!(VehicleAidsData, antilock)),
                F::new("stability", F32, offset_of!(VehicleAidsData, stability)),
                F::new(
                    "traction_slip",
                    F32,
                    offset_of!(VehicleAidsData, traction_slip)
                ),
                F::new("brake_slip", F32, offset_of!(VehicleAidsData, brake_slip)),
            ]
        ),
        term!(
            "VehicleDamage",
            VehicleDamageData,
            &[
                F::new("suspension", F32, offset_of!(VehicleDamageData, suspension)),
                F::new("aero", F32, offset_of!(VehicleDamageData, aero)),
                F::new("engine", F32, offset_of!(VehicleDamageData, engine)),
                F::new("gearbox", F32, offset_of!(VehicleDamageData, gearbox)),
            ]
        ),
        term!(
            "DriverAgent",
            DriverAgentData,
            &[
                F::new(
                    "line",
                    ACKEE_PROPERTY_ENTITY,
                    offset_of!(DriverAgentData, line)
                ),
                F::new("skill", F32, offset_of!(DriverAgentData, skill)),
                F::new("aggression", F32, offset_of!(DriverAgentData, aggression)),
                F::new("mistakes", F32, offset_of!(DriverAgentData, mistakes)),
                F::new("pace", F32, offset_of!(DriverAgentData, pace)),
                F::new("seed", U32, offset_of!(DriverAgentData, seed)),
                F::new("distance", F32, offset_of!(DriverAgentData, distance)),
                F::new("offset", F32, offset_of!(DriverAgentData, offset)),
                F::new("rounds", U32, offset_of!(DriverAgentData, rounds)),
            ]
        ),
        EngineTerm {
            writable: false,
            ..term!(
                "DrivingLine",
                DrivingLineData,
                &[
                    F::new("length", F32, offset_of!(DrivingLineData, length)),
                    F::new("seconds", F32, offset_of!(DrivingLineData, seconds)),
                    F::new("slowest", F32, offset_of!(DrivingLineData, slowest)),
                    F::new("places", U32, offset_of!(DrivingLineData, places)),
                    F::new("closed", U32, offset_of!(DrivingLineData, closed)),
                ]
            )
        },
        term!(
            "DeformableMesh",
            DeformableData,
            &[
                F::new("harmless", F32, offset_of!(DeformableData, harmless)),
                F::new("give", F32, offset_of!(DeformableData, give)),
                F::new("radius", F32, offset_of!(DeformableData, radius)),
                F::new("deepest", F32, offset_of!(DeformableData, deepest)),
                F::new("damage", F32, offset_of!(DeformableData, damage)),
                F::new("dents", U32, offset_of!(DeformableData, dents)),
                F::new("parts_off", U32, offset_of!(DeformableData, parts_off)),
            ]
        ),
        // Kept by the rule `traffic` (ABI 1.63, ADR 0164).
        term!(
            "TrafficDriver",
            TrafficDriverData,
            &[
                F::new("lane", U32, offset_of!(TrafficDriverData, lane)),
                F::new("distance", F32, offset_of!(TrafficDriverData, distance)),
                F::new("speed", F32, offset_of!(TrafficDriverData, speed)),
                F::new("side", F32, offset_of!(TrafficDriverData, side)),
                F::new("goal_lane", U32, offset_of!(TrafficDriverData, goal_lane)),
                F::new(
                    "goal_distance",
                    F32,
                    offset_of!(TrafficDriverData, goal_distance)
                ),
                F::new("state", U32, offset_of!(TrafficDriverData, state)),
                F::new("kinds", U32, offset_of!(TrafficDriverData, kinds)),
                F::new("length", F32, offset_of!(TrafficDriverData, length)),
                F::new("pace", F32, offset_of!(TrafficDriverData, pace)),
                F::new(
                    "acceleration",
                    F32,
                    offset_of!(TrafficDriverData, acceleration)
                ),
                F::new("braking", F32, offset_of!(TrafficDriverData, braking)),
                F::new("headway", F32, offset_of!(TrafficDriverData, headway)),
                F::new("gap", F32, offset_of!(TrafficDriverData, gap)),
            ]
        ),
        term!(
            "ScheduledRoute",
            ScheduledRouteData,
            &[
                F::new("timetable", U32, offset_of!(ScheduledRouteData, timetable)),
                F::new("stop", U32, offset_of!(ScheduledRouteData, stop)),
            ]
        ),
        // Made and kept by the script host's tunnels (ABI 1.60, ADR 0160).
        term!(
            "Tunnel",
            TunnelData,
            &[
                F::new("radius", F32, offset_of!(TunnelData, radius)),
                F::new("height", F32, offset_of!(TunnelData, height)),
                F::new("length", F32, offset_of!(TunnelData, length)),
                F::new("openings", U32, offset_of!(TunnelData, openings)),
            ]
        ),
        // Kept by the rules `water.fill` and `water.contact` (ABI 1.61, ADR 0161).
        term!(
            "WaterBody",
            WaterBodyData,
            &[
                F::new("level", F32, offset_of!(WaterBodyData, level)),
                F::new("target", F32, offset_of!(WaterBodyData, target)),
                F::new("rate", F32, offset_of!(WaterBodyData, rate)),
                F::new("area", F32, offset_of!(WaterBodyData, area)),
                F::new("color", V3, offset_of!(WaterBodyData, color)),
                F::new("clarity", F32, offset_of!(WaterBodyData, clarity)),
            ]
        ),
        EngineTerm {
            writable: false,
            ..term!(
                "InWater",
                crate::water::InWater,
                &[
                    F::new(
                        "body",
                        ACKEE_PROPERTY_ENTITY,
                        offset_of!(crate::water::InWater, body)
                    ),
                    F::new("depth", F32, offset_of!(crate::water::InWater, depth)),
                    F::new(
                        "submerged",
                        F32,
                        offset_of!(crate::water::InWater, submerged)
                    ),
                ]
            )
        },
    ]
}

/// Gives the host the query terms.
pub fn install(host: &mut ackee_script_host::ScriptHost) {
    for term in engine_terms() {
        host.add_engine_term(term);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_is_pulled_written_and_applied() {
        let mut world = World::new();
        let lamp = world.spawn_bundle((PointLight::default(),));
        pull::<PointLightData>(&mut world);
        let data = *world.get::<PointLightData>(lamp).expect("pulled");
        assert_eq!(data.intensity, PointLight::default().intensity);
        world.get_mut::<PointLightData>(lamp).unwrap().intensity = 5.0;
        world.get_mut::<PointLightData>(lamp).unwrap().range = -3.0;
        apply::<PointLightData>(&mut world);
        let light = world.get::<PointLight>(lamp).unwrap();
        assert_eq!(light.intensity, 5.0);
        assert_eq!(light.range, 0.0, "checked before it reaches the light");
        world.remove::<PointLight>(lamp);
        pull::<PointLightData>(&mut world);
        assert!(
            world.get::<PointLightData>(lamp).is_none(),
            "gone with its light"
        );
    }

    /// What a behaviour does to a light in the update stays, beside what a system wrote.
    #[test]
    fn a_light_changed_in_the_frame_keeps_the_change() {
        let mut world = World::new();
        let lamp = world.spawn_bundle((PointLight::default(),));
        pull::<PointLightData>(&mut world);
        world.get_mut::<PointLight>(lamp).unwrap().intensity = 7.0;
        apply::<PointLightData>(&mut world);
        assert_eq!(world.get::<PointLight>(lamp).unwrap().intensity, 7.0);

        pull::<PointLightData>(&mut world);
        world.get_mut::<PointLight>(lamp).unwrap().intensity = 9.0;
        world.get_mut::<PointLightData>(lamp).unwrap().range = 3.0;
        apply::<PointLightData>(&mut world);
        let light = world.get::<PointLight>(lamp).unwrap();
        assert_eq!((light.intensity, light.range), (9.0, 3.0));
    }

    /// A system's write after the apply is not lost: it lands a frame later.
    #[test]
    fn a_late_write_to_a_light_lands_next_frame() {
        let mut world = World::new();
        let lamp = world.spawn_bundle((PointLight::default(),));
        pull::<PointLightData>(&mut world);
        apply::<PointLightData>(&mut world);
        world.get_mut::<PointLightData>(lamp).unwrap().intensity = 5.0;
        pull::<PointLightData>(&mut world);
        assert_eq!(world.get::<PointLight>(lamp).unwrap().intensity, 5.0);
    }

    fn step(world: &mut World) {
        velocity_in(world);
        world.resource_scope::<Physics, _>(|world, physics| {
            physics.step(world, std::time::Duration::from_secs_f64(1.0 / 60.0))
        });
        velocity_out(world);
    }

    /// An impulse from a behaviour between two steps moves the body, whatever its `Velocity`
    /// said, and a system's write to the one does not undo the other.
    #[test]
    fn a_body_pushed_between_steps_keeps_the_push() {
        let mut world = World::new();
        let mut physics = Physics::default();
        physics.set_gravity(ackee_core::math::Vec3::ZERO);
        world.insert_resource(physics);
        let ball = world.spawn_bundle((
            ackee_scene::Transform::default(),
            RigidBody(ackee_scene::format::RigidBodyDesc {
                angular_damping: 0.0,
                ..Default::default()
            }),
            ackee_physics::Collider(ackee_scene::format::ColliderDesc {
                shape: ackee_scene::format::ShapeDesc::Ball { radius: 0.5 },
                ..Default::default()
            }),
        ));
        step(&mut world);
        step(&mut world);
        let push = ackee_core::math::Vec3::new(3.0, 0.0, 0.0);
        let physics = world.resource_mut::<Physics>().unwrap();
        assert!(physics.set_linear_velocity(ball, push));
        world.get_mut::<Velocity>(ball).unwrap().angular = [0.0, 1.0, 0.0];
        step(&mut world);
        let v = *world.get::<Velocity>(ball).unwrap();
        assert!((v.linear[0] - 3.0).abs() < 1e-3, "{v:?}");
        assert!((v.angular[1] - 1.0).abs() < 1e-3, "{v:?}");
    }

    #[test]
    fn every_term_has_a_schema_inside_its_size() {
        for term in engine_terms() {
            assert!(!term.fields.is_empty(), "{}", term.name);
            for field in term.fields {
                assert!(
                    (field.offset as usize) < term.size,
                    "{}.{}",
                    term.name,
                    field.name
                );
            }
        }
    }
}

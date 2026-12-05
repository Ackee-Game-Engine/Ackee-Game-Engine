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
//! - **apply** writes a data component back into its source where they differ, so a system's
//!   write reaches the engine.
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
use ackee_script_host::{EngineField as F, EngineTerm};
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

/// A data component kept beside an engine component.
trait Mirror: Component + Copy + PartialEq {
    type Source: Component;
    fn read(source: &Self::Source) -> Self;
    fn write(&self, source: &mut Self::Source);
}

fn flag(on: bool) -> u32 {
    u32::from(on)
}

impl Mirror for PointLightData {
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

fn pull<M: Mirror>(world: &mut World) {
    let fresh: Vec<(Entity, M)> = world
        .query::<(Entity, &M::Source)>()
        .map(|(e, s)| (e, M::read(s)))
        .collect();
    for (entity, value) in fresh {
        match world.get::<M>(entity) {
            Some(old) if *old == value => {}
            Some(_) => {
                if let Some(slot) = world.get_mut::<M>(entity) {
                    *slot = value;
                }
            }
            None => {
                let _ = world.insert(entity, value);
            }
        }
    }
    let with: Vec<Entity> = world.query::<(Entity, &M)>().map(|(e, _)| e).collect();
    let gone: Vec<Entity> = with
        .into_iter()
        .filter(|e| !world_has::<M::Source>(world, *e))
        .collect();
    for entity in gone {
        world.remove::<M>(entity);
    }
}

fn world_has<T: Component>(world: &World, entity: Entity) -> bool {
    world.get::<T>(entity).is_some()
}

fn apply<M: Mirror>(world: &mut World) {
    let changed: Vec<(Entity, M)> = world
        .query::<(Entity, &M, &M::Source)>()
        .filter(|(_, m, s)| M::read(s) != **m)
        .map(|(e, m, _)| (e, *m))
        .collect();
    for (entity, value) in changed {
        if let Some(source) = world.get_mut::<M::Source>(entity) {
            value.write(source);
        }
    }
}

/// Before the physics step: velocities a system changed go into the bodies.
fn velocity_in(world: &mut World) {
    let wanted: Vec<(Entity, Velocity)> = world
        .query::<(Entity, &Velocity)>()
        .map(|(e, v)| (e, *v))
        .collect();
    let Some(physics) = world.resource_mut::<Physics>() else {
        return;
    };
    for (entity, v) in wanted {
        if !finite(v.linear) || !finite(v.angular) {
            continue;
        }
        let linear = ackee_core::math::Vec3::from(v.linear);
        let angular = ackee_core::math::Vec3::from(v.angular);
        if physics.linear_velocity(entity) != Some(linear) {
            physics.set_linear_velocity(entity, linear);
        }
        if physics.angular_velocity(entity) != Some(angular) {
            physics.set_angular_velocity(entity, angular);
        }
    }
}

/// After the physics step: every body's velocity comes out.
fn velocity_out(world: &mut World) {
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
        match world.get_mut::<Velocity>(entity) {
            Some(slot) if *slot == value => {}
            Some(slot) => *slot = value,
            None => {
                let _ = world.insert(entity, value);
            }
        }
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
        world.remove::<Velocity>(entity);
    }
}

/// Adds the pull and apply rules.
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
    schedule.add_system(
        Stage::FixedUpdate,
        system(velocity_in)
            .label(labels::VELOCITY_IN)
            .before(crate::game::labels::PHYSICS),
    );
    schedule.add_system(
        Stage::FixedUpdate,
        system(velocity_out)
            .label(labels::VELOCITY_OUT)
            .after(crate::game::labels::PHYSICS),
    );
}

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
pub fn engine_terms() -> [EngineTerm; 5] {
    const V3: u32 = ACKEE_PROPERTY_VEC3;
    const F32: u32 = ACKEE_PROPERTY_F32;
    const U32: u32 = ACKEE_PROPERTY_U32;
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

//! The engine behind the ABI 1.47 calls (Phase 66) for its own components: which engine
//! components gameplay can name in a requirement or an observer, reached through
//! `ackee_script_host`'s [`ReactivityApi`] as the sequence calls are through `ActionApi`.
//!
//! The names are the reflected engine components' ([`crate::engine_components`]). Every one
//! can be observed; the ones with defaults a scene would give them can also be required, and
//! are then added with those defaults. The rest (a body, a collider, a terrain, an animator)
//! need what only a scene or a call can say, so a requirement refuses them.

use std::sync::Arc;

use ackee_ecs::{Component, ComponentId, Entity, RequireFn, World};
use ackee_net::Replicated;
use ackee_physics::{CharacterController, Collider, RigidBody};
use ackee_render::animation::Animator;
use ackee_render::{
    Appearance, Camera, Camera2d, DirectionalLight, MaterialParameter, ParticleEmitter, PointLight,
    Portal, SpotLight, Sprite, Visibility,
};
use ackee_scene::{Name, Transform};
use ackee_script_host::{ReactivityApi, ScriptHost};
use ackee_terrain::{StreamingSource, Terrain};

/// The engine's components, as the ABI's requirements and observers name them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineReactivity;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.reactivity_api().is_none() {
        host.set_reactivity_api(Some(Box::new(EngineReactivity)));
    }
}

/// One engine component gameplay can name.
struct Known {
    register: fn(&mut World) -> ComponentId,
    /// Adds it with its defaults; `None` when it has none worth adding.
    insert: Option<fn(&mut World, Entity)>,
}

fn register<T: Component>(world: &mut World) -> ComponentId {
    world.register_component::<T>()
}

fn insert_default<T: Component + Default>(world: &mut World, entity: Entity) {
    let _ = world.insert(entity, T::default());
}

/// A component with defaults: observed and required.
fn defaulted<T: Component + Default>() -> Known {
    Known {
        register: register::<T>,
        insert: Some(insert_default::<T>),
    }
}

/// A component without: observed only.
fn observed<T: Component>() -> Known {
    Known {
        register: register::<T>,
        insert: None,
    }
}

fn known(name: &str) -> Option<Known> {
    Some(match name {
        "Transform" => defaulted::<Transform>(),
        "Name" => observed::<Name>(),
        "Camera" => defaulted::<Camera>(),
        "Camera2d" => defaulted::<Camera2d>(),
        "DirectionalLight" => defaulted::<DirectionalLight>(),
        "PointLight" => defaulted::<PointLight>(),
        "SpotLight" => defaulted::<SpotLight>(),
        "Sprite" => defaulted::<Sprite>(),
        "MaterialParameter" => defaulted::<MaterialParameter>(),
        "ParticleEmitter" => observed::<ParticleEmitter>(),
        "Animator" => observed::<Animator>(),
        "Replicated" => defaulted::<Replicated>(),
        "RigidBody" => observed::<RigidBody>(),
        "Collider" => observed::<Collider>(),
        "CharacterController" => observed::<CharacterController>(),
        "Terrain" => observed::<Terrain>(),
        "StreamingSource" => defaulted::<StreamingSource>(),
        "Visibility" => defaulted::<Visibility>(),
        "Appearance" => defaulted::<Appearance>(),
        "Heat" => defaulted::<ackee_render::Heat>(),
        "Portal" => defaulted::<Portal>(),
        _ => return None,
    })
}

impl ReactivityApi for EngineReactivity {
    fn component(&self, world: &mut World, name: &str) -> Option<ComponentId> {
        known(name).map(|known| (known.register)(world))
    }

    fn inserter(&self, name: &str) -> Option<RequireFn> {
        let insert: RequireFn = Arc::new(known(name)?.insert?);
        Some(insert)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_required_light_arrives_with_its_defaults() {
        let mut world = World::new();
        let bridge = EngineReactivity;
        let transform = bridge.component(&mut world, "Transform").unwrap();
        let light = bridge.component(&mut world, "PointLight").unwrap();
        world.require(transform, light, bridge.inserter("PointLight").unwrap());
        let entity = world.spawn();
        world.insert(entity, Transform::default()).unwrap();
        assert_eq!(
            world.get::<PointLight>(entity),
            Some(&PointLight::default())
        );
    }

    #[test]
    fn components_without_defaults_are_observed_only() {
        let mut world = World::new();
        let bridge = EngineReactivity;
        assert!(bridge.component(&mut world, "RigidBody").is_some());
        assert!(bridge.inserter("RigidBody").is_none());
        assert!(bridge.component(&mut world, "Nothing").is_none());
        assert!(bridge.inserter("Nothing").is_none());
    }
}

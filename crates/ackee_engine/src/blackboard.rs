//! Blackboards (Phase 45b): an agent's memory, typed keys that behaviour trees, perception and
//! every gameplay language read and write.
//!
//! A scene's `blackboard` section gives an entity a [`Blackboard`] with its keys at their
//! defaults. A key has one type for its life: a write of another type is refused, so a tree
//! reading `target` as an entity never finds a number there. Reads and writes go straight to
//! the component, with no queue, so a key one script writes is what the next one to run reads
//! the same tick, whatever the language either is written in.
//!
//! Keys flagged `replicated` are sent from the server to clients by
//! [`BlackboardSource`](crate::replication), as graph variables are: each type's keys as one
//! array in name order, which both ends work out from the same scene, so names never cross
//! the wire.

use std::collections::BTreeMap;

use ackee_ecs::{Component, Entity, World};
pub use ackee_scene::ai::{BlackboardDesc, BlackboardKeyType, BlackboardValue};

/// One key: its value and whether it is replicated.
#[derive(Debug, Clone, PartialEq)]
pub struct BlackboardKey {
    pub value: BlackboardValue,
    pub replicated: bool,
}

/// An agent's keys, by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Blackboard {
    keys: BTreeMap<String, BlackboardKey>,
    /// Bumped by every write that changed a value, for whoever watches for changes.
    version: u64,
}

impl Component for Blackboard {}

impl Blackboard {
    /// The keys a scene section declares, at their defaults.
    pub fn from_desc(desc: &BlackboardDesc) -> Self {
        let values = ackee_scene::ai::initial_values(desc);
        let keys = values
            .into_iter()
            .map(|(name, value)| {
                let replicated = desc
                    .keys
                    .iter()
                    .find(|k| k.name == name)
                    .is_some_and(|k| k.replicated);
                (name, BlackboardKey { value, replicated })
            })
            .collect();
        Self { keys, version: 0 }
    }

    /// Adds a key, or retypes one, at the type's zero. For tests and tools; a scene's keys
    /// come from its section.
    pub fn declare(&mut self, name: &str, type_: BlackboardKeyType, replicated: bool) {
        self.keys.insert(
            name.to_owned(),
            BlackboardKey {
                value: BlackboardValue::zero(type_),
                replicated,
            },
        );
    }

    pub fn get(&self, name: &str) -> Option<&BlackboardValue> {
        self.keys.get(name).map(|k| &k.value)
    }

    /// Writes a key. Refused (false) for a key the blackboard does not have or a value of
    /// another type.
    pub fn set(&mut self, name: &str, value: BlackboardValue) -> bool {
        let Some(key) = self.keys.get_mut(name) else {
            return false;
        };
        if key.value.type_() != value.type_() {
            return false;
        }
        if key.value != value {
            key.value = value;
            self.version += 1;
        }
        true
    }

    /// Puts a key back to its type's zero. Whether the blackboard has it.
    pub fn clear(&mut self, name: &str) -> bool {
        match self.keys.get(name) {
            Some(key) => self.set(name, BlackboardValue::zero(key.value.type_())),
            None => false,
        }
    }

    /// Whether a key holds something other than its type's zero.
    pub fn is_set(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|v| *v != BlackboardValue::zero(v.type_()))
    }

    /// Every key, in name order.
    pub fn keys(&self) -> impl Iterator<Item = (&str, &BlackboardKey)> {
        self.keys.iter().map(|(name, key)| (name.as_str(), key))
    }

    /// How many writes have changed a value.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The replicated keys of one type, in name order.
    pub fn replicated(&self, type_: BlackboardKeyType) -> Vec<(&str, &BlackboardValue)> {
        self.keys
            .iter()
            .filter(|(_, k)| k.replicated && k.value.type_() == type_)
            .map(|(name, k)| (name.as_str(), &k.value))
            .collect()
    }
}

/// An entity's key; `None` without a blackboard or the key.
pub fn blackboard_get(world: &World, entity: Entity, key: &str) -> Option<BlackboardValue> {
    world.get::<Blackboard>(entity)?.get(key).cloned()
}

/// Writes an entity's key. Whether it could: the entity has a blackboard with that key, of
/// the value's type.
pub fn blackboard_set(
    world: &mut World,
    entity: Entity,
    key: &str,
    value: BlackboardValue,
) -> bool {
    world
        .get_mut::<Blackboard>(entity)
        .is_some_and(|b| b.set(key, value))
}

/// Puts an entity's key back to its type's zero.
pub fn blackboard_clear(world: &mut World, entity: Entity, key: &str) -> bool {
    world
        .get_mut::<Blackboard>(entity)
        .is_some_and(|b| b.clear(key))
}

/// Whether an entity's key holds something other than its type's zero.
pub fn blackboard_is_set(world: &World, entity: Entity, key: &str) -> bool {
    world
        .get::<Blackboard>(entity)
        .is_some_and(|b| b.is_set(key))
}

/// A key's value as a reflected value of `ty`, for an engine function's argument: a vector
/// key fills a `vec3`, an entity key an entity, a number either number type. `None` when the
/// two do not fit.
pub fn to_property(
    value: &BlackboardValue,
    ty: &ackee_reflect::TypeDesc,
) -> Option<ackee_reflect::PropertyValue> {
    use ackee_reflect::{PropertyValue as P, TypeDesc as T};
    Some(match (value, ty) {
        (BlackboardValue::Bool(v), T::Bool) => P::Bool(*v),
        (BlackboardValue::Int(v), T::I32) => P::I32(*v),
        (BlackboardValue::Int(v), T::F32) => P::F32(*v as f32),
        (BlackboardValue::Float(v), T::F32) => P::F32(*v),
        (BlackboardValue::Float(v), T::I32) => P::I32(*v as i32),
        (BlackboardValue::Vector(v), T::Vec3) => P::Vec3(*v),
        (BlackboardValue::Entity(v), T::Entity) => P::Entity(*v),
        (BlackboardValue::Name(v), T::String) => P::String(v.clone()),
        (BlackboardValue::Name(v), T::Asset) => P::Asset(v.clone()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_keep_their_type() {
        let mut board = Blackboard::default();
        board.declare("target", BlackboardKeyType::Entity, false);
        board.declare("alert", BlackboardKeyType::Bool, true);
        assert!(!board.is_set("target"));
        assert!(board.set("target", BlackboardValue::Entity(7)));
        assert!(board.is_set("target"));
        assert!(
            !board.set("target", BlackboardValue::Float(1.0)),
            "another type"
        );
        assert!(
            !board.set("missing", BlackboardValue::Bool(true)),
            "no such key"
        );
        assert_eq!(board.version(), 1);
        assert!(board.clear("target"));
        assert!(!board.is_set("target"));
        assert_eq!(
            board.replicated(BlackboardKeyType::Bool),
            vec![("alert", &BlackboardValue::Bool(false))]
        );
    }
}

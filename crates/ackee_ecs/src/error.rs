use std::fmt;

use crate::{ComponentId, Entity};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EcsError {
    /// The entity was never spawned or has been despawned.
    NoSuchEntity(Entity),
    /// No component type is registered under this id.
    UnknownComponent(ComponentId),
    /// Another component type is already registered under this name.
    ComponentNameTaken(String),
    /// A foreign component was re-registered with a different size or alignment.
    ComponentLayoutMismatch(String),
    /// A foreign component's size is not a multiple of its alignment, so rows after the first
    /// would be misaligned.
    ComponentLayoutUnpadded(String),
    /// The same component was given twice to one spawn or insert.
    DuplicateComponent(ComponentId),
    /// A dynamic resource was replaced by a value of a different layout.
    ResourceLayoutMismatch(String),
    /// No dynamic resource has this id, or it holds no value.
    NoSuchResource(u32),
}

impl fmt::Display for EcsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchEntity(e) => write!(f, "entity {e:?} does not exist"),
            Self::UnknownComponent(id) => {
                write!(f, "component id {} is not registered", id.index())
            }
            Self::ComponentNameTaken(name) => {
                write!(f, "component name `{name}` is already registered")
            }
            Self::ComponentLayoutMismatch(name) => {
                write!(
                    f,
                    "component `{name}` was re-registered with a different memory layout"
                )
            }
            Self::ComponentLayoutUnpadded(name) => {
                write!(
                    f,
                    "component `{name}` has a size that is not a multiple of its alignment"
                )
            }
            Self::DuplicateComponent(id) => {
                write!(f, "component id {} was given twice", id.index())
            }
            Self::ResourceLayoutMismatch(name) => {
                write!(
                    f,
                    "resource `{name}` was replaced by a value with a different memory layout"
                )
            }
            Self::NoSuchResource(id) => write!(f, "resource id {id} holds no value"),
        }
    }
}

impl std::error::Error for EcsError {}

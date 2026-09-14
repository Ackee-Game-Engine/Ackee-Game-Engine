//! Engine components that gameplay code, tools and (later) visual scripts and replication
//! can read and write by name, like gameplay components.
//!
//! [`EngineComponents`] is a world resource listing each reflected engine component: its
//! name, its [`TypeDesc`] and functions that read it from, and write it to, an entity. The
//! scene crate registers `Transform` and `Name`; the engine adds rendering and physics
//! components.

use ackee_ecs::{Entity, World};
use ackee_reflect::{PropertyValue, Reflect, TypeDesc, WriteError};

use crate::{Name, Transform};

/// Reads the component of an entity as a struct value, if it has one.
pub type GetFn = fn(&World, Entity) -> Option<PropertyValue>;
/// Writes (some of) the fields in a struct value into the component of an entity.
pub type SetFn = fn(&mut World, Entity, &PropertyValue) -> Result<(), String>;

/// One reflected engine component.
#[derive(Debug, Clone)]
pub struct EngineComponent {
    /// The name gameplay code uses (`"Transform"`, `"Camera"`).
    pub name: &'static str,
    /// A struct type describing the fields.
    pub ty: TypeDesc,
    pub get: GetFn,
    /// `None` for components whose fields are read-only at runtime.
    pub set: Option<SetFn>,
}

impl EngineComponent {
    /// The description of one field.
    pub fn field(&self, name: &str) -> Option<&ackee_reflect::FieldDesc> {
        match &self.ty {
            TypeDesc::Struct(desc) => desc.fields.iter().find(|f| f.name == name),
            _ => None,
        }
    }
}

/// The reflected engine components. Store it as a world resource.
#[derive(Debug, Clone, Default)]
pub struct EngineComponents {
    components: Vec<EngineComponent>,
}

impl EngineComponents {
    /// A registry with the scene crate's components: `Transform` and `Name`.
    pub fn with_scene_components() -> Self {
        let mut registry = Self::default();
        registry.register(EngineComponent {
            name: "Transform",
            ty: TransformFields::type_desc(),
            get: |world, entity| {
                world
                    .get::<Transform>(entity)
                    .map(|t| TransformFields::from(*t).to_value())
            },
            set: Some(|world, entity, value| {
                let transform = world
                    .get_mut::<Transform>(entity)
                    .ok_or("the entity has no Transform")?;
                let mut fields = TransformFields::from(*transform);
                fields.apply(value).map_err(|e| e.to_string())?;
                *transform = fields.into();
                Ok(())
            }),
        });
        registry.register(EngineComponent {
            name: "Name",
            ty: NameFields::type_desc(),
            get: |world, entity| {
                world
                    .get::<Name>(entity)
                    .map(|n| NameFields { name: n.0.clone() }.to_value())
            },
            set: Some(|world, entity, value| {
                let name = world
                    .get_mut::<Name>(entity)
                    .ok_or("the entity has no Name")?;
                let mut fields = NameFields {
                    name: name.0.clone(),
                };
                fields.apply(value).map_err(|e| e.to_string())?;
                name.0 = fields.name;
                Ok(())
            }),
        });
        registry
    }

    /// Adds a component, replacing one with the same name.
    pub fn register(&mut self, component: EngineComponent) {
        self.components.retain(|c| c.name != component.name);
        self.components.push(component);
    }

    pub fn get(&self, name: &str) -> Option<&EngineComponent> {
        self.components.iter().find(|c| c.name == name)
    }

    pub fn iter(&self) -> impl Iterator<Item = &EngineComponent> {
        self.components.iter()
    }

    /// Reads one field of an engine component on an entity.
    pub fn get_field(
        &self,
        world: &World,
        entity: Entity,
        component: &str,
        field: &str,
    ) -> Option<PropertyValue> {
        let PropertyValue::Struct(fields) = (self.get(component)?.get)(world, entity)? else {
            return None;
        };
        fields.into_iter().find(|(n, _)| n == field).map(|(_, v)| v)
    }

    /// Writes one field of an engine component on an entity.
    pub fn set_field(
        &self,
        world: &mut World,
        entity: Entity,
        component: &str,
        field: &str,
        value: PropertyValue,
    ) -> Result<(), String> {
        let entry = self
            .get(component)
            .ok_or_else(|| format!("no engine component `{component}`"))?;
        let set = entry
            .set
            .ok_or_else(|| format!("`{component}` can't be changed at runtime"))?;
        if entry.field(field).is_none() {
            return Err(format!("`{component}` has no field `{field}`"));
        }
        set(
            world,
            entity,
            &PropertyValue::Struct(vec![(field.to_owned(), value)]),
        )
    }
}

/// The reflected form of [`Transform`]: glam types as reflected vectors.
#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct TransformFields {
    translation: [f32; 3],
    rotation: QuatField,
    scale: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct QuatField([f32; 4]);

impl Default for QuatField {
    fn default() -> Self {
        Self([0.0, 0.0, 0.0, 1.0])
    }
}

impl Reflect for QuatField {
    fn type_desc() -> TypeDesc {
        TypeDesc::Quat
    }

    fn to_value(&self) -> PropertyValue {
        PropertyValue::Quat(self.0)
    }

    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
        match value {
            PropertyValue::Quat(q) => {
                self.0 = *q;
                Ok(())
            }
            _ => Err(WriteError::TypeMismatch {
                expected: "quat".into(),
                got: value.kind().name().into(),
            }),
        }
    }
}

impl From<Transform> for TransformFields {
    fn from(t: Transform) -> Self {
        Self {
            translation: t.translation.to_array(),
            rotation: QuatField(t.rotation.to_array()),
            scale: t.scale.to_array(),
        }
    }
}

impl From<TransformFields> for Transform {
    fn from(f: TransformFields) -> Self {
        Self {
            translation: f.translation.into(),
            rotation: ackee_core::math::Quat::from_array(f.rotation.0).normalize(),
            scale: f.scale.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Reflect)]
struct NameFields {
    name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms_and_names_are_reachable_by_name() {
        let registry = EngineComponents::with_scene_components();
        let mut world = World::new();
        let entity = world.spawn_bundle((Transform::from_xyz(1.0, 2.0, 3.0), Name("Box".into())));
        assert_eq!(
            registry.get_field(&world, entity, "Transform", "translation"),
            Some(PropertyValue::Vec3([1.0, 2.0, 3.0]))
        );
        registry
            .set_field(
                &mut world,
                entity,
                "Transform",
                "translation",
                PropertyValue::Vec3([0.0, 5.0, 0.0]),
            )
            .unwrap();
        assert_eq!(world.get::<Transform>(entity).unwrap().translation.y, 5.0);
        registry
            .set_field(
                &mut world,
                entity,
                "Name",
                "name",
                PropertyValue::String("Crate".into()),
            )
            .unwrap();
        assert_eq!(world.get::<Name>(entity).unwrap().0, "Crate");
        assert!(
            registry
                .set_field(
                    &mut world,
                    entity,
                    "Transform",
                    "translation",
                    PropertyValue::F32(1.0)
                )
                .is_err()
        );
        assert!(
            registry
                .set_field(
                    &mut world,
                    entity,
                    "Transform",
                    "nope",
                    PropertyValue::F32(1.0)
                )
                .is_err()
        );
        let bare = world.spawn();
        assert_eq!(
            registry.get_field(&world, bare, "Transform", "translation"),
            None
        );
        assert!(registry.get("Camera").is_none());
    }
}

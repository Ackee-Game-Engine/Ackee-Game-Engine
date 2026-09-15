//! The replication registry: which components and fields go over the wire, in an order
//! both sides agree on, and how their values are encoded.
//!
//! A registry is built on each machine from the same inputs (the engine's encoders and the
//! gameplay fields flagged `replicated`), with components and fields sorted by name, so an
//! index means the same thing everywhere. Its [`schema_hash`](ReplicationRegistry::schema_hash)
//! covers names, types and quantization; the join handshake compares it, so a client that
//! replicates different fields never gets past the door.
//!
//! Values are [`PropertyValue`]s from reflection v2, encoded with `ackee_reflect::binary`
//! and each field's quantization. Entity references travel as [`NetId`]s.

use std::collections::HashMap;
use std::fmt;

use ackee_ecs::{Entity, World};
use ackee_reflect::binary::{self, BitReader, BitWriter, DecodeError};
use ackee_reflect::{FieldDesc, PropertyValue};

use crate::ids::{NetEntityMap, NetId};

/// Reads and writes one replicated component's fields on entities.
pub trait ReplicationSource: fmt::Debug + Send + Sync {
    /// Whether `entity` has the component.
    fn has(&self, world: &World, entity: Entity) -> bool;

    /// Every field's value, in the registry's field order, or `None` when the entity lacks
    /// the component.
    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>>;

    /// Sets one field (by the registry's field order).
    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String>;
}

/// A component the registry replicates.
#[derive(Debug)]
pub struct ReplicatedComponent {
    name: String,
    fields: Vec<FieldDesc>,
    source: Box<dyn ReplicationSource>,
}

impl ReplicatedComponent {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The fields, sorted by name.
    pub fn fields(&self) -> &[FieldDesc] {
        &self.fields
    }

    pub fn field_index(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name == name)
    }

    /// The component function to call when the field's replicated value changes.
    pub fn notify(&self, field: usize) -> Option<&str> {
        self.fields.get(field)?.meta.notify.as_deref()
    }
}

/// The components and fields a build replicates.
#[derive(Debug, Default)]
pub struct ReplicationRegistry {
    components: Vec<ReplicatedComponent>,
    by_name: HashMap<String, usize>,
    schema_hash: u64,
}

impl ReplicationRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a component (replacing one with the same name). Fields are sorted by name and
    /// components too, so register everything before using indices.
    pub fn register(
        &mut self,
        name: impl Into<String>,
        mut fields: Vec<FieldDesc>,
        source: impl ReplicationSource + 'static,
    ) {
        let name = name.into();
        fields.sort_by(|a, b| a.name.cmp(&b.name));
        self.components.retain(|c| c.name != name);
        self.components.push(ReplicatedComponent {
            name,
            fields,
            source: Box::new(source),
        });
        self.components.sort_by(|a, b| a.name.cmp(&b.name));
        self.by_name = self
            .components
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.clone(), i))
            .collect();
        self.schema_hash = self.compute_hash();
    }

    /// A fingerprint of every component and field name, type and quantization. Two builds
    /// with the same hash agree on every index and encoding.
    pub fn schema_hash(&self) -> u64 {
        self.schema_hash
    }

    fn compute_hash(&self) -> u64 {
        // FNV-1a, like `ackee_reflect::binary::schema_hash`.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        };
        feed(&(self.components.len() as u64).to_le_bytes());
        for component in &self.components {
            feed(&(component.name.len() as u64).to_le_bytes());
            feed(component.name.as_bytes());
            feed(&binary::schema_hash(&component.fields).to_le_bytes());
        }
        hash
    }

    pub fn len(&self) -> usize {
        self.components.len()
    }

    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    /// The components, sorted by name.
    pub fn components(&self) -> &[ReplicatedComponent] {
        &self.components
    }

    pub fn component(&self, index: usize) -> Option<&ReplicatedComponent> {
        self.components.get(index)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.by_name.get(name).copied()
    }

    /// Whether `entity` has component `component`.
    pub fn has(&self, world: &World, entity: Entity, component: usize) -> bool {
        self.components
            .get(component)
            .is_some_and(|c| c.source.has(world, entity))
    }

    /// The indices of the registered components `entity` has.
    pub fn components_on(&self, world: &World, entity: Entity) -> Vec<usize> {
        (0..self.components.len())
            .filter(|&i| self.has(world, entity, i))
            .collect()
    }

    /// Every field value of component `component` on `entity`, in field order.
    pub fn read(
        &self,
        world: &World,
        entity: Entity,
        component: usize,
    ) -> Option<Vec<PropertyValue>> {
        let component = self.components.get(component)?;
        let values = component.source.read(world, entity)?;
        (values.len() == component.fields.len()).then_some(values)
    }

    /// Sets one field of component `component` on `entity`.
    pub fn write(
        &self,
        world: &mut World,
        entity: Entity,
        component: usize,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let entry = self
            .components
            .get(component)
            .ok_or_else(|| format!("no replicated component {component}"))?;
        let desc = entry
            .fields
            .get(field)
            .ok_or_else(|| format!("`{}` has no field {field}", entry.name))?;
        if !value.matches(&desc.ty) {
            return Err(format!(
                "`{}.{}` is a {}, not a {}",
                entry.name,
                desc.name,
                desc.ty.display_name(),
                value.kind().name()
            ));
        }
        entry.source.write(world, entity, field, value)
    }

    /// Writes one field's value, quantized as the field asks, with entity references as
    /// network ids (0 for an entity without one).
    pub fn encode_field(
        &self,
        world: &World,
        writer: &mut BitWriter,
        component: usize,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let entry = self
            .components
            .get(component)
            .ok_or_else(|| format!("no replicated component {component}"))?;
        let desc = entry
            .fields
            .get(field)
            .ok_or_else(|| format!("`{}` has no field {field}", entry.name))?;
        let mapped = map_entities(value, &|bits| entity_to_net(world, bits));
        binary::write_value(writer, &desc.ty, &mapped, desc.meta.quantization.as_ref())
            .map_err(|e| format!("`{}.{}`: {e}", entry.name, desc.name))
    }

    /// Reads a field's value written by [`encode_field`](Self::encode_field), with network
    /// ids turned back into entities (0 for one this machine does not have).
    pub fn decode_field(
        &self,
        world: &World,
        reader: &mut BitReader<'_>,
        component: usize,
        field: usize,
    ) -> Result<PropertyValue, DecodeError> {
        let entry = self
            .components
            .get(component)
            .ok_or(DecodeError::Invalid("unknown replicated component"))?;
        let desc = entry
            .fields
            .get(field)
            .ok_or(DecodeError::Invalid("unknown replicated field"))?;
        let value = binary::read_value(reader, &desc.ty, desc.meta.quantization.as_ref())?;
        Ok(map_entities(&value, &|id| net_to_entity(world, id)))
    }
}

/// A value with every entity reference (at any depth) passed through `f`.
pub fn map_entities(value: &PropertyValue, f: &dyn Fn(u64) -> u64) -> PropertyValue {
    match value {
        PropertyValue::Entity(bits) => PropertyValue::Entity(f(*bits)),
        PropertyValue::Array(items) => {
            PropertyValue::Array(items.iter().map(|v| map_entities(v, f)).collect())
        }
        PropertyValue::Struct(fields) => PropertyValue::Struct(
            fields
                .iter()
                .map(|(name, v)| (name.clone(), map_entities(v, f)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// An entity's network id as wire bits: 0 for no entity or one without an id.
pub(crate) fn entity_to_net(world: &World, bits: u64) -> u64 {
    if bits == 0 {
        return 0;
    }
    world
        .get::<NetId>(Entity::from_bits(bits))
        .map_or(0, |id| u64::from(id.0))
}

/// The entity with a network id, as entity bits: 0 when this machine does not have it.
pub(crate) fn net_to_entity(world: &World, id: u64) -> u64 {
    let Ok(id) = u32::try_from(id) else {
        return 0;
    };
    if id == 0 {
        return 0;
    }
    world
        .resource::<NetEntityMap>()
        .and_then(|map| map.entity(world, NetId(id)))
        .map_or(0, Entity::to_bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_ecs::Component;
    use ackee_reflect::{FieldFlags, FieldMeta, Quantization, TypeDesc};
    use ackee_scene::SceneId;

    #[derive(Debug, Clone, PartialEq)]
    struct Score {
        points: i32,
        target: u64,
        heat: f32,
    }
    impl Component for Score {}

    #[derive(Debug)]
    struct ScoreSource;

    fn field(name: &str, ty: TypeDesc, quantization: Option<Quantization>) -> FieldDesc {
        FieldDesc {
            name: name.into(),
            ty,
            offset: 0,
            meta: FieldMeta {
                flags: FieldFlags::REPLICATED,
                quantization,
                ..FieldMeta::default()
            },
        }
    }

    /// Declared as target, points, heat; the registry sorts them: heat, points, target.
    fn score_fields() -> Vec<FieldDesc> {
        vec![
            field("target", TypeDesc::Entity, None),
            field("points", TypeDesc::I32, None),
            field(
                "heat",
                TypeDesc::F32,
                Some(Quantization {
                    min: 0.0,
                    max: 10.0,
                    bits: 8,
                }),
            ),
        ]
    }

    impl ReplicationSource for ScoreSource {
        fn has(&self, world: &World, entity: Entity) -> bool {
            world.has::<Score>(entity)
        }
        fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
            let score = world.get::<Score>(entity)?;
            Some(vec![
                PropertyValue::F32(score.heat),
                PropertyValue::I32(score.points),
                PropertyValue::Entity(score.target),
            ])
        }
        fn write(
            &self,
            world: &mut World,
            entity: Entity,
            field: usize,
            value: &PropertyValue,
        ) -> Result<(), String> {
            let score = world.get_mut::<Score>(entity).ok_or("no score")?;
            match (field, value) {
                (0, PropertyValue::F32(v)) => score.heat = *v,
                (1, PropertyValue::I32(v)) => score.points = *v,
                (2, PropertyValue::Entity(v)) => score.target = *v,
                _ => return Err("bad field".into()),
            }
            Ok(())
        }
    }

    #[derive(Debug)]
    struct Nothing;
    impl ReplicationSource for Nothing {
        fn has(&self, _: &World, _: Entity) -> bool {
            false
        }
        fn read(&self, _: &World, _: Entity) -> Option<Vec<PropertyValue>> {
            None
        }
        fn write(
            &self,
            _: &mut World,
            _: Entity,
            _: usize,
            _: &PropertyValue,
        ) -> Result<(), String> {
            Err("nothing to write".into())
        }
    }

    fn registry() -> ReplicationRegistry {
        let mut registry = ReplicationRegistry::new();
        registry.register("game.Score", score_fields(), ScoreSource);
        registry.register(
            "Transform",
            vec![field("translation", TypeDesc::Vec3, None)],
            Nothing,
        );
        registry
    }

    #[test]
    fn components_and_fields_are_sorted_by_name() {
        let registry = registry();
        let names: Vec<&str> = registry.components().iter().map(|c| c.name()).collect();
        assert_eq!(names, ["Transform", "game.Score"]);
        assert_eq!(registry.index_of("game.Score"), Some(1));
        assert_eq!(registry.index_of("Nope"), None);
        let score = registry.component(1).unwrap();
        let fields: Vec<&str> = score.fields().iter().map(|f| f.name.as_str()).collect();
        assert_eq!(fields, ["heat", "points", "target"]);
        assert_eq!(score.field_index("target"), Some(2));
        assert_eq!(score.notify(0), None);
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn the_schema_hash_follows_names_types_and_quantization() {
        let base = registry().schema_hash();
        assert_eq!(
            registry().schema_hash(),
            base,
            "the same inputs hash the same"
        );

        let mut renamed = ReplicationRegistry::new();
        renamed.register("game.Scores", score_fields(), ScoreSource);
        renamed.register(
            "Transform",
            vec![field("translation", TypeDesc::Vec3, None)],
            Nothing,
        );
        assert_ne!(renamed.schema_hash(), base);

        let mut retyped = registry();
        let mut fields = score_fields();
        fields[1].ty = TypeDesc::I64;
        retyped.register("game.Score", fields, ScoreSource);
        assert_ne!(retyped.schema_hash(), base);

        let mut requantized = registry();
        let mut fields = score_fields();
        fields[2].meta.quantization = Some(Quantization {
            min: 0.0,
            max: 10.0,
            bits: 16,
        });
        requantized.register("game.Score", fields, ScoreSource);
        assert_ne!(requantized.schema_hash(), base);

        let mut fewer = ReplicationRegistry::new();
        fewer.register("game.Score", score_fields(), ScoreSource);
        assert_ne!(fewer.schema_hash(), base);
        assert_ne!(ReplicationRegistry::new().schema_hash(), base);
    }

    #[test]
    fn values_round_trip_with_entities_as_net_ids() {
        let registry = registry();
        let mut world = World::new();
        let target = world.spawn();
        let _ = world.insert(target, SceneId(7));
        let scorer = world.spawn();
        let _ = world.insert(scorer, SceneId(8));
        crate::ids::assign_net_ids(&mut world);
        let _ = world.insert(
            scorer,
            Score {
                points: -42,
                target: target.to_bits(),
                heat: 3.3,
            },
        );
        let stranger = world.spawn();

        let score = registry.index_of("game.Score").unwrap();
        assert!(registry.has(&world, scorer, score));
        assert!(!registry.has(&world, target, score));
        assert_eq!(registry.components_on(&world, scorer), vec![score]);
        let values = registry.read(&world, scorer, score).unwrap();
        assert_eq!(values[1], PropertyValue::I32(-42));
        assert_eq!(registry.read(&world, target, score), None);

        let mut writer = BitWriter::new();
        for (i, value) in values.iter().enumerate() {
            registry
                .encode_field(&world, &mut writer, score, i, value)
                .unwrap();
        }
        // A reference to an entity without a net id becomes "none".
        registry
            .encode_field(
                &world,
                &mut writer,
                score,
                2,
                &PropertyValue::Entity(stranger.to_bits()),
            )
            .unwrap();
        let bytes = writer.finish();

        let mut reader = BitReader::new(&bytes);
        let heat = registry
            .decode_field(&world, &mut reader, score, 0)
            .unwrap();
        let PropertyValue::F32(heat) = heat else {
            panic!("{heat:?}");
        };
        assert!(
            (heat - 3.3).abs() <= 10.0 / 255.0,
            "quantized to 8 bits: {heat}"
        );
        assert_eq!(
            registry
                .decode_field(&world, &mut reader, score, 1)
                .unwrap(),
            PropertyValue::I32(-42)
        );
        assert_eq!(
            registry
                .decode_field(&world, &mut reader, score, 2)
                .unwrap(),
            PropertyValue::Entity(target.to_bits()),
            "the net id came back as the entity"
        );
        assert_eq!(
            registry
                .decode_field(&world, &mut reader, score, 2)
                .unwrap(),
            PropertyValue::Entity(0)
        );
        assert_eq!(
            registry.decode_field(&world, &mut reader, score, 1),
            Err(DecodeError::UnexpectedEnd)
        );
        assert!(registry.decode_field(&world, &mut reader, 9, 0).is_err());
        assert!(
            registry
                .encode_field(&world, &mut BitWriter::new(), score, 9, &values[0])
                .is_err()
        );

        // Writing goes through the source, with the type checked first.
        registry
            .write(&mut world, scorer, score, 1, &PropertyValue::I32(5))
            .unwrap();
        assert_eq!(world.get::<Score>(scorer).unwrap().points, 5);
        assert!(
            registry
                .write(&mut world, scorer, score, 1, &PropertyValue::Bool(true))
                .is_err()
        );
        assert!(
            registry
                .write(&mut world, scorer, 0, 0, &PropertyValue::Vec3([0.0; 3]))
                .is_err()
        );
    }

    #[test]
    fn nested_entity_references_are_mapped_too() {
        let value = PropertyValue::Struct(vec![
            ("a".into(), PropertyValue::Entity(3)),
            (
                "b".into(),
                PropertyValue::Array(vec![PropertyValue::Entity(4), PropertyValue::I32(1)]),
            ),
        ]);
        let mapped = map_entities(&value, &|bits| bits * 10);
        assert_eq!(
            mapped,
            PropertyValue::Struct(vec![
                ("a".into(), PropertyValue::Entity(30)),
                (
                    "b".into(),
                    PropertyValue::Array(vec![PropertyValue::Entity(40), PropertyValue::I32(1)])
                ),
            ])
        );
    }
}

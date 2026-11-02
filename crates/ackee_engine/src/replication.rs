//! What the engine replicates: encoders for its own components (transforms, velocities,
//! character controllers, animators and ragdolls), and the registry built from them plus
//! every gameplay component field flagged `replicated`.
//!
//! Each engine component is a [`ReplicationSource`] with a fixed set of fields and
//! quantization: positions to a millimetre within [`WORLD_EXTENT`] of the origin (and whole,
//! as `f32`, past it: they are the registry's world positions, Phase 55c), rotations
//! as smallest-three quaternions, velocities to a fraction of a millimetre per second. The
//! game plugin builds the registry at startup and keeps it as a world resource; the join
//! handshake compares its schema hash.

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_net::{ReplicationRegistry, ReplicationSource, Teleported};
use ackee_physics::{CharacterController, Physics, RigidBody};
use ackee_ragdoll::{NetworkPose, Ragdoll, RagdollMode, RagdollNetwork};
use ackee_reflect::{FieldDesc, FieldFlags, FieldMeta, PropertyValue, Quantization, TypeDesc};
use ackee_render::animation::Animator;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

use crate::animation_graph::{AnimationGraph, ParameterValue};
use crate::faces::{FacePlayer, SHAPE_COUNT};

/// Metres from the origin within which positions are replicated (to about a millimetre).
pub const WORLD_EXTENT: f32 = 4096.0;
/// Bits per position axis: 8192 m in 2²³ steps is 0.98 mm.
pub const POSITION_BITS: u32 = 23;
/// The fastest linear velocity replicated, in metres per second (16 bits: 7.8 mm/s steps).
pub const MAX_LINEAR_VELOCITY: f32 = 256.0;
/// The fastest angular velocity replicated, in radians per second (14 bits).
pub const MAX_ANGULAR_VELOCITY: f32 = 64.0;
/// The cross-fade a client uses when a replicated animator changes clip.
pub const CLIENT_CROSS_FADE: f32 = 0.1;

fn quantized(min: f32, max: f32, bits: u32) -> Option<Quantization> {
    Some(Quantization {
        min: f64::from(min),
        max: f64::from(max),
        bits,
    })
}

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

fn vec3(v: Vec3) -> PropertyValue {
    PropertyValue::Vec3(v.to_array())
}

fn as_vec3(value: &PropertyValue) -> Result<Vec3, String> {
    match value {
        PropertyValue::Vec3(v) => Ok(Vec3::from_array(*v)),
        other => Err(format!("expected a Vec3, got {}", other.kind().name())),
    }
}

fn as_f32(value: &PropertyValue) -> Result<f32, String> {
    match value {
        PropertyValue::F32(v) => Ok(*v),
        other => Err(format!("expected an f32, got {}", other.kind().name())),
    }
}

fn as_bool(value: &PropertyValue) -> Result<bool, String> {
    match value {
        PropertyValue::Bool(v) => Ok(*v),
        other => Err(format!("expected a bool, got {}", other.kind().name())),
    }
}

fn as_str(value: &PropertyValue) -> Result<&str, String> {
    match value {
        PropertyValue::String(s) => Ok(s),
        other => Err(format!("expected a string, got {}", other.kind().name())),
    }
}

/// The registry with the engine's own components only.
pub fn engine_registry() -> ReplicationRegistry {
    let mut registry = ReplicationRegistry::new();
    registry.register("Transform", TransformSource::fields(), TransformSource);
    registry.register("Velocity", VelocitySource::fields(), VelocitySource);
    registry.register(
        "CharacterController",
        ControllerSource::fields(),
        ControllerSource,
    );
    registry.register("Animator", AnimatorSource::fields(), AnimatorSource);
    registry.register("Ragdoll", RagdollSource::fields(), RagdollSource);
    registry.register(
        "AnimationGraph",
        AnimationGraphSource::fields(),
        AnimationGraphSource,
    );
    registry.register("Face", FaceSource::fields(), FaceSource);
    registry.register("Blackboard", BlackboardSource::fields(), BlackboardSource);
    registry.register("GameplayTags", TagsSource::fields(), TagsSource);
    registry.register(
        "GameplayAttributes",
        AttributesSource::fields(),
        AttributesSource,
    );
    registry.register(
        "GameplayAbilities",
        AbilitiesSource::fields(),
        AbilitiesSource,
    );
    registry.register(
        "MaterialParameters",
        MaterialParametersSource::fields(),
        MaterialParametersSource,
    );
    // World positions (Phase 55c): sent whole past `WORLD_EXTENT`, moved with a rebase.
    registry.mark_position("Transform", "translation");
    registry.mark_position("Ragdoll", "root");
    registry
}

/// The widest a replicated graph parameter can be, metres or whatever the parameter counts.
/// At twenty bits that is a step of two millimetres, which is finer than anything a blend
/// space or a speed reads differently.
pub const MAX_GRAPH_PARAMETER: f32 = 1024.0;
/// Bits per replicated graph parameter.
pub const GRAPH_PARAMETER_BITS: u32 = 20;
/// Bits per replicated face weight. Six is what [`ackee_anim::face::encode_weights`] packs
/// them at, so the whole face is thirty-nine bytes and a client is shown exactly what the
/// server is showing rather than a rounding of it.
pub const FACE_WEIGHT_BITS: u32 = 6;

/// An animation graph's parameters and which graph is playing.
///
/// Clients evaluate their own graphs; **no pose is ever sent**. What crosses the wire is the
/// handful of numbers the graph reads, which is a few bytes against the hundreds a skeleton
/// would cost, and it stays right through a lost packet because the client keeps evaluating.
///
/// Fields, in the registry's order: `bools`, `floats` (quantized over
/// ±[`MAX_GRAPH_PARAMETER`] at [`GRAPH_PARAMETER_BITS`]), `graph` (the file playing, so a
/// client that is told to swap graphs does) and `ints`. Each array is the graph's parameters
/// of that type **in name order**, which both ends work out from the same compiled graph, so
/// the names themselves are never sent. Parameters of other types (vectors, text) are not
/// replicated: they are configuration rather than the per-tick state a client needs.
#[derive(Debug)]
struct AnimationGraphSource;

impl AnimationGraphSource {
    fn fields() -> Vec<FieldDesc> {
        vec![
            field("bools", TypeDesc::Array(Box::new(TypeDesc::Bool)), None),
            field(
                "floats",
                TypeDesc::Array(Box::new(TypeDesc::F32)),
                quantized(
                    -MAX_GRAPH_PARAMETER,
                    MAX_GRAPH_PARAMETER,
                    GRAPH_PARAMETER_BITS,
                ),
            ),
            field("graph", TypeDesc::String, None),
            field("ints", TypeDesc::Array(Box::new(TypeDesc::I32)), None),
        ]
    }
}

impl ReplicationSource for AnimationGraphSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<AnimationGraph>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let graph = world.get::<AnimationGraph>(entity)?;
        let (mut bools, mut floats, mut ints) = (Vec::new(), Vec::new(), Vec::new());
        for (_, value) in graph.parameters() {
            match value {
                ParameterValue::Bool(v) => bools.push(PropertyValue::Bool(v)),
                ParameterValue::Float(v) => floats.push(PropertyValue::F32(v)),
                ParameterValue::Int(v) => ints.push(PropertyValue::I32(v)),
                _ => {}
            }
        }
        Some(vec![
            PropertyValue::Array(bools),
            PropertyValue::Array(floats),
            PropertyValue::String(graph.path.clone()),
            PropertyValue::Array(ints),
        ])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        // The graph is swapped first, because the arrays that follow are that graph's.
        if field == 2 {
            let path = as_str(value)?.to_owned();
            if !path.is_empty() {
                crate::animation_graph::play_graph(world, entity, &path);
            }
            return Ok(());
        }
        let PropertyValue::Array(items) = value else {
            return Err("expected an array".into());
        };
        let graph = world
            .get_mut::<AnimationGraph>(entity)
            .ok_or("no AnimationGraph")?;
        let names: Vec<(String, ParameterValue)> = graph
            .parameters()
            .into_iter()
            .filter(|(_, value)| match field {
                0 => matches!(value, ParameterValue::Bool(_)),
                1 => matches!(value, ParameterValue::Float(_)),
                3 => matches!(value, ParameterValue::Int(_)),
                _ => false,
            })
            .collect();
        if names.is_empty() && !items.is_empty() {
            return Err("AnimationGraph has four fields".into());
        }
        for ((name, _), item) in names.iter().zip(items) {
            let set = match (field, item) {
                (0, PropertyValue::Bool(v)) => ParameterValue::Bool(*v),
                (1, PropertyValue::F32(v)) => ParameterValue::Float(*v),
                (3, PropertyValue::I32(v)) => ParameterValue::Int(*v),
                _ => continue,
            };
            graph.set(name, &set);
        }
        Ok(())
    }
}

/// An agent's blackboard keys flagged `replicated` (Phase 45b).
///
/// Fields, in the registry's order: `bools`, `entities`, `floats`, `ints`, `names` and
/// `vectors`, each the replicated keys of that type **in name order**, which both ends work
/// out from the same scene section, so names never cross the wire. Entities are carried as
/// entity references, so each end sees its own entity for the same networked one. Floats and
/// vectors go at full precision: a key is a decision (where to go, how alarmed to be), and a
/// client shown a rounding of it would decide differently from the server.
#[derive(Debug)]
struct BlackboardSource;

/// The order [`BlackboardSource`]'s fields come in, sorted by name as the registry sorts them.
const BLACKBOARD_FIELDS: [(&str, crate::blackboard::BlackboardKeyType); 6] = {
    use crate::blackboard::BlackboardKeyType as K;
    [
        ("bools", K::Bool),
        ("entities", K::Entity),
        ("floats", K::Float),
        ("ints", K::Int),
        ("names", K::Name),
        ("vectors", K::Vector),
    ]
};

impl BlackboardSource {
    fn fields() -> Vec<FieldDesc> {
        use crate::blackboard::BlackboardKeyType as K;
        BLACKBOARD_FIELDS
            .iter()
            .map(|(name, type_)| {
                let item = match type_ {
                    K::Bool => TypeDesc::Bool,
                    K::Entity => TypeDesc::Entity,
                    K::Float => TypeDesc::F32,
                    K::Int => TypeDesc::I32,
                    K::Name => TypeDesc::String,
                    K::Vector => TypeDesc::Vec3,
                };
                field(name, TypeDesc::Array(Box::new(item)), None)
            })
            .collect()
    }
}

impl ReplicationSource for BlackboardSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world
            .get::<crate::blackboard::Blackboard>(entity)
            .is_some_and(|b| b.keys().any(|(_, k)| k.replicated))
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        use crate::blackboard::BlackboardValue as V;
        let board = world.get::<crate::blackboard::Blackboard>(entity)?;
        Some(
            BLACKBOARD_FIELDS
                .iter()
                .map(|(_, type_)| {
                    PropertyValue::Array(
                        board
                            .replicated(*type_)
                            .into_iter()
                            .map(|(_, value)| match value {
                                V::Bool(v) => PropertyValue::Bool(*v),
                                V::Int(v) => PropertyValue::I32(*v),
                                V::Float(v) => PropertyValue::F32(*v),
                                V::Vector(v) => PropertyValue::Vec3(*v),
                                V::Entity(v) => PropertyValue::Entity(*v),
                                V::Name(v) => PropertyValue::String(v.clone()),
                            })
                            .collect(),
                    )
                })
                .collect(),
        )
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        use crate::blackboard::BlackboardValue as V;
        let (_, type_) = BLACKBOARD_FIELDS
            .get(field)
            .ok_or("Blackboard has six fields")?;
        let PropertyValue::Array(items) = value else {
            return Err("expected an array".into());
        };
        let board = world
            .get_mut::<crate::blackboard::Blackboard>(entity)
            .ok_or("no Blackboard")?;
        let names: Vec<String> = board
            .replicated(*type_)
            .into_iter()
            .map(|(name, _)| name.to_owned())
            .collect();
        for (name, item) in names.iter().zip(items) {
            let value = match item {
                PropertyValue::Bool(v) => V::Bool(*v),
                PropertyValue::I32(v) => V::Int(*v),
                PropertyValue::F32(v) => V::Float(*v),
                PropertyValue::Vec3(v) => V::Vector(*v),
                PropertyValue::Entity(v) => V::Entity(*v),
                PropertyValue::String(v) => V::Name(v.clone()),
                _ => continue,
            };
            board.set(name, value);
        }
        Ok(())
    }
}

/// An entity's own gameplay tags (Phase 54a): one field, `tags`, the whole set in order. A
/// tag an effect grants is not sent: effects are the server's, and what they do reaches a
/// client through the attributes.
#[derive(Debug)]
struct TagsSource;

impl TagsSource {
    fn fields() -> Vec<FieldDesc> {
        vec![field(
            "tags",
            TypeDesc::Array(Box::new(TypeDesc::String)),
            None,
        )]
    }
}

impl ReplicationSource for TagsSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.get::<crate::gameplay::GameplayTags>(entity).is_some()
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let tags = world.get::<crate::gameplay::GameplayTags>(entity)?;
        Some(vec![PropertyValue::Array(
            tags.0
                .iter()
                .map(|t| PropertyValue::String(t.to_owned()))
                .collect(),
        )])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        _field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let PropertyValue::Array(items) = value else {
            return Err("expected an array".into());
        };
        let tags = ackee_gameplay::tags::TagSet::of(items.iter().filter_map(|v| match v {
            PropertyValue::String(s) => Some(s.clone()),
            _ => None,
        }));
        let _ = world.insert(entity, crate::gameplay::GameplayTags(tags));
        Ok(())
    }
}

/// An entity's own material parameters (Phase 74c): one field, `block`, the component's
/// [`EntityParameters::to_bytes`] four bytes to a word (little-endian, the last padded with
/// zeros), so the names and values arrive together and a client's renderer draws the server's
/// block. A cleared entity keeps an empty component, which is how a client hears of the clear.
///
/// [`EntityParameters::to_bytes`]: ackee_material::EntityParameters::to_bytes
#[derive(Debug)]
struct MaterialParametersSource;

impl MaterialParametersSource {
    fn fields() -> Vec<FieldDesc> {
        vec![field(
            "block",
            TypeDesc::Array(Box::new(TypeDesc::I32)),
            None,
        )]
    }
}

/// [`EntityParameters::to_bytes`](ackee_material::EntityParameters::to_bytes) as words.
pub fn material_parameter_words(parameters: &ackee_material::EntityParameters) -> Vec<i32> {
    parameters
        .to_bytes()
        .chunks(4)
        .map(|chunk| {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            i32::from_le_bytes(word)
        })
        .collect()
}

/// The inverse of [`material_parameter_words`].
pub fn material_parameters_from_words(words: &[i32]) -> Option<ackee_material::EntityParameters> {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    ackee_material::EntityParameters::from_bytes(&bytes)
}

impl ReplicationSource for MaterialParametersSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<ackee_material::EntityParameters>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let parameters = world.get::<ackee_material::EntityParameters>(entity)?;
        Some(vec![PropertyValue::Array(
            material_parameter_words(parameters)
                .into_iter()
                .map(PropertyValue::I32)
                .collect(),
        )])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        _field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let PropertyValue::Array(items) = value else {
            return Err("expected an array".into());
        };
        let words: Vec<i32> = items
            .iter()
            .map(|v| match v {
                PropertyValue::I32(w) => Ok(*w),
                other => Err(format!("expected an i32, got {}", other.kind().name())),
            })
            .collect::<Result<_, _>>()?;
        let parameters = material_parameters_from_words(&words)
            .ok_or_else(|| "a material parameter block that does not decode".to_owned())?;
        let _ = world.insert(entity, parameters);
        Ok(())
    }
}

/// An entity's attributes (Phase 54b): `bases` and `values`, each one number an attribute in
/// name order (both ends have the same attributes, from the same scene section). A client sets
/// the bases and, where the server's modifiers make the value differ from the base, holds the
/// server's value as an override of its own; a prediction of its own changes bases, which the
/// server's next word corrects.
#[derive(Debug)]
struct AttributesSource;

/// The source a client's copy of the server's values is held under.
const REPLICATED_VALUES: u64 = u64::MAX;

impl AttributesSource {
    fn fields() -> Vec<FieldDesc> {
        vec![
            field("bases", TypeDesc::Array(Box::new(TypeDesc::F32)), None),
            field("values", TypeDesc::Array(Box::new(TypeDesc::F32)), None),
        ]
    }
}

impl ReplicationSource for AttributesSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world
            .get::<crate::gameplay::GameplayAttributes>(entity)
            .is_some()
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let state = world.get::<crate::gameplay::GameplayAttributes>(entity)?;
        let attributes = &state.attributes;
        let bases = attributes
            .bases()
            .values()
            .map(|b| PropertyValue::F32(*b))
            .collect();
        let values = attributes
            .names()
            .map(|n| PropertyValue::F32(attributes.value(n).unwrap_or(0.0)))
            .collect();
        Some(vec![
            PropertyValue::Array(bases),
            PropertyValue::Array(values),
        ])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let PropertyValue::Array(items) = value else {
            return Err("expected an array".into());
        };
        let state = world
            .get_mut::<crate::gameplay::GameplayAttributes>(entity)
            .ok_or("no GameplayAttributes")?;
        let attributes = &mut state.attributes;
        let names: Vec<String> = attributes.names().map(str::to_owned).collect();
        let numbers = items.iter().map(|v| match v {
            PropertyValue::F32(v) => *v,
            _ => 0.0,
        });
        match field {
            0 => {
                for (name, base) in names.iter().zip(numbers) {
                    attributes.set_base(name, base);
                }
            }
            1 => {
                attributes.remove_source(REPLICATED_VALUES);
                for (name, value) in names.iter().zip(numbers) {
                    if attributes.base(name) != Some(value) {
                        attributes.apply(
                            REPLICATED_VALUES,
                            &[ackee_gameplay::attributes::Modifier {
                                attribute: name.clone(),
                                op: ackee_gameplay::attributes::ModOp::Override,
                                value,
                                priority: i32::MAX,
                                magnitude: None,
                            }],
                        );
                    }
                }
            }
            _ => return Err("GameplayAttributes has two fields".into()),
        }
        Ok(())
    }
}

/// An entity's abilities (Phase 87b): one field, `activations`, each granted ability's
/// activation count in grant order (both ends grant from the same scene section or the same
/// gameplay). A client hears the server's activations through it: each new one plays its
/// activation cues unless a prediction of the same activation already did, and a prediction
/// is settled against it (`ackee_engine::abilities`).
#[derive(Debug)]
struct AbilitiesSource;

impl AbilitiesSource {
    fn fields() -> Vec<FieldDesc> {
        vec![field(
            "activations",
            TypeDesc::Array(Box::new(TypeDesc::U32)),
            None,
        )]
    }
}

/// The server's activation counts as a replicated field carries them, by ability.
pub fn ability_counts(
    abilities: &ackee_gameplay::abilities::Abilities,
    value: &PropertyValue,
) -> Vec<(String, u32)> {
    let PropertyValue::Array(items) = value else {
        return Vec::new();
    };
    abilities
        .granted()
        .iter()
        .zip(items)
        .map(|(granted, count)| {
            let count = match count {
                PropertyValue::U32(n) => *n,
                _ => 0,
            };
            (granted.path.clone(), count)
        })
        .collect()
}

impl ReplicationSource for AbilitiesSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world
            .get::<crate::abilities::GameplayAbilities>(entity)
            .is_some()
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let abilities = world.get::<crate::abilities::GameplayAbilities>(entity)?;
        Some(vec![PropertyValue::Array(
            abilities
                .0
                .activation_counts()
                .into_iter()
                .map(|(_, n)| PropertyValue::U32(n))
                .collect(),
        )])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        _field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let abilities = world
            .get_mut::<crate::abilities::GameplayAbilities>(entity)
            .ok_or("no GameplayAbilities")?;
        let counts = ability_counts(&abilities.0, value);
        abilities.0.receive_activations(&counts);
        Ok(())
    }
}

/// A character's face: the fifty-two ARKit weights.
///
/// One field, `weights`, quantized to [`FACE_WEIGHT_BITS`] over zero to one -- the same
/// packing [`ackee_anim::face::encode_weights`] does, thirty-nine bytes for the whole face.
/// The player snaps its own weights onto that grid [`FACE_WIRE_RATE`] times a second and holds
/// them between refreshes, so the field changes at that rate and the delta encoder sends it
/// then: replication has no per-source rate to ask for, and this is how the ragdoll's pose
/// does it too.
#[derive(Debug)]
struct FaceSource;

impl FaceSource {
    fn fields() -> Vec<FieldDesc> {
        vec![field(
            "weights",
            TypeDesc::Array(Box::new(TypeDesc::F32)),
            quantized(0.0, 1.0, FACE_WEIGHT_BITS),
        )]
    }
}

impl ReplicationSource for FaceSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<FacePlayer>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let face = world.get::<FacePlayer>(entity)?;
        Some(vec![PropertyValue::Array(
            face.wire_weights()
                .iter()
                .map(|w| PropertyValue::F32(*w))
                .collect(),
        )])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        if field != 0 {
            return Err("Face has one field".into());
        }
        let PropertyValue::Array(items) = value else {
            return Err("expected an array".into());
        };
        let face = world.get_mut::<FacePlayer>(entity).ok_or("no FacePlayer")?;
        let mut weights = [0.0f32; SHAPE_COUNT];
        for (slot, item) in weights.iter_mut().zip(items) {
            if let PropertyValue::F32(v) = item {
                *slot = *v;
            }
        }
        face.set_remote_weights(weights);
        Ok(())
    }
}

/// The registry for this build: the engine's components plus every loaded gameplay
/// component type with fields flagged `replicated`, by its qualified name.
pub fn build_registry(world: &World) -> ReplicationRegistry {
    let mut registry = engine_registry();
    if let Some(host) = world.resource::<ScriptHost>() {
        for type_name in host.type_names() {
            let fields: Vec<FieldDesc> = host
                .fields(&type_name)
                .into_iter()
                .filter(|f| f.meta.flags.contains(FieldFlags::REPLICATED))
                .collect();
            if fields.is_empty() {
                continue;
            }
            let mut names: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
            names.sort();
            registry.register(
                type_name.clone(),
                fields,
                ScriptSource {
                    type_name,
                    fields: names,
                },
            );
        }
    }
    registry
}

/// Position, rotation and scale, and whether the entity just teleported. Fields:
/// `rotation`, `scale`, `teleport`, `translation`.
#[derive(Debug)]
struct TransformSource;

impl TransformSource {
    fn fields() -> Vec<FieldDesc> {
        vec![
            field(
                "translation",
                TypeDesc::Vec3,
                quantized(-WORLD_EXTENT, WORLD_EXTENT, POSITION_BITS),
            ),
            // Any quantization makes the encoder write smallest-three quaternions.
            field("rotation", TypeDesc::Quat, quantized(-1.0, 1.0, 10)),
            field("scale", TypeDesc::Vec3, quantized(0.0, 64.0, 12)),
            // Set while the entity carries `Teleported`: clients snap instead of sliding.
            field("teleport", TypeDesc::Bool, None),
        ]
    }
}

impl ReplicationSource for TransformSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<Transform>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let t = world.get::<Transform>(entity)?;
        Some(vec![
            PropertyValue::Quat(t.rotation.to_array()),
            vec3(t.scale),
            PropertyValue::Bool(world.has::<Teleported>(entity)),
            vec3(t.translation),
        ])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let t = world.get_mut::<Transform>(entity).ok_or("no Transform")?;
        match field {
            0 => match value {
                PropertyValue::Quat(q) => t.rotation = Quat::from_array(*q).normalize(),
                other => return Err(format!("expected a Quat, got {}", other.kind().name())),
            },
            1 => t.scale = as_vec3(value)?,
            2 => {
                // The flag is the server's to set; a client reads it from the snapshot.
                as_bool(value)?;
            }
            3 => t.translation = as_vec3(value)?,
            _ => return Err("Transform has four fields".into()),
        }
        Ok(())
    }
}

/// A rigid body's linear and angular velocity. Fields: `angular`, `linear`.
#[derive(Debug)]
struct VelocitySource;

impl VelocitySource {
    fn fields() -> Vec<FieldDesc> {
        vec![
            field(
                "linear",
                TypeDesc::Vec3,
                quantized(-MAX_LINEAR_VELOCITY, MAX_LINEAR_VELOCITY, 16),
            ),
            field(
                "angular",
                TypeDesc::Vec3,
                quantized(-MAX_ANGULAR_VELOCITY, MAX_ANGULAR_VELOCITY, 14),
            ),
        ]
    }
}

impl ReplicationSource for VelocitySource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        // Static colliders get a fixed body too; only entities with a `RigidBody` move.
        world.has::<RigidBody>(entity)
            && world
                .resource::<Physics>()
                .is_some_and(|p| p.linear_velocity(entity).is_some())
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let physics = world.resource::<Physics>()?;
        Some(vec![
            vec3(physics.angular_velocity(entity)?),
            vec3(physics.linear_velocity(entity)?),
        ])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let velocity = as_vec3(value)?;
        let physics = world.resource_mut::<Physics>().ok_or("no physics")?;
        let done = match field {
            0 => physics.set_angular_velocity(entity, velocity),
            1 => physics.set_linear_velocity(entity, velocity),
            _ => return Err("Velocity has two fields".into()),
        };
        done.then_some(())
            .ok_or_else(|| "the entity has no body".into())
    }
}

/// A character controller's state. Fields: `grounded`.
#[derive(Debug)]
struct ControllerSource;

impl ControllerSource {
    fn fields() -> Vec<FieldDesc> {
        vec![field("grounded", TypeDesc::Bool, None)]
    }
}

impl ReplicationSource for ControllerSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<CharacterController>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let controller = world.get::<CharacterController>(entity)?;
        Some(vec![PropertyValue::Bool(controller.grounded)])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let controller = world
            .get_mut::<CharacterController>(entity)
            .ok_or("no CharacterController")?;
        match field {
            0 => controller.grounded = as_bool(value)?,
            _ => return Err("CharacterController has one field".into()),
        }
        Ok(())
    }
}

/// An animator's base-layer playback. Fields: `clip`, `fade` (seconds left of the
/// cross-fade; read-only, a client fades over [`CLIENT_CROSS_FADE`]), `looping`,
/// `playing`, `speed`, `time`.
#[derive(Debug)]
struct AnimatorSource;

impl AnimatorSource {
    fn fields() -> Vec<FieldDesc> {
        vec![
            field("clip", TypeDesc::String, None),
            field("time", TypeDesc::F32, quantized(0.0, 3600.0, 22)),
            field("fade", TypeDesc::F32, quantized(0.0, 4.0, 10)),
            field("looping", TypeDesc::Bool, None),
            field("playing", TypeDesc::Bool, None),
            field("speed", TypeDesc::F32, quantized(-8.0, 8.0, 12)),
        ]
    }
}

impl ReplicationSource for AnimatorSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<Animator>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let animator = world.get::<Animator>(entity)?;
        let fade = animator
            .cross_fade()
            .map_or(0.0, |(elapsed, duration)| (duration - elapsed).max(0.0));
        Some(vec![
            PropertyValue::String(animator.current().unwrap_or_default().to_owned()),
            PropertyValue::F32(fade),
            PropertyValue::Bool(animator.looping()),
            PropertyValue::Bool(animator.playing),
            PropertyValue::F32(animator.speed),
            PropertyValue::F32(animator.time()),
        ])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let animator = world.get_mut::<Animator>(entity).ok_or("no Animator")?;
        match field {
            0 => {
                let clip = as_str(value)?;
                if !clip.is_empty() && animator.current() != Some(clip) {
                    let looping = animator.looping();
                    if !animator.play(clip, CLIENT_CROSS_FADE, looping) {
                        return Err(format!("no clip named `{clip}`"));
                    }
                }
            }
            1 => {
                as_f32(value)?;
            }
            2 => {
                let looping = as_bool(value)?;
                if let Some(current) = animator.current().map(str::to_owned) {
                    animator.play(&current, 0.0, looping);
                }
            }
            3 => animator.playing = as_bool(value)?,
            4 => animator.speed = as_f32(value)?,
            5 => animator.set_time(as_f32(value)?),
            _ => return Err("Animator has six fields".into()),
        }
        Ok(())
    }
}

/// A ragdoll's mode and network pose. Fields: `blend` (read-only), `mode` (0 kinematic, 1
/// dynamic, 2 powered, 3 partial), `pose` (every bone's rotation, for a replicated ragdoll
/// that is not kinematic; empty otherwise), `root` (the root bone's position while not
/// kinematic, for both kinds), `root_bone` (for partial). The server captures the pose
/// `NETWORK_POSE_RATE` times a second, so it changes (and is sent) that often.
#[derive(Debug)]
struct RagdollSource;

impl RagdollSource {
    fn fields() -> Vec<FieldDesc> {
        vec![
            field("mode", TypeDesc::I32, None),
            // Any quantization makes rotations smallest-three.
            field(
                "pose",
                TypeDesc::Array(Box::new(TypeDesc::Quat)),
                quantized(-1.0, 1.0, 10),
            ),
            field(
                "root",
                TypeDesc::Vec3,
                quantized(-WORLD_EXTENT, WORLD_EXTENT, POSITION_BITS),
            ),
            field("root_bone", TypeDesc::String, None),
            field("blend", TypeDesc::F32, quantized(0.0, 1.0, 8)),
        ]
    }

    fn mode_index(mode: &RagdollMode) -> i32 {
        match mode {
            RagdollMode::Kinematic => 0,
            RagdollMode::Dynamic => 1,
            RagdollMode::Powered => 2,
            RagdollMode::Partial { .. } => 3,
        }
    }

    fn root_bone(mode: &RagdollMode) -> &str {
        match mode {
            RagdollMode::Partial { root_bone } => root_bone,
            _ => "",
        }
    }
}

impl ReplicationSource for RagdollSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<Ragdoll>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let ragdoll = world.get::<Ragdoll>(entity)?;
        let captured = ragdoll.captured_network_pose();
        let pose = match (ragdoll.network, captured) {
            (RagdollNetwork::Replicated, Some(pose)) => pose
                .rotations
                .iter()
                .map(|r| PropertyValue::Quat(r.to_array()))
                .collect(),
            _ => Vec::new(),
        };
        Some(vec![
            PropertyValue::F32(ragdoll.blend()),
            PropertyValue::I32(Self::mode_index(ragdoll.mode())),
            PropertyValue::Array(pose),
            vec3(captured.map_or(Vec3::ZERO, |p| p.root)),
            PropertyValue::String(Self::root_bone(ragdoll.mode()).to_owned()),
        ])
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let ragdoll = world.get_mut::<Ragdoll>(entity).ok_or("no Ragdoll")?;
        match field {
            0 => {
                as_f32(value)?;
            }
            1 => {
                let index = match value {
                    PropertyValue::I32(v) => *v,
                    other => return Err(format!("expected an i32, got {}", other.kind().name())),
                };
                let mode = match index {
                    0 => RagdollMode::Kinematic,
                    1 => RagdollMode::Dynamic,
                    2 => RagdollMode::Powered,
                    3 => RagdollMode::Partial {
                        root_bone: Self::root_bone(ragdoll.mode()).to_owned(),
                    },
                    _ => return Err(format!("no ragdoll mode {index}")),
                };
                if Self::mode_index(&mode) != Self::mode_index(ragdoll.mode()) {
                    ragdoll.set_mode(mode, CLIENT_CROSS_FADE);
                    if index == 0 {
                        ragdoll.set_root_target(None);
                    }
                }
            }
            2 => {
                let PropertyValue::Array(items) = value else {
                    return Err(format!("expected an array, got {}", value.kind().name()));
                };
                if items.is_empty() {
                    ragdoll.set_network_pose(None);
                    return Ok(());
                }
                if ragdoll.network != RagdollNetwork::Replicated {
                    return Ok(());
                }
                let rotations = items
                    .iter()
                    .map(|item| match item {
                        PropertyValue::Quat(q) => Ok(Quat::from_array(*q).normalize()),
                        other => Err(format!("expected a Quat, got {}", other.kind().name())),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let root = ragdoll
                    .network_target()
                    .map(|target| target.root)
                    .or_else(|| ragdoll.network_pose().map(|pose| pose.root))
                    .unwrap_or(Vec3::ZERO);
                ragdoll.set_network_pose(Some(NetworkPose { root, rotations }));
            }
            3 => {
                let root = as_vec3(value)?;
                if ragdoll.network == RagdollNetwork::Replicated {
                    ragdoll.set_network_root(root);
                } else if *ragdoll.mode() != RagdollMode::Kinematic && root != Vec3::ZERO {
                    ragdoll.set_root_target(Some(root));
                } else {
                    ragdoll.set_root_target(None);
                }
            }
            4 => {
                let root_bone = as_str(value)?;
                if let RagdollMode::Partial { root_bone: current } = ragdoll.mode()
                    && current != root_bone
                {
                    ragdoll.set_mode(
                        RagdollMode::Partial {
                            root_bone: root_bone.to_owned(),
                        },
                        CLIENT_CROSS_FADE,
                    );
                }
            }
            _ => return Err("Ragdoll has five fields".into()),
        }
        Ok(())
    }
}

/// A gameplay component's `replicated` properties, through the script host.
#[derive(Debug)]
struct ScriptSource {
    type_name: String,
    /// Field names in registry order.
    fields: Vec<String>,
}

impl ReplicationSource for ScriptSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world
            .resource::<ScriptHost>()
            .is_some_and(|host| host.has_script(world, entity, &self.type_name))
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        let host = world.resource::<ScriptHost>()?;
        if !host.has_script(world, entity, &self.type_name) {
            return None;
        }
        self.fields
            .iter()
            .map(|field| host.get_property(world, entity, &self.type_name, field))
            .collect()
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let name = self
            .fields
            .get(field)
            .ok_or_else(|| format!("`{}` has no field {field}", self.type_name))?;
        let type_name = &self.type_name;
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.set_property(world, entity, type_name, name, value.clone())
                .map_err(|e| e.to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ackee_gameplay::attributes::{AttributeDesc, Attributes, ModOp, Modifier};
    use ackee_gameplay::tags::TagSet;

    use super::*;
    use crate::gameplay::{GameplayAttributes, GameplayTags};

    fn health() -> GameplayAttributes {
        let mut descs = BTreeMap::new();
        descs.insert(
            "health".to_owned(),
            AttributeDesc {
                base: 100.0,
                min: 0.0,
                max: 100.0,
            },
        );
        descs.insert(
            "speed".to_owned(),
            AttributeDesc {
                base: 5.0,
                ..Default::default()
            },
        );
        GameplayAttributes {
            attributes: Attributes::new(descs),
            effects: Default::default(),
        }
    }

    /// Reads every field of `source` on the server's entity and writes it into the client's.
    fn send(
        source: &dyn ReplicationSource,
        server: &World,
        from: Entity,
        client: &mut World,
        to: Entity,
    ) {
        let fields = source.read(server, from).unwrap();
        for (i, value) in fields.iter().enumerate() {
            source.write(client, to, i, value).unwrap();
        }
    }

    #[test]
    fn tags_and_attributes_survive_a_replication_round_trip() {
        let mut server = World::new();
        let mut state = health();
        state.attributes.set_base("health", 60.0);
        state.attributes.apply(
            7,
            &[Modifier {
                attribute: "speed".into(),
                op: ModOp::Multiply,
                value: 1.5,
                priority: 0,
                magnitude: None,
            }],
        );
        let from = server.spawn_bundle((
            GameplayTags(TagSet::of(["Status.Burning", "Team.Red"])),
            state,
        ));
        let mut client = World::new();
        let to = client.spawn_bundle((health(),));
        send(&TagsSource, &server, from, &mut client, to);
        send(&AttributesSource, &server, from, &mut client, to);
        assert!(crate::gameplay::has_tag(&client, to, "Status"));
        assert!(crate::gameplay::has_tag(&client, to, "Team.Red"));
        assert_eq!(
            crate::gameplay::attribute(&client, to, "health"),
            Some(60.0)
        );
        assert_eq!(
            crate::gameplay::attribute(&client, to, "speed"),
            Some(7.5),
            "the server's modifier"
        );
        // The modifier lifted on the server, the client's value follows.
        server
            .get_mut::<GameplayAttributes>(from)
            .unwrap()
            .attributes
            .remove_source(7);
        send(&AttributesSource, &server, from, &mut client, to);
        assert_eq!(crate::gameplay::attribute(&client, to, "speed"), Some(5.0));
    }
}

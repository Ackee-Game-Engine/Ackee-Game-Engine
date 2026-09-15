//! What the engine replicates: encoders for its own components (transforms, velocities,
//! character controllers, animators and ragdolls), and the registry built from them plus
//! every gameplay component field flagged `replicated`.
//!
//! Each engine component is a [`ReplicationSource`] with a fixed set of fields and
//! quantization: positions to a millimetre within [`WORLD_EXTENT`] of the origin, rotations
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
    registry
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

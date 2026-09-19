//! Characters in a running world: the character an entity wears, and the sockets things
//! attach to.
//!
//! A `*.character.ron` ([`ackee_scene::character`]) is read once when the entity spawns and
//! kept here, so the milestones that follow -- the animation graph, the rig, the grooms, the
//! cloth -- find the whole person on the entity rather than opening the file again. What the
//! spawn itself does with the file (the model, its primitives, the materials and the variant)
//! lives in [`crate::game`], beside the rest of the scene loading.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_asset::animation::Skeleton;
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::{Component, Entity, SystemAccess, World, WorldView};
use ackee_render::animation::Animator;
use ackee_scene::character::CharacterAsset;
use ackee_scene::format::SocketDesc;
use ackee_scene::{GlobalTransform, Parent, Transform};

/// The character an entity is.
#[derive(Debug, Clone, PartialEq)]
pub struct Character {
    /// The parsed character file.
    pub asset: Arc<CharacterAsset>,
    /// Its model, relative to the asset directory: the path a `MeshDesc::Gltf` would name.
    pub model: String,
    /// The asset directory those paths are relative to, kept so that changing the outfit
    /// later can find the model without the world having to say where the game's assets are.
    pub asset_root: std::path::PathBuf,
    /// The `KHR_materials_variants` variant worn, if the model has variants and one is on.
    pub variant: Option<String>,
}

impl Component for Character {}

/// The names of an entity's morph targets, in the order its
/// [`MorphWeights`](ackee_render::MorphWeights) are in.
///
/// The list is taken off the model when the entity spawns and kept on the entity, because the
/// only other copy is inside the render asset cache: gameplay that holds a blendshape by name
/// would otherwise have to open the glTF again to learn which slot the name is, once per name
/// per model. Attached by both spawn paths, so a headless run answers the same names a
/// windowed one does.
#[derive(Debug, Clone, PartialEq)]
pub struct MorphNames(pub Arc<[String]>);

impl Component for MorphNames {}

impl MorphNames {
    /// Which slot of the weights a target's name is, if the model has that target.
    pub fn index(&self, name: &str) -> Option<usize> {
        self.0.iter().position(|target| target == name)
    }
}

/// Where a child entity rides on the skeleton of the entity above it.
///
/// The child's local [`Transform`] is overwritten every frame by [`update_sockets`] with the
/// joint's model-space transform and this offset. That is a deliberate takeover: an entity
/// with a socket is not placed by the scene, it is carried.
#[derive(Debug, Clone, PartialEq)]
pub struct Socket {
    /// A joint of the parent's skeleton, or a socket the parent's character names.
    pub joint: String,
    /// In the joint's space (after a named character socket's own offset).
    pub translation: Vec3,
    pub rotation: Quat,
    /// What the name resolved to, worked out on the first frame the parent has a skeleton.
    binding: Binding,
}

impl Component for Socket {}

/// What a socket's name turned out to mean on the entity above it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Binding {
    /// Not looked up yet, or looked up before the parent had a skeleton.
    Pending,
    /// A joint of the parent's skeleton, with the offset the name itself carries: the
    /// identity where the name was a joint, the character socket's own where it was one.
    Joint { joint: usize, offset: Mat4 },
    /// Neither a joint nor a socket of the parent's character. Said once, then left alone:
    /// a mistyped joint name should be one line in the log, not one a frame.
    Missing,
}

impl Socket {
    pub fn new(joint: impl Into<String>, translation: Vec3, rotation: Quat) -> Self {
        Self {
            joint: joint.into(),
            translation,
            rotation,
            binding: Binding::Pending,
        }
    }

    /// The socket a scene entity asks for.
    pub fn from_desc(desc: &SocketDesc) -> Self {
        Self::new(
            desc.joint.clone(),
            Vec3::from(desc.translation),
            Quat::from_array(desc.rotation).normalize(),
        )
    }

    /// The joint of the parent's skeleton this socket settled on, once it has.
    pub fn joint_index(&self) -> Option<usize> {
        match self.binding {
            Binding::Joint { joint, .. } => Some(joint),
            _ => None,
        }
    }

    /// Looks the name up again the next time the sockets are updated -- after the parent's
    /// model or character changed, say.
    pub fn rebind(&mut self) {
        self.binding = Binding::Pending;
    }

    /// This socket's own offset, in the space of whatever the name resolved to.
    fn offset(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation, self.translation)
    }
}

/// A parent an entity is socketed to: its joints in model space, and the character whose
/// sockets its children may name.
struct Host {
    joints: Vec<Mat4>,
    skeleton: Arc<Skeleton>,
    character: Option<Arc<CharacterAsset>>,
}

/// What [`update_sockets`] reaches.
pub fn socket_access() -> SystemAccess {
    SystemAccess::new()
        .writes::<Socket>()
        .writes::<Transform>()
        .reads::<Parent>()
        // Written, not read: a parent that carries a socket is marked as one whose pose the
        // simulation looks at, so the frame-rate level of detail never skips it.
        .writes::<Animator>()
        .reads::<Character>()
}

/// Puts every socketed entity on its joint: the joint's model-space transform (from the
/// parent's final pose, so a ragdoll's read-back is in it) times the socket's offset.
///
/// Runs in the update stage after the animation, which is after the fixed steps and so after
/// the ragdoll read-back -- a torch held by a character that has just gone limp follows the
/// hand down in the same frame.
///
/// The work is done in passes because a system view reaches components by query rather than
/// by entity: which parents carry sockets, then those parents' poses, then the children.
/// A world with no sockets stops after the first query, which is every scene that has none.
pub fn update_sockets(world: &mut impl WorldView) {
    let parents: Vec<Entity> = world
        .query::<(&Parent, &Socket)>()
        .map(|(parent, _)| parent.0)
        .collect();
    if parents.is_empty() {
        return;
    }
    let mut hosts: HashMap<Entity, Host> = world
        .query::<(Entity, &mut Animator)>()
        .filter(|(entity, _)| parents.contains(entity))
        .map(|(entity, animator)| {
            // Something hangs off this skeleton, so where its joints are is simulation: the
            // animation level of detail must not skip a frame of it.
            animator.always_sample = true;
            let host = Host {
                joints: animator.skeleton().global_poses(&animator.final_pose()),
                skeleton: animator.skeleton().clone(),
                character: None,
            };
            (entity, host)
        })
        .collect();
    for (entity, character) in world.query::<(Entity, &Character)>() {
        if let Some(host) = hosts.get_mut(&entity) {
            host.character = Some(character.asset.clone());
        }
    }

    for (parent, socket, transform) in world.query::<(&Parent, &mut Socket, &mut Transform)>() {
        let Some(host) = hosts.get(&parent.0) else {
            continue;
        };
        if socket.binding == Binding::Pending {
            socket.binding = bind(&socket.joint, host);
            if socket.binding == Binding::Missing {
                ackee_core::log::warn!(
                    socket = %socket.joint,
                    "no joint or character socket of that name; the entity stays where it is",
                );
            }
        }
        let Binding::Joint { joint, offset } = socket.binding else {
            continue;
        };
        let Some(global) = host.joints.get(joint) else {
            continue;
        };
        let (scale, rotation, translation) =
            (*global * offset * socket.offset()).to_scale_rotation_translation();
        *transform = Transform {
            translation,
            rotation,
            scale,
        };
    }
}

/// Resolves a socket's name against its host: a joint of the skeleton, or a socket the host's
/// character names (which is itself a joint and an offset in that joint's space).
fn bind(name: &str, host: &Host) -> Binding {
    match resolve_socket(name, &host.skeleton, host.character.as_deref()) {
        Some((joint, offset)) => Binding::Joint { joint, offset },
        None => Binding::Missing,
    }
}

/// What a socket name means on a skeleton: the joint it rides, and the offset in that joint's
/// space the name itself carries (the identity for a joint's own name).
///
/// Joints are looked at first, so a character that names a socket after one of its own joints
/// cannot change where something already hangs.
///
/// Everything that resolves a socket name goes through here -- the sockets things hang off,
/// the rigs' socket targets, and [`socket_transform`] -- so a name cannot mean one place to a
/// held torch and another to the hand reaching for it.
pub(crate) fn resolve_socket(
    name: &str,
    skeleton: &Skeleton,
    character: Option<&CharacterAsset>,
) -> Option<(usize, Mat4)> {
    if let Some(joint) = skeleton.joint_index(name) {
        return Some((joint, Mat4::IDENTITY));
    }
    let socket = character?
        .sockets
        .iter()
        .find(|socket| socket.name == name)?;
    let joint = skeleton.joint_index(&socket.joint)?;
    Some((
        joint,
        Mat4::from_rotation_translation(
            Quat::from_array(socket.rotation).normalize(),
            Vec3::from(socket.translation),
        ),
    ))
}

/// Where an entity is in the world, as everything that reads a pose out of the simulation
/// works it out.
///
/// An entity with no parent is where its own transform says, whether or not the hierarchy has
/// run yet; only a child needs the propagated one, and on the first fixed step of a scene there
/// is not one to have.
pub(crate) fn world_matrix(world: &World, entity: Entity) -> Mat4 {
    let parented = world.get::<Parent>(entity).is_some();
    let transform = parented
        .then(|| world.get::<GlobalTransform>(entity).map(|global| global.0))
        .flatten()
        .or_else(|| world.get::<Transform>(entity).copied());
    transform
        .map(|t| Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation))
        .unwrap_or(Mat4::IDENTITY)
}

/// Where a joint or a named character socket of `entity` is in the world, and which way it
/// faces.
///
/// The pose it reads is the animator's final one, so the rig's correction and a ragdoll's
/// read-back are both in it -- the same pose [`update_sockets`] hangs things off, and the same
/// one the rigs aim at. `None` for an entity with no animator, and for a name that is neither a
/// joint of its skeleton nor a socket its character file names.
pub fn socket_transform(world: &World, entity: Entity, name: &str) -> Option<(Vec3, Quat)> {
    let animator = world.get::<Animator>(entity)?;
    let skeleton = animator.skeleton().clone();
    let character = world.get::<Character>(entity).map(|c| c.asset.clone());
    let (joint, offset) = resolve_socket(name, &skeleton, character.as_deref())?;
    let globals = skeleton.global_poses(&animator.final_pose());
    let global = globals.get(joint)?;
    let (_, rotation, translation) =
        (world_matrix(world, entity) * *global * offset).to_scale_rotation_translation();
    Some((translation, rotation))
}

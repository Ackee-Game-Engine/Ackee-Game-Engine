//! Building a ragdoll asset from a skeleton: capsules sized from bone lengths and skin-weight
//! bounds, and humanoid mass shares, joint limits and drives matched by bone name (Mixamo,
//! Unreal, VRM and Blender-style naming).

use ackee_asset::MeshData;
use ackee_asset::animation::Skeleton;
use ackee_core::math::{Mat4, Quat, Vec3};

use crate::asset::{RagdollAsset, RagdollBoneDesc, RagdollJointDesc, RagdollShape};

/// What a humanoid bone is for, found from its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HumanoidBone {
    Hips,
    Spine,
    Chest,
    Neck,
    Head,
    UpperArm(Side),
    LowerArm(Side),
    Hand(Side),
    UpperLeg(Side),
    LowerLeg(Side),
    Foot(Side),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl HumanoidBone {
    /// The role of a joint by its name, under any of the supported naming schemes:
    /// Mixamo (`mixamorig:LeftForeArm`), Unreal (`lowerarm_l`), VRM (`J_Bip_L_LowerArm`,
    /// `leftLowerArm`) and Blender (`forearm.L`). `None` for fingers, toes, twist bones,
    /// props and anything else.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::from_name_in(name, false)
    }

    /// The same, told whether the skeleton is MakeHuman's.
    ///
    /// MakeHuman numbers its spine from the pelvis up, so `spine01` is the bone the clavicles
    /// hang off where every other convention means the lumbar one, and no rule over that name
    /// alone can be right for both. The rig is recognised as a whole instead, by
    /// [`is_makehuman`], and then read in its own terms. The five spine bones are more than the
    /// three this ragdoll has roles for, so `spine05`, `spine03` and `spine01` take them and
    /// the two in between get no body; likewise the twist bones, whose capsule would be the
    /// arm's capsule a second time.
    pub fn from_name_in(name: &str, makehuman: bool) -> Option<Self> {
        if makehuman && let Some(role) = Self::makehuman(name) {
            return role;
        }
        let lower = name.to_ascii_lowercase();
        let lower = lower.rsplit(':').next().unwrap_or(&lower);
        let lower = lower.strip_prefix("mixamorig").unwrap_or(lower);
        let lower = lower.strip_prefix("j_bip_").unwrap_or(lower);
        // The side: a prefix (`left`, `l_`, `r_`) or a suffix (`.l`, `_r`, `-l`).
        let (side, core) = if let Some(rest) = lower.strip_prefix("left") {
            (Some(Side::Left), rest.to_owned())
        } else if let Some(rest) = lower.strip_prefix("right") {
            (Some(Side::Right), rest.to_owned())
        } else if let Some(rest) = lower.strip_prefix("l_") {
            (Some(Side::Left), rest.to_owned())
        } else if let Some(rest) = lower.strip_prefix("r_") {
            (Some(Side::Right), rest.to_owned())
        } else if let Some(rest) = lower.strip_prefix("c_") {
            (None, rest.to_owned())
        } else if let Some(rest) = strip_side_suffix(lower, 'l') {
            (Some(Side::Left), rest.to_owned())
        } else if let Some(rest) = strip_side_suffix(lower, 'r') {
            (Some(Side::Right), rest.to_owned())
        } else {
            (None, lower.to_owned())
        };
        let core: String = core
            .chars()
            .filter(|c| !matches!(c, '_' | '.' | '-' | ' '))
            .collect();
        let core =
            core.trim_end_matches(|c: char| c.is_ascii_digit() && !core.starts_with("spine"));
        let centered = match core {
            "hips" | "pelvis" | "hip" => Some(Self::Hips),
            "spine" | "spine1" | "spine01" | "spine0" | "spine00" => Some(Self::Spine),
            "spine2" | "spine02" | "spine3" | "spine03" | "chest" | "upperchest" => {
                Some(Self::Chest)
            }
            "neck" | "neck1" | "neck01" => Some(Self::Neck),
            "head" => Some(Self::Head),
            _ => None,
        };
        if let Some(bone) = centered {
            return Some(bone);
        }
        let side = side?;
        Some(match core {
            "arm" | "upperarm" | "shoulder" => Self::UpperArm(side),
            "forearm" | "lowerarm" => Self::LowerArm(side),
            "hand" => Self::Hand(side),
            "upleg" | "upperleg" | "thigh" => Self::UpperLeg(side),
            "leg" | "lowerleg" | "calf" | "shin" => Self::LowerLeg(side),
            "foot" => Self::Foot(side),
            _ => return None,
        })
    }

    /// MakeHuman's default rig. `None` is "not one of its names"; `Some(None)` is one of its
    /// names that gets no body.
    fn makehuman(name: &str) -> Option<Option<Self>> {
        let (side, core) = match name.rsplit_once('.') {
            Some((core, "L")) => (Some(Side::Left), core),
            Some((core, "R")) => (Some(Side::Right), core),
            _ => (None, name),
        };
        let Some(side) = side else {
            return match core {
                "root" => Some(Some(Self::Hips)),
                "spine05" => Some(Some(Self::Spine)),
                "spine03" => Some(Some(Self::Chest)),
                "neck01" => Some(Some(Self::Neck)),
                "head" => Some(Some(Self::Head)),
                _ if core.starts_with("spine")
                    || core.starts_with("neck")
                    || core.starts_with("special")
                    || core.starts_with("oris")
                    || core.starts_with("tongue")
                    || core == "jaw" =>
                {
                    Some(None)
                }
                _ => None,
            };
        };
        match core {
            "upperarm01" => Some(Some(Self::UpperArm(side))),
            "lowerarm01" => Some(Some(Self::LowerArm(side))),
            "wrist" => Some(Some(Self::Hand(side))),
            "upperleg01" => Some(Some(Self::UpperLeg(side))),
            "lowerleg01" => Some(Some(Self::LowerLeg(side))),
            "foot" => Some(Some(Self::Foot(side))),
            "clavicle" | "shoulder01" | "upperarm02" | "lowerarm02" | "upperleg02"
            | "lowerleg02" | "pelvis" | "breast" | "eye" => Some(None),
            _ if core.starts_with("finger")
                || core.starts_with("toe")
                || core.starts_with("metacarpal")
                || core.starts_with("special")
                || core.starts_with("oris")
                || core.starts_with("oculi")
                || core.starts_with("levator")
                || core.starts_with("orbicularis")
                || core.starts_with("risorius")
                || core.starts_with("temporalis")
                || core.starts_with("tongue") =>
            {
                Some(None)
            }
            _ => None,
        }
    }

    /// Fraction of the body's mass, before normalization.
    fn mass_share(self) -> f32 {
        match self {
            Self::Hips => 0.15,
            Self::Spine => 0.10,
            Self::Chest => 0.15,
            Self::Neck => 0.02,
            Self::Head => 0.07,
            Self::UpperArm(_) => 0.03,
            Self::LowerArm(_) => 0.02,
            Self::Hand(_) => 0.01,
            Self::UpperLeg(_) => 0.10,
            Self::LowerLeg(_) => 0.05,
            Self::Foot(_) => 0.02,
        }
    }

    /// Joint limits (degrees) between this bone and its parent.
    fn limits(self) -> RagdollJointDesc {
        let (swing1, swing2, twist) = match self {
            Self::Hips => (0.0, 0.0, 0.0),
            Self::Spine => (25.0, 25.0, 20.0),
            Self::Chest => (20.0, 20.0, 20.0),
            Self::Neck => (30.0, 30.0, 40.0),
            Self::Head => (40.0, 40.0, 50.0),
            Self::UpperArm(_) => (90.0, 80.0, 70.0),
            Self::LowerArm(_) => (80.0, 80.0, 20.0),
            Self::Hand(_) => (30.0, 30.0, 30.0),
            Self::UpperLeg(_) => (80.0, 60.0, 30.0),
            Self::LowerLeg(_) => (80.0, 80.0, 10.0),
            Self::Foot(_) => (30.0, 30.0, 15.0),
        };
        RagdollJointDesc {
            swing1,
            swing2,
            twist: [-twist, twist],
        }
    }

    fn drive(self) -> f32 {
        match self {
            Self::Neck | Self::Head => 0.7,
            Self::Hand(_) | Self::Foot(_) => 0.5,
            _ => 1.0,
        }
    }
}

fn strip_side_suffix(name: &str, side: char) -> Option<&str> {
    name.strip_suffix(side)?.strip_suffix(['.', '_', '-'])
}

/// Whether a skeleton is MakeHuman's default rig: three bones no other rig in the wild has
/// together.
pub fn is_makehuman(skeleton: &Skeleton) -> bool {
    let has = |wanted: &str| skeleton.joints.iter().any(|joint| joint.name == wanted);
    has("spine05") && has("upperarm01.L") && has("root")
}

/// Options for [`generate`].
#[derive(Debug, Clone, PartialEq)]
pub struct GenerateOptions {
    /// Kilograms for the whole body.
    pub total_mass: f32,
    /// Only joints with a humanoid role get bodies; without this every joint does.
    pub humanoid_only: bool,
    /// Radius of a limb as a fraction of its length, when the mesh doesn't say.
    pub radius_ratio: f32,
    /// The smallest radius or half extent (meters).
    pub min_radius: f32,
}

impl Default for GenerateOptions {
    fn default() -> Self {
        Self {
            total_mass: 70.0,
            humanoid_only: true,
            radius_ratio: 0.22,
            min_radius: 0.03,
        }
    }
}

/// A ragdoll for `skeleton`: one body per humanoid bone (or per joint, without
/// `humanoid_only`), each a capsule from the joint to its child (a sphere for the head, a box
/// for the hips, spine and chest), sized from the vertices the mesh skins to it when `mesh`
/// is given, with humanoid mass shares, joint limits and drives. `None` when no joint gets a
/// body.
pub fn generate(
    skeleton: &Skeleton,
    mesh: Option<&MeshData>,
    options: &GenerateOptions,
) -> Option<RagdollAsset> {
    let globals = skeleton.global_poses(&skeleton.rest_pose());
    let makehuman = is_makehuman(skeleton);
    let roles: Vec<Option<HumanoidBone>> = skeleton
        .joints
        .iter()
        .map(|j| HumanoidBone::from_name_in(&j.name, makehuman))
        .collect();
    let humanoid = roles.iter().any(Option::is_some);
    // Where a joint's skin is counted. A joint that gets no body of its own hands its skin to
    // the nearest one above it that does, because the shape there is the only thing that will
    // ever cover it. MakeHuman is the rig that makes this matter: its hips carry almost nothing
    // directly (`pelvis.L` and `pelvis.R` carry the pelvis, and neither plays a role), so the
    // hips came out as a box five centimetres across -- a pelvis with nothing over it, which a
    // skirt collapses onto and the body pokes through. The same hand-up gives the upper arm the
    // half of itself that its twist bone holds.
    let counted_on: Vec<usize> = (0..skeleton.joints.len())
        .map(|joint| {
            if !(options.humanoid_only && humanoid) {
                return joint;
            }
            let mut at = joint;
            while roles[at].is_none() {
                match skeleton.joints[at].parent {
                    Some(parent) => at = parent,
                    None => return joint,
                }
            }
            at
        })
        .collect();
    let bounds = mesh.map(|mesh| skin_bounds(mesh, &globals, &counted_on));

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); skeleton.joints.len()];
    for (index, joint) in skeleton.joints.iter().enumerate() {
        if let Some(parent) = joint.parent
            && parent < children.len()
        {
            children[parent].push(index);
        }
    }

    let mut bones = Vec::new();
    for (index, joint) in skeleton.joints.iter().enumerate() {
        let role = roles[index];
        if options.humanoid_only && humanoid && role.is_none() {
            continue;
        }
        let global = globals[index];
        let inverse = global.inverse();
        let origin = global.transform_point3(Vec3::ZERO);
        // The bone runs from its joint to the joint that continues the chain (the farthest one,
        // so a spine picks its chest over a shoulder).
        let ends: Vec<Vec3> = match options.humanoid_only && humanoid {
            true => chain_ends(&globals, &roles, &children, index),
            false => children[index]
                .iter()
                .map(|&child| globals[child].transform_point3(Vec3::ZERO))
                .collect(),
        };
        let child_end = ends.into_iter().max_by(|a, b| {
            a.distance(origin)
                .partial_cmp(&b.distance(origin))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let weighted = bounds.as_ref().and_then(|b| b[index].as_ref());
        // Direction and length in the bone's own space.
        let (direction, length) = match child_end {
            Some(end) => {
                let local = inverse.transform_point3(end);
                let length = local.length();
                (
                    local.try_normalize().unwrap_or(Vec3::Y),
                    length.max(options.min_radius),
                )
            }
            None => {
                // A leaf: as long as the skin reaches, along the parent's direction.
                let parent_direction = joint
                    .parent
                    .map(|p| {
                        inverse.transform_vector3(origin - globals[p].transform_point3(Vec3::ZERO))
                    })
                    .and_then(|v| v.try_normalize())
                    .unwrap_or(Vec3::Y);
                let length = weighted
                    .map(|b| b.along_max(parent_direction))
                    .filter(|l| *l > options.min_radius)
                    .unwrap_or_else(|| {
                        joint
                            .parent
                            .map(|p| origin.distance(globals[p].transform_point3(Vec3::ZERO)) * 0.8)
                            .unwrap_or(options.min_radius * 4.0)
                    });
                (parent_direction, length)
            }
        };
        // How thick the limb is, and where the middle of it sits across the bone.
        let fitted = weighted
            .map(|b| b.across(direction, length))
            .filter(|(radius, _)| *radius > options.min_radius);
        let radius = fitted
            .map_or(length * options.radius_ratio, |(radius, _)| radius)
            .max(options.min_radius);
        let sideways = fitted.map_or(Vec3::ZERO, |(_, sideways)| sideways);
        let mut center = direction * (length * 0.5);
        let rotation = Quat::from_rotation_arc(Vec3::Y, direction);
        let shape = match role {
            Some(HumanoidBone::Head) => {
                let (middle, ball) = match weighted {
                    Some(bounds) => bounds.sphere(),
                    None => (center, (length * 0.5).max(radius)),
                };
                center = middle;
                RagdollShape::Sphere {
                    radius: ball.max(options.min_radius),
                }
            }
            Some(HumanoidBone::Hips | HumanoidBone::Spine | HumanoidBone::Chest) => {
                let (width, depth) = weighted
                    .map(|b| b.box_extents(direction))
                    .unwrap_or((radius * 1.6, radius));
                RagdollShape::Box {
                    half_extents: [
                        width.max(options.min_radius),
                        (length * 0.5).max(options.min_radius),
                        depth.max(options.min_radius),
                    ],
                }
            }
            _ => {
                // A limb's capsule is fitted to the limb, which is not centred on the bone: the
                // femur is at the front of the thigh and the humerus at the back of the arm.
                center += sideways;
                RagdollShape::Capsule {
                    half_height: (length * 0.5 - radius).max(0.0),
                    radius,
                }
            }
        };
        let (mass_share, joint_limits, drive) = match role {
            Some(role) => (role.mass_share(), role.limits(), role.drive()),
            None => (length * radius * radius, RagdollJointDesc::default(), 1.0),
        };
        let euler = rotation.to_euler(ackee_core::math::EulerRot::XYZ);
        bones.push((
            index,
            RagdollBoneDesc {
                bone: joint.name.clone(),
                shape,
                offset: center.to_array(),
                rotation: [
                    euler.0.to_degrees(),
                    euler.1.to_degrees(),
                    euler.2.to_degrees(),
                ],
                mass_share,
                joint: Some(joint_limits),
                drive,
            },
        ));
    }
    if bones.is_empty() {
        return None;
    }
    // Only one bone is the root: any other bone with no listed ancestor is joined to the
    // nearest listed joint instead of floating free.
    let listed: Vec<usize> = bones.iter().map(|(index, _)| *index).collect();
    let mut asset = RagdollAsset {
        total_mass: options.total_mass,
        bones: bones.into_iter().map(|(_, bone)| bone).collect(),
    };
    let mut root_seen = false;
    for (i, &index) in listed.iter().enumerate() {
        let has_parent = asset.parent_bone(skeleton, index).is_some();
        if !has_parent {
            if root_seen {
                // A second root: weld it under the first root.
                asset.bones[i].joint = Some(RagdollJointDesc {
                    swing1: 0.0,
                    swing2: 0.0,
                    twist: [0.0, 0.0],
                });
            } else {
                root_seen = true;
                asset.bones[i].joint = None;
            }
        }
    }
    let total: f32 = asset.bones.iter().map(|b| b.mass_share).sum();
    if total > 0.0 {
        for bone in &mut asset.bones {
            bone.mass_share /= total;
        }
    }
    Some(asset)
}

/// Where the bone at `index` could end: every joint below it that continues its chain, found
/// through the joints that play no role at all.
///
/// MakeHuman's rig puts a twist bone between the upper arm and the forearm, between the thigh
/// and the shin and under every other limb bone, and a twist bone plays no humanoid role of its
/// own -- it must not, or a clip retargeted onto the arm would be applied to it twice. Looking
/// only at a bone's **direct** children therefore found nothing that continued the chain, and
/// every limb bone on that rig was taken for the end of one. A leaf is sized along its parent's
/// direction and across it, so a thigh came out as a ball as wide as the whole leg is long
/// (186 mm of radius, against the 90 mm a thigh is), which is what pushed a skirt out into a
/// tutu and tore it at the hips. Its five-bone spine went the same way: `spine05` found only
/// `spine04` under it, which plays no role, and became a box a centimetre tall.
///
/// So the search walks **through** the joints that play no role and stops at the first joint
/// that plays one, on each branch. A branch that ends without one (a hand's fingers, a foot's
/// toes, a head's face muscles) contributes nothing, and the bone is sized as the leaf it is,
/// exactly as before.
fn chain_ends(
    globals: &[Mat4],
    roles: &[Option<HumanoidBone>],
    children: &[Vec<usize>],
    index: usize,
) -> Vec<Vec3> {
    let role = roles[index];
    let mut ends = Vec::new();
    let mut look_under = vec![index];
    while let Some(joint) = look_under.pop() {
        for &child in &children[joint] {
            match roles[child] {
                // A bone of its own: the end of this one where it continues the chain, and
                // the start of another (a clavicle off a spine) where it does not.
                Some(_) => {
                    if is_chain_child(role, roles[child]) {
                        ends.push(globals[child].transform_point3(Vec3::ZERO));
                    }
                }
                // A twist bone, a helper, a face muscle: look past it.
                None => look_under.push(child),
            }
        }
    }
    ends
}

/// Whether `child` continues `parent`'s bone (the chest continues the spine, not the arms).
fn is_chain_child(parent: Option<HumanoidBone>, child: Option<HumanoidBone>) -> bool {
    use HumanoidBone::*;
    match (parent, child) {
        (Some(Hips), Some(Spine | Chest)) => true,
        (Some(Spine), Some(Chest | Neck | Head)) => true,
        (Some(Chest), Some(Neck | Head)) => true,
        (Some(Neck), Some(Head)) => true,
        (Some(UpperArm(a)), Some(LowerArm(b))) => a == b,
        (Some(LowerArm(a)), Some(Hand(b))) => a == b,
        (Some(UpperLeg(a)), Some(LowerLeg(b))) => a == b,
        (Some(LowerLeg(a)), Some(Foot(b))) => a == b,
        (Some(_), _) => false,
        (None, _) => true,
    }
}

/// The vertices skinned mostly to one joint, in the joint's space.
#[derive(Debug, Clone)]
struct SkinBounds {
    points: Vec<Vec3>,
}

impl SkinBounds {
    /// How far the skin reaches along `direction` from the joint.
    fn along_max(&self, direction: Vec3) -> f32 {
        self.points
            .iter()
            .map(|p| p.dot(direction))
            .fold(0.0, f32::max)
    }

    /// The smallest capsule about the bone's own direction that holds the skin beside it: how
    /// thick it is, and where its axis sits across the bone.
    ///
    /// Two things it is not, and a skirt needed both.
    ///
    /// It is not "how far the furthest vertex lies from the bone's axis". A bone does not run
    /// down the middle of the flesh it carries -- the femur is at the front of the thigh, with
    /// the buttock 116 mm behind it -- so measuring from the axis gives a radius half as big
    /// again as the leg, and a capsule is round, so that radius applies **sideways too**. The
    /// leg comes out wider than the hip above it, which is wide enough to fill a skirt and push
    /// its hem out into a tutu. Half the *width* of the skin is what the limb is thick, and the
    /// middle of that width is where its axis should be; moved there, the capsule covers the
    /// front of the thigh and the buttock alike without being fat in either direction.
    ///
    /// It is not the mean of the two axes either, tempting as that is for a round shape over a
    /// limb that is not round. A capsule thinner than the body somewhere is a capsule the cloth
    /// falls through, and a garment is drawn where the body is not: the wider of the two is the
    /// one that keeps the skin inside, and once the axis is in the right place the narrow
    /// direction costs a centimetre of looseness rather than a tutu.
    fn across(&self, direction: Vec3, length: f32) -> (f32, Vec3) {
        let points = self.beside(direction, Some(length));
        let side = direction.any_orthonormal_vector();
        let front = direction.cross(side);
        let span = |axis: Vec3| {
            let (mut low, mut high) = (f32::MAX, f32::MIN);
            for point in &points {
                low = low.min(point.dot(axis));
                high = high.max(point.dot(axis));
            }
            match low <= high {
                true => ((high - low) * 0.5, (high + low) * 0.5),
                false => (0.0, 0.0),
            }
        };
        let ((wide, middle), (deep, centre)) = (span(side), span(front));
        (wide.max(deep), side * middle + front * centre)
    }

    /// The skin beside the bone -- between its joint and the joint below it -- or all of the
    /// bucket where a span keeps nothing.
    ///
    /// A joint's bucket holds every vertex the mesh weights to it more than to anything else,
    /// and off the end of a bone that is somebody else's skin: the neck's runs up into the jaw,
    /// and measuring a neck against a chin makes it 96 mm thick where it is 70. A bone is as
    /// thick as the skin between it and the joint below it; the shapes on either side cover the
    /// rest. A leaf has no span, and is measured over the whole of its bucket as it always was.
    fn beside(&self, direction: Vec3, span: Option<f32>) -> Vec<Vec3> {
        let Some(length) = span else {
            return self.points.clone();
        };
        let kept: Vec<Vec3> = self
            .points
            .iter()
            .copied()
            .filter(|p| {
                let along = p.dot(direction);
                along >= 0.0 && along <= length
            })
            .collect();
        match kept.is_empty() {
            true => self.points.clone(),
            false => kept,
        }
    }

    /// How far the skin reaches from the bone's own axis on each of the two axes across it, the
    /// wider first. A box is placed on the joint and has the corners to reach what a capsule
    /// cannot, so a torso is measured this way and a limb by [`SkinBounds::across`].
    fn cross_extents(&self, direction: Vec3, span: Option<f32>) -> (f32, f32) {
        let points = self.beside(direction, span);
        let side = direction.any_orthonormal_vector();
        let front = direction.cross(side);
        let extent = |axis: Vec3| {
            points
                .iter()
                .map(|p| p.dot(axis).abs())
                .fold(0.0f32, f32::max)
        };
        let (a, b) = (extent(side), extent(front));
        (a.max(b), a.min(b))
    }

    /// The smallest sphere about the middle of the skin's own bounds that holds all of it.
    ///
    /// A head is the one bone whose shape is not a bone: it is a ball on the end of a neck,
    /// sitting well forward of and above the joint it hangs from. Sizing it the way every other
    /// bone is sized -- along the parent's direction and across it -- measures the back of the
    /// skull against the axis through the neck and comes out half as big again as the head is,
    /// which is a ragdoll that cannot lie on its side and, far worse, a collider that holds the
    /// character's own hair a finger's width off her scalp.
    fn sphere(&self) -> (Vec3, f32) {
        let mut low = Vec3::splat(f32::MAX);
        let mut high = Vec3::splat(f32::MIN);
        for point in &self.points {
            low = low.min(*point);
            high = high.max(*point);
        }
        let centre = (low + high) * 0.5;
        let radius = self
            .points
            .iter()
            .map(|point| point.distance(centre))
            .fold(0.0, f32::max);
        (centre, radius)
    }

    /// Half extents across the bone: sideways (the wider one) and front to back. A torso is
    /// measured over the whole of its skin: unlike a limb it is what its shoulders and its hips
    /// are as wide as, and a box has the corners to say so.
    fn box_extents(&self, direction: Vec3) -> (f32, f32) {
        self.cross_extents(direction, None)
    }
}

fn skin_bounds(mesh: &MeshData, globals: &[Mat4], counted_on: &[usize]) -> Vec<Option<SkinBounds>> {
    let mut points: Vec<Vec<Vec3>> = vec![Vec::new(); counted_on.len()];
    if mesh.joints.len() != mesh.positions.len() || mesh.weights.len() != mesh.positions.len() {
        return vec![None; counted_on.len()];
    }
    for ((position, joints), weights) in mesh.positions.iter().zip(&mesh.joints).zip(&mesh.weights)
    {
        let Some((slot, _)) = weights
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        else {
            continue;
        };
        if weights[slot] <= 0.0 {
            continue;
        }
        let Some(&joint) = counted_on.get(usize::from(joints[slot])) else {
            continue;
        };
        if let Some(bucket) = points.get_mut(joint) {
            let local = globals[joint]
                .inverse()
                .transform_point3(Vec3::from(*position));
            bucket.push(local);
        }
    }
    points
        .into_iter()
        .map(|points| (!points.is_empty()).then_some(SkinBounds { points }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_map_to_roles_under_every_scheme() {
        use HumanoidBone::*;
        let cases = [
            ("mixamorig:Hips", Some(Hips)),
            ("mixamorig:LeftForeArm", Some(LowerArm(Side::Left))),
            ("mixamorig:RightUpLeg", Some(UpperLeg(Side::Right))),
            ("mixamorig:Spine2", Some(Chest)),
            ("mixamorig:LeftHandIndex1", None),
            ("pelvis", Some(Hips)),
            ("spine_01", Some(Spine)),
            ("spine_03", Some(Chest)),
            ("lowerarm_l", Some(LowerArm(Side::Left))),
            ("calf_r", Some(LowerLeg(Side::Right))),
            ("upperarm_twist_01_l", None),
            ("J_Bip_C_Hips", Some(Hips)),
            ("J_Bip_L_UpperArm", Some(UpperArm(Side::Left))),
            ("J_Bip_R_LowerLeg", Some(LowerLeg(Side::Right))),
            ("leftUpperLeg", Some(UpperLeg(Side::Left))),
            ("upperChest", Some(Chest)),
            ("thigh.L", Some(UpperLeg(Side::Left))),
            ("shin.R", Some(LowerLeg(Side::Right))),
            ("forearm.L", Some(LowerArm(Side::Left))),
            ("upper_arm.R", Some(UpperArm(Side::Right))),
            ("head", Some(Head)),
            ("neck_01", Some(Neck)),
            ("prop", None),
            ("thigh", None),
        ];
        for (name, expected) in cases {
            assert_eq!(HumanoidBone::from_name(name), expected, "{name}");
        }
    }

    /// A leg with a twist bone in the middle of it, and skin on it: a thigh from the hip to the
    /// knee, 80 mm wide sideways and 160 mm front to back, with the bone up against its front
    /// face the way a femur is.
    ///
    /// The arm is there so that the rig is recognised as MakeHuman's at all: `spine05`,
    /// `upperarm01.L` and `root` together are what [`is_makehuman`] asks for, and without them
    /// `upperleg02.L` reads as a second thigh under the usual rules rather than as the twist
    /// bone it is.
    fn twisted_leg() -> (Skeleton, MeshData) {
        use ackee_asset::animation::{Joint, JointPose};
        let bones: [(&str, Option<usize>, Vec3); 9] = [
            ("root", None, Vec3::new(0.0, 0.95, 0.0)),
            ("spine05", Some(0), Vec3::new(0.0, 0.10, 0.0)),
            ("spine03", Some(1), Vec3::new(0.0, 0.20, 0.0)),
            ("clavicle.L", Some(2), Vec3::new(-0.05, 0.15, 0.0)),
            ("upperarm01.L", Some(3), Vec3::new(-0.10, 0.0, 0.0)),
            ("pelvis.L", Some(0), Vec3::new(-0.06, 0.0, 0.0)),
            ("upperleg01.L", Some(5), Vec3::new(-0.05, -0.02, 0.0)),
            ("upperleg02.L", Some(6), Vec3::new(0.0, -0.10, 0.0)),
            ("lowerleg01.L", Some(7), Vec3::new(0.0, -0.32, 0.0)),
        ];
        let mut positions: Vec<Vec3> = Vec::new();
        let joints = bones
            .iter()
            .map(|(name, parent, offset)| {
                positions.push(parent.map_or(Vec3::ZERO, |p: usize| positions[p]) + *offset);
                Joint {
                    name: (*name).into(),
                    parent: *parent,
                    rest: JointPose {
                        translation: *offset,
                        ..Default::default()
                    },
                }
            })
            .collect();
        let mut skeleton = Skeleton {
            joints,
            inverse_bind: Vec::new(),
            root: Mat4::IDENTITY,
        };
        skeleton.inverse_bind = skeleton
            .global_poses(&skeleton.rest_pose())
            .iter()
            .map(Mat4::inverse)
            .collect();

        // The thigh's skin, weighted to the thigh above the twist bone and to the twist bone
        // below it, as a rig with a twist bone weights it. The bone runs down its front face.
        let thigh = positions[6];
        let mut mesh = MeshData::default();
        for step in 0..=8 {
            let down = step as f32 / 8.0 * 0.42;
            for corner in [(-0.04, -0.03), (0.04, -0.03), (-0.04, 0.13), (0.04, 0.13)] {
                mesh.positions
                    .push((thigh + Vec3::new(corner.0, -down, corner.1)).to_array());
                let joint = if down < 0.10 { 6u16 } else { 7 };
                mesh.joints.push([joint, 0, 0, 0]);
                mesh.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
        }
        mesh.indices = (0..(mesh.positions.len() as u32 - 2))
            .flat_map(|i| [i, i + 1, i + 2])
            .collect();
        (skeleton, mesh)
    }

    /// A rig with twist bones gets limbs, not beach balls.
    ///
    /// Every limb bone of MakeHuman's rig has a twist bone under it, and a twist bone plays no
    /// humanoid role -- it must not, or a clip retargeted onto the arm would be applied to it
    /// twice. Looking only at a bone's direct children therefore found nothing that continued
    /// the chain, and every limb was taken for the end of one: a thigh came out as a sphere
    /// 186 mm in radius, wider than the hip above it, which held a skirt out in a tutu.
    #[test]
    fn a_limb_with_a_twist_bone_under_it_is_still_a_limb() {
        let (skeleton, mesh) = twisted_leg();
        let asset = generate(&skeleton, Some(&mesh), &GenerateOptions::default()).unwrap();
        let thigh = asset
            .bones
            .iter()
            .find(|bone| bone.bone == "upperleg01.L")
            .expect("the thigh gets a body");
        let RagdollShape::Capsule {
            half_height,
            radius,
        } = thigh.shape
        else {
            panic!("a thigh is a capsule: {:?}", thigh.shape);
        };
        // The bone runs 0.42 m from the hip to the knee, through the twist bone in the middle.
        assert!(
            (half_height + radius - 0.21).abs() < 0.01,
            "it reaches the knee: {half_height} + {radius}",
        );
        // And it is as thick as the leg -- 160 mm front to back is the widest of it -- rather
        // than as far as the furthest of the leg lies from the femur, which is 130 mm from a
        // bone up against the front face and would be a leg 260 mm wide.
        assert!(
            (radius - 0.08).abs() < 0.005,
            "and as thick as the leg: {radius}",
        );
        // Sat on the leg rather than on the bone: the axis is 50 mm back from the femur, which
        // is the middle of the 160 mm the thigh is deep.
        assert!(
            (Vec3::from(thigh.offset).z - 0.05).abs() < 0.005,
            "and centred on the flesh: {:?}",
            thigh.offset,
        );
        // The twist bone itself gets no body, or the leg would have two.
        assert!(
            !asset.bones.iter().any(|bone| bone.bone == "upperleg02.L"),
            "the twist bone gets no body of its own",
        );
    }
}

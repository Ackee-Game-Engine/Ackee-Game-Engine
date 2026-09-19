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
    let bounds = mesh.map(|mesh| skin_bounds(skeleton, mesh, &globals));

    let mut bones = Vec::new();
    for (index, joint) in skeleton.joints.iter().enumerate() {
        let role = roles[index];
        if options.humanoid_only && humanoid && role.is_none() {
            continue;
        }
        let global = globals[index];
        let inverse = global.inverse();
        let origin = global.transform_point3(Vec3::ZERO);
        // The bone runs from its joint to the child that continues the chain (the farthest
        // child, so a spine picks its chest over a shoulder).
        let child_end = skeleton
            .joints
            .iter()
            .enumerate()
            .filter(|(_, j)| j.parent == Some(index))
            .filter(|(child, _)| {
                !options.humanoid_only || !humanoid || is_chain_child(role, roles[*child])
            })
            .map(|(child, _)| globals[child].transform_point3(Vec3::ZERO))
            .max_by(|a, b| {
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
        let radius = weighted
            .map(|b| b.across(direction))
            .filter(|r| *r > options.min_radius)
            .unwrap_or(length * options.radius_ratio)
            .max(options.min_radius);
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
            _ => RagdollShape::Capsule {
                half_height: (length * 0.5 - radius).max(0.0),
                radius,
            },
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

    /// The largest distance from the bone's axis.
    fn across(&self, direction: Vec3) -> f32 {
        self.points
            .iter()
            .map(|p| (*p - direction * p.dot(direction)).length())
            .fold(0.0, f32::max)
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

    /// Half extents across the bone: sideways (the wider one) and front to back.
    fn box_extents(&self, direction: Vec3) -> (f32, f32) {
        let side = direction.any_orthonormal_vector();
        let front = direction.cross(side);
        let extent = |axis: Vec3| {
            self.points
                .iter()
                .map(|p| p.dot(axis).abs())
                .fold(0.0, f32::max)
        };
        let (a, b) = (extent(side), extent(front));
        (a.max(b), a.min(b))
    }
}

fn skin_bounds(skeleton: &Skeleton, mesh: &MeshData, globals: &[Mat4]) -> Vec<Option<SkinBounds>> {
    let mut points: Vec<Vec<Vec3>> = vec![Vec::new(); skeleton.joints.len()];
    if mesh.joints.len() != mesh.positions.len() || mesh.weights.len() != mesh.positions.len() {
        return vec![None; skeleton.joints.len()];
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
        let joint = usize::from(joints[slot]);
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
}

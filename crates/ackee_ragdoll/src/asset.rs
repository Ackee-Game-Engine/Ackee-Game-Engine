//! The ragdoll asset (`*.ragdoll.ron`): for each bone that gets a body, its shape, where the
//! shape sits on the bone, its share of the total mass, the joint to its parent bone, and how
//! hard its motor drives it.

use std::path::Path;

use ackee_asset::animation::Skeleton;
use ackee_scene::format::SceneError;
use serde::{Deserialize, Serialize};

/// A ragdoll file. Bones not listed have no body and keep animating relative to the nearest
/// listed ancestor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RagdollAsset {
    /// Kilograms, shared out by each bone's `mass_share`.
    pub total_mass: f32,
    pub bones: Vec<RagdollBoneDesc>,
}

impl Default for RagdollAsset {
    fn default() -> Self {
        Self {
            total_mass: 70.0,
            bones: Vec::new(),
        }
    }
}

/// One bone's body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RagdollBoneDesc {
    /// The skeleton joint's name.
    pub bone: String,
    pub shape: RagdollShape,
    /// The shape's center in the bone's space (meters).
    pub offset: [f32; 3],
    /// The shape's rotation in the bone's space: XYZ Euler angles in degrees.
    pub rotation: [f32; 3],
    /// This bone's fraction of the total mass (the shares are normalized).
    pub mass_share: f32,
    /// The joint to the parent bone. The root bone has none; any other bone without one is
    /// welded to its parent.
    pub joint: Option<RagdollJointDesc>,
    /// Motor strength in powered mode, relative to the ragdoll's `strength`.
    pub drive: f32,
}

impl Default for RagdollBoneDesc {
    fn default() -> Self {
        Self {
            bone: String::new(),
            shape: RagdollShape::Capsule {
                half_height: 0.1,
                radius: 0.05,
            },
            offset: [0.0; 3],
            rotation: [0.0; 3],
            mass_share: 1.0,
            joint: None,
            drive: 1.0,
        }
    }
}

/// A bone's collision shape. Capsules run along the shape's Y axis.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum RagdollShape {
    Capsule { half_height: f32, radius: f32 },
    Box { half_extents: [f32; 3] },
    Sphere { radius: f32 },
}

impl RagdollShape {
    pub fn to_shape_desc(self) -> ackee_scene::format::ShapeDesc {
        use ackee_scene::format::ShapeDesc;
        match self {
            Self::Capsule {
                half_height,
                radius,
            } => ShapeDesc::Capsule {
                half_height,
                radius,
            },
            Self::Box { half_extents } => ShapeDesc::Cuboid { half_extents },
            Self::Sphere { radius } => ShapeDesc::Ball { radius },
        }
    }

    /// The lowest point (world Y) of the shape centered at `center` with world rotation
    /// `rotation`.
    pub fn bottom(self, center: ackee_core::math::Vec3, rotation: ackee_core::math::Quat) -> f32 {
        use ackee_core::math::Vec3;
        match self {
            Self::Capsule {
                half_height,
                radius,
            } => {
                let axis = rotation * Vec3::Y;
                center.y - axis.y.abs() * half_height - radius
            }
            Self::Box { half_extents } => {
                let reach = |axis: Vec3, half: f32| (rotation * axis).y.abs() * half;
                center.y
                    - reach(Vec3::X, half_extents[0])
                    - reach(Vec3::Y, half_extents[1])
                    - reach(Vec3::Z, half_extents[2])
            }
            Self::Sphere { radius } => center.y - radius,
        }
    }

    /// How far the shape reaches from its center along any axis, at most.
    pub fn extent(self) -> f32 {
        match self {
            Self::Capsule {
                half_height,
                radius,
            } => half_height + radius,
            Self::Box { half_extents } => half_extents.iter().copied().fold(0.0, f32::max),
            Self::Sphere { radius } => radius,
        }
    }
}

/// A ball joint from a bone to its parent bone, with limits in degrees. The joint's X axis
/// runs along the bone (twist); Y and Z are the two swing axes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RagdollJointDesc {
    /// Swing about the joint's Y axis, either way.
    pub swing1: f32,
    /// Swing about the joint's Z axis, either way.
    pub swing2: f32,
    /// Twist about the bone, `[min, max]`.
    pub twist: [f32; 2],
}

impl Default for RagdollJointDesc {
    fn default() -> Self {
        Self {
            swing1: 45.0,
            swing2: 45.0,
            twist: [-30.0, 30.0],
        }
    }
}

impl RagdollAsset {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    /// The file's text.
    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::new().depth_limit(4))
            .expect("ragdoll assets serialize")
    }

    /// The bone with this name.
    pub fn bone(&self, name: &str) -> Option<&RagdollBoneDesc> {
        self.bones.iter().find(|b| b.bone == name)
    }

    /// Checks the asset against a skeleton: every bone names a joint once, shares and
    /// shapes are positive, and exactly one bone is the root (has no listed ancestor).
    pub fn validate(&self, skeleton: &Skeleton) -> Result<(), String> {
        if self.bones.is_empty() {
            return Err("a ragdoll needs at least one bone".into());
        }
        if self.total_mass <= 0.0 || self.total_mass.is_nan() {
            return Err("total_mass must be positive".into());
        }
        let mut roots = 0;
        for (i, bone) in self.bones.iter().enumerate() {
            let Some(joint) = skeleton.joint_index(&bone.bone) else {
                return Err(format!("the skeleton has no joint named `{}`", bone.bone));
            };
            if self.bones[..i].iter().any(|b| b.bone == bone.bone) {
                return Err(format!("bone `{}` is listed twice", bone.bone));
            }
            if bone.mass_share <= 0.0 || bone.mass_share.is_nan() {
                return Err(format!("bone `{}` needs a positive mass_share", bone.bone));
            }
            let positive = match bone.shape {
                RagdollShape::Capsule {
                    half_height,
                    radius,
                } => half_height >= 0.0 && radius > 0.0,
                RagdollShape::Box { half_extents } => half_extents.iter().all(|x| *x > 0.0),
                RagdollShape::Sphere { radius } => radius > 0.0,
            };
            if !positive {
                return Err(format!("bone `{}` has a degenerate shape", bone.bone));
            }
            if self.parent_bone(skeleton, joint).is_none() {
                roots += 1;
            }
        }
        if roots != 1 {
            return Err(format!(
                "a ragdoll needs exactly one root bone (a bone with no listed ancestor); this one has {roots}"
            ));
        }
        Ok(())
    }

    /// The index into `bones` of the nearest listed ancestor of a skeleton joint.
    pub fn parent_bone(&self, skeleton: &Skeleton, joint: usize) -> Option<usize> {
        let mut current = skeleton.joints.get(joint)?.parent;
        for _ in 0..skeleton.joints.len() {
            let ancestor = current?;
            let name = &skeleton.joints.get(ancestor)?.name;
            if let Some(index) = self.bones.iter().position(|b| &b.bone == name) {
                return Some(index);
            }
            current = skeleton.joints[ancestor].parent;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::{Joint, JointPose};

    fn chain() -> Skeleton {
        let joint = |name: &str, parent| Joint {
            name: name.into(),
            parent,
            rest: JointPose::default(),
        };
        Skeleton {
            joints: vec![
                joint("hips", None),
                joint("spine", Some(0)),
                joint("head", Some(1)),
            ],
            inverse_bind: vec![],
            root: ackee_core::math::Mat4::IDENTITY,
        }
    }

    #[test]
    fn round_trips_and_validates() {
        let asset = RagdollAsset {
            total_mass: 60.0,
            bones: vec![
                RagdollBoneDesc {
                    bone: "hips".into(),
                    shape: RagdollShape::Box {
                        half_extents: [0.1, 0.1, 0.1],
                    },
                    mass_share: 0.5,
                    ..Default::default()
                },
                RagdollBoneDesc {
                    bone: "head".into(),
                    shape: RagdollShape::Sphere { radius: 0.1 },
                    joint: Some(RagdollJointDesc::default()),
                    mass_share: 0.5,
                    ..Default::default()
                },
            ],
        };
        let text = asset.to_ron();
        let parsed = RagdollAsset::parse(&text, Path::new("x.ragdoll.ron")).unwrap();
        assert_eq!(parsed, asset);
        let skeleton = chain();
        assert_eq!(asset.validate(&skeleton), Ok(()));
        // The head's parent bone is the hips (the spine has no body).
        assert_eq!(asset.parent_bone(&skeleton, 2), Some(0));
        assert_eq!(asset.parent_bone(&skeleton, 0), None);

        let mut two_roots = asset.clone();
        two_roots.bones.push(RagdollBoneDesc {
            bone: "spine".into(),
            ..Default::default()
        });
        assert!(
            two_roots.validate(&skeleton).is_ok(),
            "the spine is under the hips"
        );
        let mut unknown = asset.clone();
        unknown.bones[1].bone = "tail".into();
        assert!(unknown.validate(&skeleton).unwrap_err().contains("tail"));
        let mut flat = asset.clone();
        flat.bones[1].shape = RagdollShape::Sphere { radius: 0.0 };
        assert!(flat.validate(&skeleton).unwrap_err().contains("degenerate"));
        assert!(RagdollAsset::default().validate(&skeleton).is_err());
    }
}

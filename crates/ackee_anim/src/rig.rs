//! Rigs (`*.rig.ron`): which chains of a skeleton the solvers in [`crate::ik`] work on, and
//! the state they keep while a character is alive.
//!
//! The asset names joints; [`Rig::new`] resolves them against a skeleton once, and
//! [`Rig::apply`] runs every solver that has something to do this tick, in a fixed order:
//! the pelvis drops, the look-ats turn, the reach chains lean, the limbs reach their targets
//! and the springs swing. The limbs come after everything that moves a shoulder or a hip, so
//! a hand stays on its handle while the chest turns to look. Gameplay sets targets by name
//! (`left_arm`, `head`); foot placement sets the legs' targets itself from the ground it
//! finds. A character whose file names no rig gets [`RigAsset::detect`]'s: both arms and
//! legs, the head and the eyes, found by the roles its joints play.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::animation::{JointPose, Skeleton};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::humanoid::{HumanoidRole, Side};
use crate::ik::{self, LookAtJoint, ModelPose, SpringChain, TwoBoneChain};
use crate::retarget::RetargetProfile;

/// The suffix of a rig file.
pub const RIG_SUFFIX: &str = ".rig.ron";

/// An arm or a leg.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimbDesc {
    pub name: String,
    pub root: String,
    pub mid: String,
    pub end: String,
    /// The direction the middle joint bends towards, in the character's space: forwards
    /// (-Z) for a knee, backwards for an elbow.
    pub pole: [f32; 3],
}

/// A leg that plants its foot on the ground.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FootDesc {
    /// The name of the leg's limb.
    pub limb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toes: Option<String>,
    /// How far the ankle joint sits above the sole, metres.
    #[serde(default = "default_ankle_height")]
    pub ankle_height: f32,
    /// The furthest above or below the animated height the foot looks for ground.
    #[serde(default = "default_max_step")]
    pub max_step: f32,
    /// The steepest slope the foot tilts to, radians.
    #[serde(default = "default_max_slope")]
    pub max_slope: f32,
}

fn default_ankle_height() -> f32 {
    0.08
}
fn default_max_step() -> f32 {
    0.35
}
fn default_max_slope() -> f32 {
    0.7
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookAtLinkDesc {
    pub joint: String,
    pub share: f32,
    /// Radians.
    pub limit: f32,
}

/// A chain that turns to face a target: chest, neck and head; or one eye.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookAtDesc {
    pub name: String,
    pub joints: Vec<LookAtLinkDesc>,
    /// The last joint's forward axis, in the character's space at rest.
    #[serde(default = "forwards")]
    pub forward: [f32; 3],
}

fn forwards() -> [f32; 3] {
    [0.0, 0.0, -1.0]
}

/// A chain that leans to reach a target (FABRIK).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReachDesc {
    pub name: String,
    /// From the base to the tip, each the parent of the next.
    pub joints: Vec<String>,
    #[serde(default = "default_iterations")]
    pub iterations: usize,
}

fn default_iterations() -> usize {
    16
}

/// A chain that swings: hair tails, accessories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringDesc {
    pub name: String,
    pub joints: Vec<String>,
    #[serde(default = "default_stiffness")]
    pub stiffness: f32,
    #[serde(default = "default_damping")]
    pub damping: f32,
    #[serde(default = "default_gravity")]
    pub gravity: [f32; 3],
}

fn default_stiffness() -> f32 {
    0.08
}
fn default_damping() -> f32 {
    0.1
}
fn default_gravity() -> [f32; 3] {
    [0.0, -9.81, 0.0]
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RigAsset {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limbs: Vec<LimbDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub feet: Vec<FootDesc>,
    /// The joint that drops when a foot cannot reach its ground.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pelvis: Option<String>,
    /// The furthest it drops, metres.
    pub pelvis_max_drop: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub look_at: Vec<LookAtDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reach: Vec<ReachDesc>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub springs: Vec<SpringDesc>,
}

impl RigAsset {
    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("rigs always serialize")
    }

    /// The rig a humanoid's joint names suggest: `left_arm`, `right_arm`, `left_leg` and
    /// `right_leg` (the legs with feet), a `head` look-at through chest and neck, and an
    /// eye look-at each.
    pub fn detect(skeleton: &Skeleton) -> Self {
        let profile = RetargetProfile::detect(skeleton);
        let joint = |role: HumanoidRole| profile.roles.get(&role.to_string()).cloned();
        let mut rig = Self {
            pelvis: joint(HumanoidRole::Hips),
            pelvis_max_drop: 0.25,
            ..Default::default()
        };
        for (side, label) in [(Side::Left, "left"), (Side::Right, "right")] {
            if let (Some(root), Some(mid), Some(end)) = (
                joint(HumanoidRole::UpperArm(side)),
                joint(HumanoidRole::LowerArm(side)),
                joint(HumanoidRole::Hand(side)),
            ) {
                rig.limbs.push(LimbDesc {
                    name: format!("{label}_arm"),
                    root,
                    mid,
                    end,
                    pole: [0.0, -0.3, 1.0],
                });
            }
            if let (Some(root), Some(mid), Some(end)) = (
                joint(HumanoidRole::UpperLeg(side)),
                joint(HumanoidRole::LowerLeg(side)),
                joint(HumanoidRole::Foot(side)),
            ) {
                rig.limbs.push(LimbDesc {
                    name: format!("{label}_leg"),
                    root,
                    mid,
                    end,
                    pole: [0.0, 0.0, -1.0],
                });
                rig.feet.push(FootDesc {
                    limb: format!("{label}_leg"),
                    toes: joint(HumanoidRole::Toes(side)),
                    ankle_height: default_ankle_height(),
                    max_step: default_max_step(),
                    max_slope: default_max_slope(),
                });
            }
            if let Some(eye) = joint(HumanoidRole::Eye(side)) {
                rig.look_at.push(LookAtDesc {
                    name: format!("{label}_eye"),
                    joints: vec![LookAtLinkDesc {
                        joint: eye,
                        share: 1.0,
                        limit: 0.6,
                    }],
                    forward: forwards(),
                });
            }
        }
        let head: Vec<LookAtLinkDesc> = [
            (HumanoidRole::UpperChest, 0.15, 0.25),
            (HumanoidRole::Neck, 0.4, 0.5),
            (HumanoidRole::Head, 1.0, 0.7),
        ]
        .into_iter()
        .filter_map(|(role, share, limit)| {
            Some(LookAtLinkDesc {
                joint: joint(role)?,
                share,
                limit,
            })
        })
        .collect();
        if head
            .iter()
            .any(|link| Some(&link.joint) == joint(HumanoidRole::Head).as_ref())
        {
            rig.look_at.insert(
                0,
                LookAtDesc {
                    name: "head".into(),
                    joints: head,
                    forward: forwards(),
                },
            );
        }
        rig
    }
}

/// Where a limb's end should be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IkTarget {
    /// In the character's model space.
    pub position: Vec3,
    /// The end joint's model-space rotation, if the target sets it.
    pub rotation: Option<Quat>,
    pub weight: f32,
}

struct Limb {
    chain: TwoBoneChain,
    pole: Vec3,
}

struct LookAt {
    links: Vec<LookAtJoint>,
    forward: Vec3,
}

/// A foot's chain, for the engine's foot placement to read.
#[derive(Debug, Clone, PartialEq)]
pub struct Foot {
    pub limb: String,
    pub ankle: usize,
    pub toes: Option<usize>,
    pub ankle_height: f32,
    pub max_step: f32,
    pub max_slope: f32,
}

/// A rig resolved against a skeleton, with its targets and its springs' motion.
pub struct Rig {
    limbs: BTreeMap<String, Limb>,
    look_ats: BTreeMap<String, LookAt>,
    reaches: BTreeMap<String, (Vec<usize>, usize)>,
    springs: Vec<SpringChain>,
    pub feet: Vec<Foot>,
    pub pelvis: Option<usize>,
    pub pelvis_max_drop: f32,
    /// Limb and reach targets by chain name. Set each tick or left standing; a weight of
    /// zero (or removing the entry) releases the chain.
    pub targets: BTreeMap<String, IkTarget>,
    /// Look-at targets by chain name: a model-space point and a weight.
    pub look_targets: BTreeMap<String, (Vec3, f32)>,
    /// How far the pelvis is lowered this tick, metres (zero or negative).
    pub pelvis_offset: f32,
}

impl std::fmt::Debug for Rig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rig")
            .field("limbs", &self.limbs.keys().collect::<Vec<_>>())
            .field("look_ats", &self.look_ats.keys().collect::<Vec<_>>())
            .field("targets", &self.targets)
            .finish_non_exhaustive()
    }
}

impl Rig {
    /// Resolves `asset` against `skeleton`. A chain that names a joint the skeleton lacks is
    /// an error that says which, because a rig that silently does nothing is a long hunt.
    pub fn new(asset: &RigAsset, skeleton: &Skeleton) -> Result<Self, String> {
        let find = |chain: &str, joint: &str| {
            skeleton.joint_index(joint).ok_or_else(|| {
                format!("rig chain `{chain}` names a joint `{joint}` the skeleton does not have")
            })
        };
        let mut limbs = BTreeMap::new();
        for limb in &asset.limbs {
            let chain = TwoBoneChain {
                root: find(&limb.name, &limb.root)?,
                mid: find(&limb.name, &limb.mid)?,
                end: find(&limb.name, &limb.end)?,
            };
            // Descendant rather than child: a rig that came with an asset library puts twist
            // bones between the shoulder and the elbow, and a limb whose three joints had to
            // be adjacent would refuse every one of them. The solver never needed adjacency —
            // it reads the three joints' model-space positions and writes back model-space
            // rotations, so whatever sits between them comes along with its own local rotation
            // untouched, which is what a twist bone is for.
            if !skeleton.is_below(chain.mid, chain.root) || !skeleton.is_below(chain.end, chain.mid)
            {
                return Err(format!(
                    "rig limb `{}`: `{}`, `{}` and `{}` must be a chain, each under the last",
                    limb.name, limb.root, limb.mid, limb.end
                ));
            }
            limbs.insert(
                limb.name.clone(),
                Limb {
                    chain,
                    pole: Vec3::from(limb.pole),
                },
            );
        }
        let mut feet = Vec::new();
        for foot in &asset.feet {
            let limb = limbs.get(&foot.limb).ok_or_else(|| {
                format!("a foot names a limb `{}` the rig does not have", foot.limb)
            })?;
            feet.push(Foot {
                limb: foot.limb.clone(),
                ankle: limb.chain.end,
                toes: foot
                    .toes
                    .as_deref()
                    .map(|t| find(&foot.limb, t))
                    .transpose()?,
                ankle_height: foot.ankle_height,
                max_step: foot.max_step,
                max_slope: foot.max_slope,
            });
        }
        let mut look_ats = BTreeMap::new();
        for chain in &asset.look_at {
            let links = chain
                .joints
                .iter()
                .map(|link| {
                    Ok(LookAtJoint {
                        joint: find(&chain.name, &link.joint)?,
                        share: link.share,
                        limit: link.limit,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            // The forward axis is given in model space at rest; the solver wants it in the
            // last joint's own space.
            let rest = ModelPose::new(skeleton, &skeleton.rest_pose());
            let forward = links.last().map_or(Vec3::NEG_Z, |last| {
                rest.rotations[last.joint].inverse() * Vec3::from(chain.forward)
            });
            look_ats.insert(chain.name.clone(), LookAt { links, forward });
        }
        let mut reaches = BTreeMap::new();
        for chain in &asset.reach {
            let joints = chain
                .joints
                .iter()
                .map(|joint| find(&chain.name, joint))
                .collect::<Result<Vec<_>, String>>()?;
            reaches.insert(chain.name.clone(), (joints, chain.iterations));
        }
        let mut springs = Vec::new();
        for chain in &asset.springs {
            let joints = chain
                .joints
                .iter()
                .map(|joint| find(&chain.name, joint))
                .collect::<Result<Vec<_>, String>>()?;
            springs.push(SpringChain::new(
                joints,
                chain.stiffness,
                chain.damping,
                Vec3::from(chain.gravity),
            ));
        }
        Ok(Self {
            limbs,
            look_ats,
            reaches,
            springs,
            feet,
            pelvis: asset
                .pelvis
                .as_deref()
                .map(|joint| find("pelvis", joint))
                .transpose()?,
            pelvis_max_drop: asset.pelvis_max_drop,
            targets: BTreeMap::new(),
            look_targets: BTreeMap::new(),
            pelvis_offset: 0.0,
        })
    }

    /// Whether the rig has a limb, a reach chain or a look-at chain of this name.
    pub fn has_chain(&self, name: &str) -> bool {
        self.limbs.contains_key(name)
            || self.reaches.contains_key(name)
            || self.look_ats.contains_key(name)
    }

    /// Whether anything would change a pose this tick.
    pub fn is_active(&self) -> bool {
        self.pelvis_offset != 0.0
            || !self.springs.is_empty()
            || self.targets.values().any(|t| t.weight > 0.0)
            || self.look_targets.values().any(|(_, weight)| *weight > 0.0)
    }

    /// Forgets the springs' motion (after a teleport).
    pub fn reset(&mut self) {
        self.springs.iter_mut().for_each(SpringChain::reset);
    }

    /// Corrects `pose` for this tick. `world` places the character (the springs live in
    /// world space); `delta` is the tick.
    pub fn apply(&mut self, skeleton: &Skeleton, pose: &mut [JointPose], world: Mat4, delta: f32) {
        if let Some(pelvis) = self.pelvis
            && self.pelvis_offset != 0.0
        {
            // Model-space down, in the pelvis' parent's space.
            let model = ModelPose::new(skeleton, pose);
            let parent = skeleton.joints[pelvis].parent.map_or_else(
                || skeleton.root.to_scale_rotation_translation().1,
                |p| model.rotations[p],
            );
            let drop = self.pelvis_offset.clamp(-self.pelvis_max_drop.abs(), 0.0);
            pose[pelvis].translation += parent.inverse() * Vec3::new(0.0, drop, 0.0);
        }
        for (name, &(target, weight)) in &self.look_targets {
            if let Some(chain) = self.look_ats.get(name) {
                ik::look_at(skeleton, pose, &chain.links, chain.forward, target, weight);
            }
        }
        let active = |target: &&IkTarget| target.weight > 0.0;
        for (name, target) in &self.targets {
            if let (Some((joints, iterations)), Some(target)) =
                (self.reaches.get(name), Some(target).filter(active))
            {
                ik::reach(
                    skeleton,
                    pose,
                    joints,
                    target.position,
                    *iterations,
                    target.weight,
                );
            }
        }
        // Limbs last of the solvers: whatever moved a shoulder or a hip has moved it by now.
        for (name, target) in &self.targets {
            if let (Some(limb), Some(target)) = (self.limbs.get(name), Some(target).filter(active))
            {
                let model = ModelPose::new(skeleton, pose);
                let pole = model.positions[limb.chain.mid] + limb.pole * 10.0;
                ik::two_bone_ik(
                    skeleton,
                    pose,
                    limb.chain,
                    target.position,
                    Some(pole),
                    target.rotation,
                    target.weight,
                );
            }
        }
        for spring in &mut self.springs {
            spring.step(skeleton, pose, world, delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::test_human::{TestHumanOptions, test_human};

    #[test]
    fn a_humanoid_gets_a_rig_that_reaches_looks_and_kneels() {
        let model = test_human(TestHumanOptions::default());
        let skeleton = model.skeleton.unwrap();
        let asset = RigAsset::detect(&skeleton);
        let names: Vec<&str> = asset.limbs.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["left_arm", "left_leg", "right_arm", "right_leg"]);
        assert_eq!(asset.feet.len(), 2);
        assert_eq!(asset.look_at[0].name, "head");
        let path = Path::new("hero.rig.ron");
        assert_eq!(RigAsset::parse(&asset.to_ron(), path).unwrap(), asset);

        let mut rig = Rig::new(&asset, &skeleton).unwrap();
        assert!(rig.has_chain("left_arm") && rig.has_chain("head") && !rig.has_chain("tail"));
        assert!(!rig.is_active());

        let hand = skeleton.joint_index("rightHand").unwrap();
        let head = skeleton.joint_index("head").unwrap();
        let hips = skeleton.joint_index("hips").unwrap();
        let rest = ModelPose::new(&skeleton, &skeleton.rest_pose());
        let handle = rest.positions[hand] + Vec3::new(-0.25, 0.2, -0.3);
        let bird = rest.positions[head] + Vec3::new(1.0, 0.4, -1.0);
        rig.targets.insert(
            "right_arm".into(),
            IkTarget {
                position: handle,
                rotation: None,
                weight: 1.0,
            },
        );
        rig.look_targets.insert("head".into(), (bird, 1.0));
        rig.pelvis_offset = -0.1;
        let mut pose = skeleton.rest_pose();
        rig.apply(&skeleton, &mut pose, Mat4::IDENTITY, 1.0 / 60.0);
        let posed = ModelPose::new(&skeleton, &pose);
        // The arm is solved after the pelvis dropped, so it still reaches.
        assert!(posed.positions[hand].distance(handle) < 1e-3);
        assert!((posed.positions[hips].y - (rest.positions[hips].y - 0.1)).abs() < 1e-5);
        let facing = posed.rotations[head] * (rest.rotations[head].inverse() * Vec3::NEG_Z);
        let wanted = (bird - posed.positions[head]).normalize();
        assert!(
            facing.angle_between(wanted) < 0.35,
            "turned towards it, within its limits"
        );
        assert!(facing.dot(wanted) > Vec3::NEG_Z.dot(wanted));
    }

    #[test]
    fn a_rig_that_names_a_missing_joint_says_so() {
        let model = test_human(TestHumanOptions::default());
        let skeleton = model.skeleton.unwrap();
        let mut asset = RigAsset::detect(&skeleton);
        asset.limbs[0].mid = "leftElbow".into();
        let error = Rig::new(&asset, &skeleton).unwrap_err();
        assert!(
            error.contains("`left_arm`") && error.contains("`leftElbow`"),
            "{error}"
        );
        // The three joints have to be a chain, each under the last. A limb whose middle is its
        // own end is not one, however adjacent they are.
        // The three joints have to be a chain, each under the last; the other arm is not one.
        let mut asset = RigAsset::detect(&skeleton);
        asset.limbs[0].mid = "rightLowerArm".into();
        assert!(
            Rig::new(&asset, &skeleton)
                .unwrap_err()
                .contains("must be a chain")
        );
        // Joints between them are allowed, which is what every rig that came with an asset
        // library has: a twist bone between the shoulder and the elbow, and another below it.
        let mut asset = RigAsset::detect(&skeleton);
        asset.limbs[0].end = "leftMiddleProximal".into();
        assert!(Rig::new(&asset, &skeleton).is_ok());
    }
}

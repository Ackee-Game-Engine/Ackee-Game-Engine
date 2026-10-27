//! Retargeting by chains (Phase 80b): a clip made for one skeleton played on another of any
//! shape -- a hound's trot on a wolf with longer legs and a shorter tail, a boss's walk on a
//! second boss -- where [`crate::retarget`] knows only humanoids.
//!
//! A [`ChainMap`] (`*.chainmap.ron`) names each skeleton's root (the joint whose travel is the
//! character's) and pairs *chains*: a run of joints from a start down to an end, a leg, a
//! spine, a tail, a neck. The chains of a pair need not have the same number of joints.
//!
//! **Forward.** Every target joint of a chain is turned, in model space, by what the source's
//! chain turned by at the same place along it -- first bone to first bone, last to last, and
//! the bones between by their place in the chain, the turns between two source bones
//! interpolated -- after lining the two chains up at rest, so chains posed differently at
//! rest point the same way when the clip plays. Joints in no chain keep their rest pose under
//! their parents. **The root** moves by the source root's travel scaled by the ratio of the
//! two roots' heights ([`RootMode::Scaled`]), copied as it is ([`RootMode::Absolute`]) or held
//! on the spot with only its rise and fall ([`RootMode::Locked`]), and turns as the source
//! root turns. **IK goals.** A chain marked `ik` then has its end put where the source's end
//! is relative to its root, scaled the same way, by two-bone IK for a chain of three joints
//! and by FABRIK for a longer one, so a target with different leg proportions keeps its feet
//! where the source's are, on the ground included.
//!
//! [`ChainRetargeter`] does this to a pose, which is retargeting at run time (one character
//! puppeting another tick by tick); [`ChainRetargeter::retarget_clip`] bakes a clip with it.
//! [`ChainMap::detect`] proposes a map from the two skeletons' shapes for the editor to start
//! from. Plain `f32` arithmetic in a fixed order: the same pose gives the same bits.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::animation::{AnimationClip, Channel, JointPose, Keyframes, Skeleton};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::constraints::chain_between;
use crate::extras::limb_ik;
use crate::ik::{ModelPose, TwoBoneChain, reach};

/// The suffix of a chain map file.
pub const CHAIN_MAP_SUFFIX: &str = ".chainmap.ron";

/// How the target's root follows the source's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RootMode {
    /// Its travel scaled by the ratio of the roots' heights: a bigger animal takes bigger
    /// steps, and its feet stay on the ground.
    #[default]
    Scaled,
    /// The source root's position as it is.
    Absolute,
    /// No travel on the ground; the rise and fall, scaled, stay.
    Locked,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_default_root(mode: &RootMode) -> bool {
    *mode == RootMode::Scaled
}

/// A source chain and the target chain that plays it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainPair {
    pub name: String,
    /// The source chain's first joint and its last.
    pub source: (String, String),
    pub target: (String, String),
    /// Whether the chain's end is put where the source's is (feet, paws, a hand on a lever).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ik: bool,
}

/// Which chains of one skeleton play which of another's (`*.chainmap.ron`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChainMap {
    pub source_root: String,
    pub target_root: String,
    #[serde(skip_serializing_if = "is_default_root")]
    pub root: RootMode,
    pub chains: Vec<ChainPair>,
}

impl ChainMap {
    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("chain maps always serialize")
    }

    /// Whatever in the map the two skeletons cannot play, one line each: a joint either has
    /// not got, or a chain whose end is not below its start.
    pub fn problems(&self, source: &Skeleton, target: &Skeleton) -> Vec<String> {
        let mut out = Vec::new();
        for (side, skeleton, root) in [
            ("source", source, &self.source_root),
            ("target", target, &self.target_root),
        ] {
            if skeleton.joint_index(root).is_none() {
                out.push(format!("the {side} skeleton has no root joint `{root}`"));
            }
        }
        for pair in &self.chains {
            for (side, skeleton, (start, end)) in [
                ("source", source, &pair.source),
                ("target", target, &pair.target),
            ] {
                match (skeleton.joint_index(start), skeleton.joint_index(end)) {
                    (Some(a), Some(b)) if chain_between(skeleton, a, b).is_some() => {}
                    (Some(_), Some(_)) => out.push(format!(
                        "chain `{}`: the {side} joint `{end}` is not below `{start}`",
                        pair.name
                    )),
                    _ => out.push(format!(
                        "chain `{}`: the {side} skeleton has no `{start}` or no `{end}`",
                        pair.name
                    )),
                }
            }
        }
        out
    }

    /// A map proposed from the two skeletons' shapes: each one's root (the first joint with
    /// more than one child), its chains found where it branches ([`find_chains`]), and chains
    /// paired by what they look like -- a leg on the left at the front, a chain reaching back
    /// (a tail), up (a neck) -- in the order they are found. Legs get IK goals. What the
    /// editor starts a hand-made map from.
    pub fn detect(source: &Skeleton, target: &Skeleton) -> Self {
        let (source_root, source_chains) = (branch_root(source), find_chains(source));
        let (target_root, target_chains) = (branch_root(target), find_chains(target));
        let mut used = vec![false; target_chains.len()];
        let mut chains = Vec::new();
        for chain in &source_chains {
            let Some(index) = target_chains
                .iter()
                .enumerate()
                .position(|(i, other)| !used[i] && other.label == chain.label)
            else {
                continue;
            };
            used[index] = true;
            let other = &target_chains[index];
            let name = |s: &Skeleton, j: usize| s.joints[j].name.clone();
            chains.push(ChainPair {
                name: chain.label.clone(),
                source: (name(source, chain.start), name(source, chain.end)),
                target: (name(target, other.start), name(target, other.end)),
                ik: chain.label.starts_with("leg"),
            });
        }
        Self {
            source_root: source_root.map_or_else(String::new, |j| source.joints[j].name.clone()),
            target_root: target_root.map_or_else(String::new, |j| target.joints[j].name.clone()),
            root: RootMode::Scaled,
            chains,
        }
    }
}

/// A chain [`find_chains`] found: its first and last joints, and what it looks like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundChain {
    pub start: usize,
    pub end: usize,
    /// `leg` with its side and end (`leg +x -z`), or the way it reaches from the root
    /// (`up`, `down`, `+z`, `-x`...).
    pub label: String,
}

/// The first joint, from the roots down, with more than one child: a pelvis or hips.
pub fn branch_root(skeleton: &Skeleton) -> Option<usize> {
    let children = children(skeleton);
    let mut at = skeleton.joints.iter().position(|j| j.parent.is_none())?;
    for _ in 0..skeleton.joints.len() {
        match children[at].as_slice() {
            [only] => at = *only,
            _ => return Some(at),
        }
    }
    Some(at)
}

fn children(skeleton: &Skeleton) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new(); skeleton.joints.len()];
    for (index, joint) in skeleton.joints.iter().enumerate() {
        if let Some(parent) = joint.parent.filter(|&p| p < out.len()) {
            out[parent].push(index);
        }
    }
    out
}

/// The skeleton's chains: from each child of a joint that branches (or of the root) down
/// through joints with one child each, to a joint that ends or branches again, labelled by
/// where their end lies at rest from the branch root. Found depth first, in joint order.
pub fn find_chains(skeleton: &Skeleton) -> Vec<FoundChain> {
    let Some(root) = branch_root(skeleton) else {
        return Vec::new();
    };
    let children = children(skeleton);
    let rest = ModelPose::new(skeleton, &skeleton.rest_pose());
    let origin = rest.positions[root];
    let height = origin.y.abs().max(1e-3);
    let mut out = Vec::new();
    let mut starts: Vec<usize> = children[root].iter().rev().copied().collect();
    while let Some(start) = starts.pop() {
        let mut end = start;
        while let [only] = children[end].as_slice() {
            end = *only;
        }
        let d = rest.positions[end] - origin;
        let sign = |v: f32| if v >= 0.0 { '+' } else { '-' };
        let label = if d.y < -0.5 * height && d.x.abs() > 1e-3 {
            format!("leg {}x {}z", sign(d.x), sign(d.z))
        } else {
            let axis = d.abs();
            if axis.y >= axis.x && axis.y >= axis.z {
                if d.y >= 0.0 { "up" } else { "down" }.to_owned()
            } else if axis.x >= axis.z {
                format!("{}x", sign(d.x))
            } else {
                format!("{}z", sign(d.z))
            }
        };
        out.push(FoundChain { start, end, label });
        starts.extend(children[end].iter().rev().copied());
    }
    out
}

/// One chain of a map, resolved to joints.
#[derive(Debug, Clone, PartialEq)]
struct Resolved {
    source: Vec<usize>,
    target: Vec<usize>,
    /// Turns the target chain's rest direction onto the source's.
    align: Quat,
    ik: bool,
}

/// What drives a target joint.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Driver {
    Root,
    /// A chain, and the place along its source chain (in source joints) this joint follows.
    Chain(usize, f32),
}

/// A [`ChainMap`] resolved against two skeletons, ready to retarget poses tick by tick.
#[derive(Debug, Clone, PartialEq)]
pub struct ChainRetargeter {
    source: Skeleton,
    target: Skeleton,
    source_root: usize,
    target_root: usize,
    root: RootMode,
    /// Target root height over the source's.
    pub scale: f32,
    chains: Vec<Resolved>,
    drivers: Vec<Option<Driver>>,
    order: Vec<usize>,
    source_rest: ModelPose,
    target_rest: ModelPose,
}

impl ChainRetargeter {
    /// Resolves `map` for retargeting `source`'s poses onto `target`. Fails, with every
    /// problem, if the map names what the skeletons have not got.
    pub fn new(source: &Skeleton, target: &Skeleton, map: &ChainMap) -> Result<Self, String> {
        let problems = map.problems(source, target);
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        let index = |s: &Skeleton, name: &str| s.joint_index(name).expect("checked above");
        let source_root = index(source, &map.source_root);
        let target_root = index(target, &map.target_root);
        let source_rest = ModelPose::new(source, &source.rest_pose());
        let target_rest = ModelPose::new(target, &target.rest_pose());
        let (hs, ht) = (
            source_rest.positions[source_root].y,
            target_rest.positions[target_root].y,
        );
        let scale = if hs.abs() > 1e-4 && ht.abs() > 1e-4 {
            ht / hs
        } else {
            1.0
        };
        let mut drivers = vec![None; target.joints.len()];
        drivers[target_root] = Some(Driver::Root);
        let mut chains = Vec::with_capacity(map.chains.len());
        for pair in &map.chains {
            let resolve = |s: &Skeleton, (a, b): &(String, String)| {
                chain_between(s, index(s, a), index(s, b)).expect("checked above")
            };
            let (from, to) = (resolve(source, &pair.source), resolve(target, &pair.target));
            let direction = |rest: &ModelPose, chain: &[usize]| {
                (rest.positions[chain[chain.len() - 1]] - rest.positions[chain[0]]).try_normalize()
            };
            let align = match (direction(&source_rest, &from), direction(&target_rest, &to)) {
                (Some(s), Some(t)) => Quat::from_rotation_arc(t, s),
                _ => Quat::IDENTITY,
            };
            let c = chains.len();
            let (m, n) = (from.len(), to.len());
            for (k, &joint) in to.iter().enumerate() {
                // Ends to ends: the first joint follows the first, the last the last, and those
                // between their share of the chain.
                let place = if n <= 1 {
                    0.0
                } else {
                    k as f32 * (m - 1) as f32 / (n - 1) as f32
                };
                if drivers[joint].is_none() {
                    drivers[joint] = Some(Driver::Chain(c, place));
                }
            }
            chains.push(Resolved {
                source: from,
                target: to,
                align,
                ik: pair.ik,
            });
        }
        let mut order: Vec<usize> = (0..target.joints.len()).collect();
        let depth = |mut j: usize| {
            let mut d = 0;
            while let Some(p) = target.joints[j].parent.filter(|_| d < target.joints.len()) {
                j = p;
                d += 1;
            }
            d
        };
        order.sort_by_key(|&j| (depth(j), j));
        Ok(Self {
            source: source.clone(),
            target: target.clone(),
            source_root,
            target_root,
            root: map.root,
            scale,
            chains,
            drivers,
            order,
            source_rest,
            target_rest,
        })
    }

    /// The source skeleton and the target.
    pub fn skeletons(&self) -> (&Skeleton, &Skeleton) {
        (&self.source, &self.target)
    }

    /// How the source's joint `joint` has turned from rest, in model space.
    fn turn(&self, model: &ModelPose, joint: usize) -> Quat {
        (model.rotations[joint] * self.source_rest.rotations[joint].inverse()).normalize()
    }

    /// The target's local pose for the source's local pose `pose`.
    pub fn retarget_pose(&self, pose: &[JointPose]) -> Vec<JointPose> {
        let source = ModelPose::new(&self.source, pose);
        let target = &self.target;
        let mut locals = target.rest_pose();
        let mut globals: Vec<Mat4> = vec![Mat4::IDENTITY; target.joints.len()];
        let (sr, tr) = (self.source_root, self.target_root);
        for &joint in &self.order {
            let parent = target.joints[joint]
                .parent
                .map_or(target.root, |p| globals[p]);
            let parent_rotation = parent.to_scale_rotation_translation().1;
            match self.drivers[joint] {
                Some(Driver::Root) => {
                    let turn = self.turn(&source, sr);
                    let rotation = (turn * self.target_rest.rotations[tr]).normalize();
                    let travel = source.positions[sr] - self.source_rest.positions[sr];
                    let rest = self.target_rest.positions[tr];
                    let position = match self.root {
                        RootMode::Scaled => rest + travel * self.scale,
                        RootMode::Absolute => source.positions[sr],
                        RootMode::Locked => rest + Vec3::new(0.0, travel.y * self.scale, 0.0),
                    };
                    let local =
                        parent.inverse() * Mat4::from_rotation_translation(rotation, position);
                    let (_, r, t) = local.to_scale_rotation_translation();
                    locals[joint].rotation = r.normalize();
                    locals[joint].translation = t;
                }
                Some(Driver::Chain(chain, place)) => {
                    let resolved = &self.chains[chain];
                    let at = (place.floor() as usize).min(resolved.source.len() - 1);
                    let fraction = place - at as f32;
                    let mut turn = self.turn(&source, resolved.source[at]);
                    if fraction > 1e-6 && at + 1 < resolved.source.len() {
                        let next = self.turn(&source, resolved.source[at + 1]);
                        let next = if turn.dot(next) < 0.0 { -next } else { next };
                        turn = turn.slerp(next, fraction).normalize();
                    }
                    let rotation =
                        (turn * resolved.align * self.target_rest.rotations[joint]).normalize();
                    locals[joint].rotation = (parent_rotation.inverse() * rotation).normalize();
                }
                None => {}
            }
            globals[joint] = parent * locals[joint].matrix();
        }
        // The goals: each IK chain's end where the source's is from its root, scaled.
        let root_at = globals[tr].transform_point3(Vec3::ZERO);
        let scale = match self.root {
            RootMode::Absolute => 1.0,
            _ => self.scale,
        };
        for resolved in self.chains.iter().filter(|c| c.ik) {
            let end = resolved.source[resolved.source.len() - 1];
            let goal = root_at + (source.positions[end] - source.positions[sr]) * scale;
            let reached = ModelPose::new(target, &locals).positions
                [resolved.target[resolved.target.len() - 1]];
            // Already there (the same proportions): a solve would only pick a bend plane for a
            // straight limb at random.
            if reached.distance_squared(goal) < 1e-10 {
                continue;
            }
            match resolved.target.as_slice() {
                &[a, b, c] => {
                    let end_rotation = ModelPose::new(target, &locals).rotations[c];
                    limb_ik(
                        target,
                        &mut locals,
                        TwoBoneChain {
                            root: a,
                            mid: b,
                            end: c,
                        },
                        goal,
                        Some(end_rotation),
                    );
                }
                chain if chain.len() > 3 => reach(target, &mut locals, chain, goal, 32, 1.0),
                _ => {}
            }
        }
        locals
    }

    /// Bakes `clip` (made for the source) for the target, sampled `rate` times a second: a
    /// rotation channel for every joint a chain or the root drives, and the root's
    /// translation.
    pub fn retarget_clip(&self, clip: &AnimationClip, rate: f32) -> AnimationClip {
        let rate = if rate > 0.0 && rate.is_finite() {
            rate
        } else {
            30.0
        };
        let duration = clip.duration.max(0.0);
        let samples = ((duration * rate).ceil() as usize).max(1) + 1;
        let times: Vec<f32> = (0..samples)
            .map(|i| (i as f32 / rate).min(duration))
            .collect();
        let driven: Vec<usize> = (0..self.target.joints.len())
            .filter(|&j| self.drivers[j].is_some())
            .collect();
        let mut rotations: BTreeMap<usize, Vec<Quat>> = BTreeMap::new();
        let mut root = Vec::with_capacity(samples);
        for &time in &times {
            let mut pose = self.source.rest_pose();
            clip.sample(time, &mut pose);
            let out = self.retarget_pose(&pose);
            for &joint in &driven {
                rotations
                    .entry(joint)
                    .or_default()
                    .push(out[joint].rotation);
            }
            root.push(out[self.target_root].translation);
        }
        let mut channels: Vec<Channel> = rotations
            .into_iter()
            .map(|(joint, values)| Channel {
                joint,
                times: times.clone(),
                values: Keyframes::Rotation(values),
                step: false,
            })
            .collect();
        channels.push(Channel {
            joint: self.target_root,
            times,
            values: Keyframes::Translation(root),
            step: false,
        });
        AnimationClip {
            name: clip.name.clone(),
            duration,
            channels,
            morph_channels: clip.morph_channels.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::Joint;

    fn joint(name: &str, parent: Option<usize>, at: Vec3) -> Joint {
        Joint {
            name: name.into(),
            parent,
            rest: JointPose {
                translation: at,
                ..Default::default()
            },
        }
    }

    /// A pelvis with a spine forward, two legs down and a tail back.
    fn creature() -> Skeleton {
        Skeleton {
            joints: vec![
                joint("pelvis", None, Vec3::new(0.0, 1.0, 0.0)),
                joint("spine", Some(0), Vec3::new(0.0, 0.0, 0.5)),
                joint("thigh_l", Some(0), Vec3::new(0.2, 0.0, 0.0)),
                joint("shin_l", Some(2), Vec3::new(0.0, -0.5, 0.0)),
                joint("foot_l", Some(3), Vec3::new(0.0, -0.5, 0.0)),
                joint("thigh_r", Some(0), Vec3::new(-0.2, 0.0, 0.0)),
                joint("shin_r", Some(5), Vec3::new(0.0, -0.5, 0.0)),
                joint("foot_r", Some(6), Vec3::new(0.0, -0.5, 0.0)),
                joint("tail", Some(0), Vec3::new(0.0, 0.0, -0.3)),
                joint("tail_end", Some(8), Vec3::new(0.0, 0.0, -0.3)),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn chains_are_found_and_paired_by_their_shape() {
        let skeleton = creature();
        let labels: Vec<String> = find_chains(&skeleton)
            .into_iter()
            .map(|c| c.label)
            .collect();
        assert_eq!(labels, ["+z", "leg +x +z", "leg -x +z", "-z"]);
        let map = ChainMap::detect(&skeleton, &skeleton);
        assert_eq!(map.source_root, "pelvis");
        assert_eq!(map.chains.len(), 4);
        assert!(map.chains[1].ik && !map.chains[0].ik);
        assert!(map.problems(&skeleton, &skeleton).is_empty());
        let text = map.to_ron();
        assert_eq!(ChainMap::parse(&text, Path::new("x")).unwrap(), map);
    }

    #[test]
    fn a_skeleton_retargeted_onto_itself_keeps_its_pose() {
        let skeleton = creature();
        let map = ChainMap::detect(&skeleton, &skeleton);
        let retargeter = ChainRetargeter::new(&skeleton, &skeleton, &map).unwrap();
        let mut pose = skeleton.rest_pose();
        pose[2].rotation = Quat::from_rotation_x(0.4);
        pose[3].rotation = Quat::from_rotation_x(-0.3);
        pose[8].rotation = Quat::from_rotation_y(0.2);
        pose[0].translation += Vec3::new(0.0, 0.0, 0.7);
        let out = retargeter.retarget_pose(&pose);
        let (a, b) = (
            ModelPose::new(&skeleton, &pose),
            ModelPose::new(&skeleton, &out),
        );
        for (p, q) in a.positions.iter().zip(&b.positions) {
            assert!(p.distance(*q) < 1e-4, "{p} vs {q}");
        }
    }

    #[test]
    fn a_map_naming_missing_joints_is_refused() {
        let skeleton = creature();
        let mut map = ChainMap::detect(&skeleton, &skeleton);
        map.chains[0].target.1 = "nope".into();
        assert!(ChainRetargeter::new(&skeleton, &skeleton, &map).is_err());
    }
}

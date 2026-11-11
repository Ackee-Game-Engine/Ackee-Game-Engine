//! Pose keying (Phase 80d): a short take keyed in the editor on a character's controls -- its
//! joints, and Phase 65's full-body effectors -- with tangents on every key, played back as
//! poses, shown as onion skins, and baked to a clip. Kept lean on purpose: Blender stays the
//! tool for real animation, and this is for a pose fixed or a gesture blocked in without
//! leaving the engine.
//!
//! A [`Take`] (`*.take.ron`) has a length, a bake rate, an optional base clip it keys over,
//! and a [`ControlTrack`] per control: three [`Curve`]s, x, y and z. A **joint** control's
//! channels are a rotation (radians about the joint's local X, then Y, then Z) laid over the
//! base pose's; an **effector** control's are an offset in model space from where the base
//! pose puts the effector's joint, solved by [`FullBodyRig`] with the feet without a track
//! of their own pinned. Zero keys leave the base pose as it is, so keying starts from what is
//! there.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::animation::{AnimationClip, Channel, JointPose, Keyframes, Skeleton};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::curve::Curve;
use crate::fbik::{Effector, EffectorGoal, FullBodyRig, Goal};
use crate::ik::ModelPose;

/// The suffix of a take file.
pub const TAKE_SUFFIX: &str = ".take.ron";

/// What a track keys.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Control {
    /// A joint's rotation over the base pose, by the joint's name.
    Joint(String),
    /// A full-body effector's offset from the base pose (`hips`, `head`, `left_hand`,
    /// `right_hand`, `left_foot`, `right_foot`).
    Effector(String),
}

impl Control {
    pub fn label(&self) -> String {
        match self {
            Self::Joint(name) => name.clone(),
            Self::Effector(name) => format!("{name} (effector)"),
        }
    }
}

/// A control's keys: x, y and z.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlTrack {
    pub control: Control,
    #[serde(default)]
    pub x: Curve,
    #[serde(default)]
    pub y: Curve,
    #[serde(default)]
    pub z: Curve,
}

impl ControlTrack {
    pub fn new(control: Control) -> Self {
        Self {
            control,
            x: Curve::default(),
            y: Curve::default(),
            z: Curve::default(),
        }
    }

    pub fn curves(&self) -> [&Curve; 3] {
        [&self.x, &self.y, &self.z]
    }

    pub fn curves_mut(&mut self) -> [&mut Curve; 3] {
        [&mut self.x, &mut self.y, &mut self.z]
    }

    /// The control's value at `time`.
    pub fn value(&self, time: f32) -> Vec3 {
        Vec3::new(
            self.x.evaluate(time),
            self.y.evaluate(time),
            self.z.evaluate(time),
        )
    }
}

fn default_rate() -> f32 {
    30.0
}

/// A keyed take (`*.take.ron`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Take {
    /// Seconds.
    pub length: f32,
    /// Frames a second the take bakes at, and the onion skins step by.
    #[serde(default = "default_rate")]
    pub rate: f32,
    /// A clip of the character's to key over, by name; the rest pose without one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    pub tracks: Vec<ControlTrack>,
}

impl Default for Take {
    fn default() -> Self {
        Self {
            length: 1.0,
            rate: default_rate(),
            base: None,
            tracks: Vec::new(),
        }
    }
}

impl Take {
    pub fn parse(text: &str, path: &Path) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("takes always serialize")
    }

    /// A control's track, if it has one.
    pub fn track(&self, control: &Control) -> Option<&ControlTrack> {
        self.tracks.iter().find(|t| t.control == *control)
    }

    /// A control's track, made if it has none.
    pub fn track_mut(&mut self, control: &Control) -> &mut ControlTrack {
        let index = match self.tracks.iter().position(|t| t.control == *control) {
            Some(index) => index,
            None => {
                self.tracks.push(ControlTrack::new(control.clone()));
                self.tracks.len() - 1
            }
        };
        &mut self.tracks[index]
    }

    /// Keys a control's value at `time` on all three channels.
    pub fn set_key(&mut self, control: &Control, time: f32, value: Vec3) {
        let time = time.clamp(0.0, self.length.max(0.0));
        let track = self.track_mut(control);
        track.x.set_key(time, value.x);
        track.y.set_key(time, value.y);
        track.z.set_key(time, value.z);
    }

    /// Takes away a control's keys at `time`; a track left with no keys goes.
    pub fn remove_key(&mut self, control: &Control, time: f32) -> bool {
        let Some(index) = self.tracks.iter().position(|t| t.control == *control) else {
            return false;
        };
        let mut removed = false;
        for curve in self.tracks[index].curves_mut() {
            if let Some(key) = curve.key_at(time) {
                curve.remove_key(key);
                removed = true;
            }
        }
        if self.tracks[index].curves().iter().all(|c| c.is_empty()) {
            self.tracks.remove(index);
        }
        removed
    }

    /// Every time any control has a key, in order.
    pub fn key_times(&self) -> Vec<f32> {
        let mut times: Vec<f32> = self
            .tracks
            .iter()
            .flat_map(|t| {
                t.curves()
                    .into_iter()
                    .flat_map(|c| c.keys.iter().map(|k| k.time))
            })
            .collect();
        times.sort_by(f32::total_cmp);
        times.dedup_by(|a, b| (*a - *b).abs() <= crate::curve::SAME_TIME);
        times
    }

    /// The pose at `time`: `base` sampled (rest without one), joint controls laid over it,
    /// then the effector controls solved with `rig`.
    pub fn pose_at(
        &self,
        skeleton: &Skeleton,
        base: Option<&AnimationClip>,
        rig: Option<&FullBodyRig>,
        time: f32,
    ) -> Vec<JointPose> {
        let mut pose = skeleton.rest_pose();
        if let Some(base) = base {
            base.sample(time.min(base.duration), &mut pose);
        }
        for track in &self.tracks {
            if let Control::Joint(name) = &track.control
                && let Some(joint) = skeleton.joint_index(name)
            {
                let v = track.value(time);
                let turn = Quat::from_euler(EulerRot::XYZ, v.x, v.y, v.z);
                pose[joint].rotation = (pose[joint].rotation * turn).normalize();
            }
        }
        let Some(rig) = rig else {
            return pose;
        };
        let model = ModelPose::new(skeleton, &pose);
        let mut goals = BTreeMap::new();
        for track in &self.tracks {
            if let Control::Effector(name) = &track.control
                && let Some(effector) = Effector::parse(name)
                && let Some(joint) = rig.joint(effector)
            {
                let goal = Goal {
                    position: model.positions[joint] + track.value(time),
                    rotation: None,
                    weight: 1.0,
                };
                goals.insert(effector, EffectorGoal::Target(goal));
            }
        }
        if goals.is_empty() {
            return pose;
        }
        for foot in [Effector::LeftFoot, Effector::RightFoot] {
            goals
                .entry(foot)
                .or_insert(EffectorGoal::Pin { weight: 1.0 });
        }
        rig.solve(skeleton, &mut pose, &goals);
        pose
    }

    /// The joints' model-space positions at `count` frames before and after `time`, a frame
    /// being one over the take's rate: what the viewport draws as ghosts. Times outside the
    /// take are left out. Each entry is the frame's time and its joint positions.
    pub fn onion_skins(
        &self,
        skeleton: &Skeleton,
        base: Option<&AnimationClip>,
        rig: Option<&FullBodyRig>,
        time: f32,
        count: usize,
    ) -> Vec<(f32, Vec<Vec3>)> {
        let step = 1.0 / self.rate.max(1.0);
        let mut out = Vec::new();
        for offset in (1..=count)
            .rev()
            .map(|k| -(k as f32))
            .chain((1..=count).map(|k| k as f32))
        {
            let at = time + offset * step;
            if !(0.0..=self.length).contains(&at) {
                continue;
            }
            let pose = self.pose_at(skeleton, base, rig, at);
            out.push((at, ModelPose::new(skeleton, &pose).positions));
        }
        out
    }

    /// The take baked to a clip named `name`: every joint's rotation, and each root joint's
    /// translation, at the take's rate from its start to its end.
    pub fn bake(
        &self,
        skeleton: &Skeleton,
        base: Option<&AnimationClip>,
        rig: Option<&FullBodyRig>,
        name: &str,
    ) -> AnimationClip {
        let rate = self.rate.max(1.0);
        let length = self.length.max(0.0);
        let samples = ((length * rate).ceil() as usize).max(1) + 1;
        let times: Vec<f32> = (0..samples)
            .map(|i| (i as f32 / rate).min(length))
            .collect();
        let count = skeleton.joints.len();
        let mut rotations = vec![Vec::with_capacity(samples); count];
        let mut translations = vec![Vec::with_capacity(samples); count];
        for &time in &times {
            let pose = self.pose_at(skeleton, base, rig, time);
            for (joint, local) in pose.iter().enumerate() {
                rotations[joint].push(local.rotation);
                translations[joint].push(local.translation);
            }
        }
        let mut channels = Vec::new();
        for joint in 0..count {
            channels.push(Channel {
                joint,
                times: times.clone(),
                values: Keyframes::Rotation(std::mem::take(&mut rotations[joint])),
                step: false,
            });
            if skeleton.joints[joint].parent.is_none() {
                channels.push(Channel {
                    joint,
                    times: times.clone(),
                    values: Keyframes::Translation(std::mem::take(&mut translations[joint])),
                    step: false,
                });
            }
        }
        AnimationClip {
            name: name.to_owned(),
            duration: length,
            channels,
            morph_channels: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::animation::Joint;

    fn arm() -> Skeleton {
        let joint = |name: &str, parent: Option<usize>, y: f32| Joint {
            name: name.into(),
            parent,
            rest: JointPose {
                translation: Vec3::new(0.0, y, 0.0),
                ..Default::default()
            },
        };
        Skeleton {
            joints: vec![
                joint("root", None, 0.0),
                joint("upper", Some(0), 1.0),
                joint("lower", Some(1), 0.5),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn keys_pose_the_joint_and_bake_to_a_clip_that_plays_the_same() {
        let skeleton = arm();
        let control = Control::Joint("upper".into());
        let mut take = Take::default();
        take.set_key(&control, 0.0, Vec3::ZERO);
        take.set_key(&control, 1.0, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(take.key_times(), [0.0, 1.0]);
        let mid = take.pose_at(&skeleton, None, None, 0.5);
        let (axis, angle) = mid[1].rotation.to_axis_angle();
        assert!(axis.x > 0.99 && (angle - 0.5).abs() < 0.05, "{angle}");

        let clip = take.bake(&skeleton, None, None, "Wave");
        assert_eq!(clip.duration, 1.0);
        for i in 0..=30 {
            let time = i as f32 / 30.0;
            let mut sampled = skeleton.rest_pose();
            clip.sample(time, &mut sampled);
            let keyed = take.pose_at(&skeleton, None, None, time);
            assert!(sampled[1].rotation.dot(keyed[1].rotation).abs() > 1.0 - 1e-6);
        }
        let skins = take.onion_skins(&skeleton, None, None, 0.5, 2);
        assert_eq!(skins.len(), 4);
        assert!(skins[0].0 < 0.5 && skins[3].0 > 0.5);

        assert!(take.remove_key(&control, 1.0));
        assert!(take.remove_key(&control, 0.0));
        assert!(take.tracks.is_empty(), "an empty track goes");
        let text = take.to_ron();
        assert_eq!(Take::parse(&text, Path::new("x")).unwrap(), take);
    }
}

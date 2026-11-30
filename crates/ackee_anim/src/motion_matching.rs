//! Motion matching: instead of a graph saying which clip plays, a search picks the frame of a
//! database of clips that best continues the current pose along the trajectory gameplay
//! wants.
//!
//! **The database.** [`MotionDatabase::build`] samples every clip of a list at a fixed rate
//! (30 Hz by default) and describes each frame by [`FEATURES`] numbers, all in the
//! character's space at that frame (the root's position on the ground, turned by the root's
//! yaw away from the rest pose's, so that at rest it is the model's own space):
//!
//! | features | what                                                         |
//! |----------|--------------------------------------------------------------|
//! | 0..6     | the left and right foot's positions                          |
//! | 6..12    | the left and right foot's velocities                         |
//! | 12..15   | the hips' position                                           |
//! | 15..18   | the hips' velocity                                           |
//! | 18..24   | where the root will be in 0.2, 0.4 and 0.6 s (x and z)        |
//! | 24..30   | which way it will face then (x and z of the rest pose's forward) |
//!
//! Each feature has the database's mean taken off and is divided by its group's standard
//! deviation (the six groups of the table), then multiplied by its group's weight, so that
//! a centimetre of foot and a metre a second of trajectory count as the designer says.
//!
//! **The search.** A query is the current frame's pose features with the trajectory features
//! replaced by the desired trajectory ([`MotionDatabase::desired_trajectory`]); the answer is
//! the frame at the least squared distance. The frames are split into runs of 16 with a
//! bounding box each, and a run whose box is already farther than the best frame so far is
//! skipped, as is the rest of a frame once its partial sum is. Both bounds are exact (a box's
//! distance is never more than any of its frames', summed in the same order), so the answer
//! is the brute-force answer: the lowest index among the least costs. The features are
//! summed in a fixed order in `f32`, the frames are visited in index order and nothing is
//! hashed, so the same query picks the same frame on every machine.
//!
//! The database round-trips through [`MotionDatabase::to_bytes`], which is how a cook would
//! keep it; the boxes are rebuilt on load.

use ackee_asset::animation::{AnimationClip, Skeleton};
use glam::{Mat4, Quat, Vec2, Vec3};

use crate::graph::ClipSet;

/// Numbers per frame.
pub const FEATURES: usize = 30;

/// How far ahead the trajectory features look, seconds.
pub const HORIZONS: [f32; 3] = [0.2, 0.4, 0.6];

/// The first trajectory feature; everything before it describes the pose.
pub const TRAJECTORY: usize = 18;

/// The six feature groups: each is normalized and weighted as one.
const GROUPS: [(usize, usize); 6] = [(0, 6), (6, 12), (12, 15), (15, 18), (18, 24), (24, 30)];

/// Frames per bounding box.
const RUN: usize = 16;

const MAGIC: &[u8; 8] = b"ACKMMDB\0";
const VERSION: u32 = 1;

/// The joints the features are made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchJoints {
    /// The joint whose travel on the ground is the character's: the root-motion joint.
    pub root: usize,
    pub hips: usize,
    pub left_foot: usize,
    pub right_foot: usize,
}

/// A clip of the database, and whether it loops (a looping clip's last frames look ahead
/// into its next pass; a clip that does not loop stops at its last frame).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseClip {
    pub name: String,
    pub looping: bool,
}

/// How much each feature group counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeatureWeights {
    pub foot_position: f32,
    pub foot_velocity: f32,
    pub hip_position: f32,
    pub hip_velocity: f32,
    pub trajectory_position: f32,
    pub trajectory_direction: f32,
}

impl Default for FeatureWeights {
    fn default() -> Self {
        Self {
            foot_position: 0.75,
            foot_velocity: 1.0,
            hip_position: 0.5,
            hip_velocity: 1.0,
            trajectory_position: 1.0,
            trajectory_direction: 1.5,
        }
    }
}

impl FeatureWeights {
    fn groups(&self) -> [f32; 6] {
        [
            self.foot_position,
            self.foot_velocity,
            self.hip_position,
            self.hip_velocity,
            self.trajectory_position,
            self.trajectory_direction,
        ]
    }
}

/// A frame a search weighed (Phase 80c): what the debugger's overlay draws, cheapest first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub frame: usize,
    /// An index into [`MotionDatabase::clips`], and the time in that clip.
    pub clip: u32,
    pub time: f32,
    /// The whole squared distance from the query.
    pub cost: f32,
    /// The cost split by channel, in [`CHANNELS`] order: what made the frame cheap or dear.
    pub channels: [f32; 6],
}

/// The feature groups' names, in the order [`Candidate::channels`] and the weights give them.
pub const CHANNELS: [&str; 6] = [
    "foot_position",
    "foot_velocity",
    "hip_position",
    "hip_velocity",
    "trajectory_position",
    "trajectory_direction",
];

/// A frame of the database: which clip, and when in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameRef {
    pub clip: u32,
    pub time: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct Bounds {
    start: usize,
    end: usize,
    min: [f32; FEATURES],
    max: [f32; FEATURES],
}

/// Every frame of a set of clips, described for the search.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionDatabase {
    /// Frames per second the clips were sampled at.
    pub rate: f32,
    pub joints: MatchJoints,
    pub weights: FeatureWeights,
    /// The rest pose's forward on the ground (x and z of model space).
    pub forward: [f32; 2],
    pub clips: Vec<DatabaseClip>,
    /// Frame by frame, clip by clip.
    pub frames: Vec<FrameRef>,
    /// The root's velocity on the ground at each frame, in the character's space, m/s: where
    /// the trajectory a query asks for starts from.
    pub root_velocity: Vec<[f32; 2]>,
    /// Normalized and weighted.
    pub features: Vec<[f32; FEATURES]>,
    pub mean: [f32; FEATURES],
    /// Weight over standard deviation, per feature; zero where a feature never changes.
    pub scale: [f32; FEATURES],
    /// The first frame of each clip and one past its last.
    ranges: Vec<(usize, usize)>,
    bounds: Vec<Bounds>,
}

/// Flattened onto the ground.
fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// The rotation about the vertical that a transform's -Z has, without trigonometry.
fn yaw(matrix: &Mat4) -> Quat {
    let (_, rotation, _) = matrix.to_scale_rotation_translation();
    let forward = flat(rotation * Vec3::NEG_Z);
    if forward.length_squared() < 1e-12 {
        return Quat::IDENTITY;
    }
    Quat::from_rotation_arc(Vec3::NEG_Z, forward.normalize())
}

/// A joint's place on the ground and its yaw, as a transform.
fn ground_frame(matrix: &Mat4) -> Mat4 {
    Mat4::from_rotation_translation(yaw(matrix), flat(matrix.w_axis.truncate()))
}

/// Samples a clip into model-space joint transforms, running a looping clip on past its end
/// (and back before its start) by the travel of a whole pass.
struct Sampler<'a> {
    skeleton: &'a Skeleton,
    clip: &'a AnimationClip,
    looping: bool,
    /// The root's ground frame at the end of a pass, relative to the start.
    pass: Mat4,
}

impl<'a> Sampler<'a> {
    fn new(skeleton: &'a Skeleton, clip: &'a AnimationClip, looping: bool, root: usize) -> Self {
        let mut sampler = Self {
            skeleton,
            clip,
            looping,
            pass: Mat4::IDENTITY,
        };
        if looping {
            let start = ground_frame(&sampler.local(0.0)[root]);
            let end = ground_frame(&sampler.local(clip.duration)[root]);
            sampler.pass = end * start.inverse();
        }
        sampler
    }

    fn local(&self, time: f32) -> Vec<Mat4> {
        let mut joints = self.skeleton.rest_pose();
        self.clip.sample(time, &mut joints);
        self.skeleton.global_poses(&joints)
    }

    fn at(&self, time: f32) -> Vec<Mat4> {
        let duration = self.clip.duration;
        if !self.looping || duration <= 0.0 {
            return self.local(time.clamp(0.0, duration.max(0.0)));
        }
        let passes = (time / duration).floor();
        let within = (time - passes * duration).clamp(0.0, duration);
        let mut globals = self.local(within);
        if passes != 0.0 {
            let step = if passes > 0.0 {
                self.pass
            } else {
                self.pass.inverse()
            };
            let mut moved = Mat4::IDENTITY;
            for _ in 0..(passes.abs() as usize).min(64) {
                moved = step * moved;
            }
            for global in &mut globals {
                *global = moved * *global;
            }
        }
        globals
    }
}

impl MotionDatabase {
    /// Samples `clips` of `set` at `rate` frames a second. Clips the set has not got, or that
    /// last no time, are left out (and keep their place in [`MotionDatabase::clips`] with no
    /// frames).
    pub fn build(
        set: &ClipSet,
        joints: MatchJoints,
        clips: &[DatabaseClip],
        rate: f32,
        weights: FeatureWeights,
    ) -> Self {
        let skeleton = &*set.skeleton;
        let rate = if rate > 0.0 && rate.is_finite() {
            rate
        } else {
            30.0
        };
        let count = skeleton.joints.len();
        let valid = |j: usize| j < count;
        let rest = skeleton.global_poses(&skeleton.rest_pose());
        let rest_yaw = if valid(joints.root) {
            yaw(&rest[joints.root])
        } else {
            Quat::IDENTITY
        };
        let forward = if valid(joints.left_foot) && valid(joints.right_foot) {
            let left = flat(rest[joints.left_foot].w_axis.truncate())
                - flat(rest[joints.right_foot].w_axis.truncate());
            left.cross(Vec3::Y).normalize_or(Vec3::NEG_Z)
        } else {
            Vec3::NEG_Z
        };

        let mut frames = Vec::new();
        let mut raw: Vec<[f32; FEATURES]> = Vec::new();
        let mut root_velocity = Vec::new();
        let all_valid = [
            joints.root,
            joints.hips,
            joints.left_foot,
            joints.right_foot,
        ]
        .into_iter()
        .all(valid);
        for (index, entry) in clips.iter().enumerate() {
            let Some(clip) = set.clip(&entry.name).filter(|c| c.duration > 0.0) else {
                continue;
            };
            if !all_valid {
                break;
            }
            let sampler = Sampler::new(skeleton, clip, entry.looping, joints.root);
            let step = 1.0 / rate;
            let mut frame_count = (clip.duration * rate).floor() as usize;
            if !entry.looping || frame_count == 0 {
                frame_count += 1;
            }
            for frame in 0..frame_count {
                let time = frame as f32 * step;
                let now = sampler.at(time);
                // A backward difference, or a forward one at the start of a clip that does
                // not loop.
                let (other, dt) = if entry.looping || time >= step {
                    (sampler.at(time - step), step)
                } else {
                    (sampler.at(time + step), -step)
                };
                let origin = flat(now[joints.root].w_axis.truncate());
                let facing = yaw(&now[joints.root]) * rest_yaw.inverse();
                let into = facing.inverse();
                let position = |m: &Mat4| m.w_axis.truncate();
                let local = |j: usize| into * (position(&now[j]) - origin);
                let velocity = |j: usize| into * ((position(&now[j]) - position(&other[j])) / dt);
                let mut f = [0.0f32; FEATURES];
                let mut put = |at: usize, v: Vec3| f[at..at + 3].copy_from_slice(&v.to_array());
                put(0, local(joints.left_foot));
                put(3, local(joints.right_foot));
                put(6, velocity(joints.left_foot));
                put(9, velocity(joints.right_foot));
                put(12, local(joints.hips));
                put(15, velocity(joints.hips));
                for (h, horizon) in HORIZONS.iter().enumerate() {
                    let later = sampler.at(time + horizon);
                    let there = into * (flat(later[joints.root].w_axis.truncate()) - origin);
                    let turned = into * (yaw(&later[joints.root]) * rest_yaw.inverse()) * forward;
                    f[TRAJECTORY + h * 2] = there.x;
                    f[TRAJECTORY + h * 2 + 1] = there.z;
                    f[TRAJECTORY + 6 + h * 2] = turned.x;
                    f[TRAJECTORY + 6 + h * 2 + 1] = turned.z;
                }
                let before = flat(other[joints.root].w_axis.truncate());
                let travel = into * ((origin - before) / dt);
                frames.push(FrameRef {
                    clip: index as u32,
                    time,
                });
                raw.push(f);
                root_velocity.push([travel.x, travel.z]);
            }
        }

        // The mean of every feature, and one deviation per group.
        let n = raw.len().max(1) as f32;
        let mut mean = [0.0f32; FEATURES];
        for f in &raw {
            for (m, v) in mean.iter_mut().zip(f) {
                *m += v;
            }
        }
        for m in &mut mean {
            *m /= n;
        }
        let mut scale = [0.0f32; FEATURES];
        for ((start, end), weight) in GROUPS.iter().zip(weights.groups()) {
            let mut variance = 0.0f32;
            for f in &raw {
                for (v, m) in f[*start..*end].iter().zip(&mean[*start..*end]) {
                    let x = v - m;
                    variance += x * x;
                }
            }
            let deviation = (variance / (n * (end - start) as f32)).sqrt();
            let k = if deviation > 1e-6 {
                weight / deviation
            } else {
                0.0
            };
            scale[*start..*end].fill(k);
        }
        let features = raw
            .iter()
            .map(|f| {
                let mut out = [0.0f32; FEATURES];
                for (((o, v), m), k) in out.iter_mut().zip(f).zip(&mean).zip(&scale) {
                    *o = (v - m) * k;
                }
                out
            })
            .collect();
        let mut database = Self {
            rate,
            joints,
            weights,
            forward: [forward.x, forward.z],
            clips: clips.to_vec(),
            frames,
            root_velocity,
            features,
            mean,
            scale,
            ranges: Vec::new(),
            bounds: Vec::new(),
        };
        database.index();
        database
    }

    /// The clip ranges and the bounding boxes, from the frames.
    fn index(&mut self) {
        self.ranges = vec![(0, 0); self.clips.len()];
        let mut start = 0;
        while start < self.frames.len() {
            let clip = self.frames[start].clip;
            let mut end = start;
            while end < self.frames.len() && self.frames[end].clip == clip {
                end += 1;
            }
            if let Some(range) = self.ranges.get_mut(clip as usize) {
                *range = (start, end);
            }
            // A clip that does not loop has no future past its end, so its last frames would
            // all look like stopping dead: only frames whose whole trajectory is in the clip are
            // searched (the first at least), though all of them play.
            let looping = self.clips.get(clip as usize).is_none_or(|c| c.looping);
            let searched = if looping {
                end
            } else {
                let last = self.frames[end - 1].time;
                let horizon = HORIZONS[HORIZONS.len() - 1];
                let known = (start..end)
                    .take_while(|&f| self.frames[f].time + horizon <= last + 1e-4)
                    .count();
                start + known.max(1)
            };
            let mut run = start;
            while run < searched {
                let stop = (run + RUN).min(searched);
                let mut min = [f32::INFINITY; FEATURES];
                let mut max = [f32::NEG_INFINITY; FEATURES];
                for f in &self.features[run..stop] {
                    for ((lo, hi), v) in min.iter_mut().zip(&mut max).zip(f) {
                        *lo = lo.min(*v);
                        *hi = hi.max(*v);
                    }
                }
                self.bounds.push(Bounds {
                    start: run,
                    end: stop,
                    min,
                    max,
                });
                run = stop;
            }
            start = end;
        }
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The frames of clip `clip` (an index into [`MotionDatabase::clips`]).
    pub fn clip_frames(&self, clip: usize) -> std::ops::Range<usize> {
        self.ranges.get(clip).map_or(0..0, |&(a, b)| a..b)
    }

    /// The frame nearest `time` in clip `clip`, if the clip has frames.
    pub fn frame_near(&self, clip: usize, time: f32) -> Option<usize> {
        let range = self.clip_frames(clip);
        if range.is_empty() {
            return None;
        }
        let offset = (time.max(0.0) * self.rate).round() as usize;
        let looping = self.clips.get(clip).is_some_and(|c| c.looping);
        let len = range.len();
        Some(
            range.start
                + if looping {
                    offset % len
                } else {
                    offset.min(len - 1)
                },
        )
    }

    /// The trajectory features gameplay asks for, before normalization: where the root
    /// should be at each horizon and which way it should face, starting from moving at
    /// `current` (x and z, m/s, in the character's space) and turning towards `velocity`, and
    /// `facing` (a direction; zero faces along `velocity`, or keeps the current facing when
    /// standing). `halflife` is how quickly the change happens, in seconds: the velocity is
    /// halfway there after it.
    ///
    /// The approach is rational (`h / (h + halflife)` of the way by `h`) rather than an
    /// exponential spring: it needs no `exp`, so it gives the same bits everywhere.
    pub fn desired_trajectory(
        &self,
        current: [f32; 2],
        velocity: [f32; 2],
        facing: [f32; 2],
        halflife: f32,
    ) -> [f32; 12] {
        let tau = halflife.max(1e-3);
        let (vc, vd) = (Vec2::from(current), Vec2::from(velocity));
        let forward = Vec2::from(self.forward);
        let target = if Vec2::from(facing).length_squared() > 1e-6 {
            Vec2::from(facing).normalize()
        } else if vd.length_squared() > 0.01 {
            vd.normalize()
        } else {
            forward
        };
        // Turning right round has no halfway direction; aim a hair to one side of it.
        let target = if target.dot(forward) < -0.9999 {
            (target + Vec2::new(-forward.y, forward.x) * 1e-3).normalize()
        } else {
            target
        };
        let mut out = [0.0f32; 12];
        for (h, &horizon) in HORIZONS.iter().enumerate() {
            let k = horizon / (horizon + tau);
            let position = vd * horizon + (vc - vd) * (tau * k);
            let direction = (forward * (1.0 - k) + target * k).normalize_or(forward);
            out[h * 2] = position.x;
            out[h * 2 + 1] = position.y;
            out[6 + h * 2] = direction.x;
            out[6 + h * 2 + 1] = direction.y;
        }
        out
    }

    /// A query: the pose features of frame `pose` (the mean pose without one) and the
    /// trajectory features of `trajectory`, normalized.
    pub fn query(&self, pose: Option<usize>, trajectory: &[f32; 12]) -> [f32; FEATURES] {
        let mut out = [0.0f32; FEATURES];
        if let Some(f) = pose.and_then(|p| self.features.get(p)) {
            out[..TRAJECTORY].copy_from_slice(&f[..TRAJECTORY]);
        }
        for (i, value) in trajectory.iter().enumerate() {
            let d = TRAJECTORY + i;
            out[d] = (value - self.mean[d]) * self.scale[d];
        }
        out
    }

    /// The squared distance of frame `frame` from `query`.
    pub fn cost(&self, query: &[f32; FEATURES], frame: usize) -> f32 {
        self.features.get(frame).map_or(f32::INFINITY, |f| {
            let mut sum = 0.0f32;
            for (q, v) in query.iter().zip(f) {
                let x = q - v;
                sum += x * x;
            }
            sum
        })
    }

    /// Every frame tried in turn: what [`MotionDatabase::search`] must agree with.
    pub fn search_brute_force(&self, query: &[f32; FEATURES]) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for frame in self.bounds.iter().flat_map(|b| b.start..b.end) {
            let cost = self.cost(query, frame);
            if best.is_none_or(|(_, b)| cost < b) {
                best = Some((frame, cost));
            }
        }
        best
    }

    /// The frame nearest `query` and its cost; the lowest index among equals. `None` for an
    /// empty database. Every frame of a looping clip is a candidate; of a clip that does not
    /// loop, those at least the longest horizon (0.6 s) before its end.
    pub fn search(&self, query: &[f32; FEATURES]) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for bounds in &self.bounds {
            if let Some((_, b)) = best {
                let mut floor = 0.0f32;
                for ((&q, &lo), &hi) in query.iter().zip(&bounds.min).zip(&bounds.max) {
                    let x = if q < lo {
                        lo - q
                    } else if q > hi {
                        q - hi
                    } else {
                        0.0
                    };
                    floor += x * x;
                }
                // Every frame in the run costs at least this, and comes after the best.
                if floor >= b {
                    continue;
                }
            }
            for (offset, f) in self.features[bounds.start..bounds.end].iter().enumerate() {
                let frame = bounds.start + offset;
                let limit = best.map_or(f32::INFINITY, |(_, b)| b);
                let mut sum = 0.0f32;
                let mut beaten = false;
                for (q, v) in query.iter().zip(f) {
                    let x = q - v;
                    sum += x * x;
                    if sum >= limit {
                        beaten = true;
                        break;
                    }
                }
                if !beaten {
                    best = Some((frame, sum));
                }
            }
        }
        best
    }

    /// [`MotionDatabase::search`] among the frames of the clips `allowed` lets through (a
    /// chooser's tags, a mirror left out): the same exact answer, the lowest index among
    /// equals, over those frames only.
    pub fn search_where(
        &self,
        query: &[f32; FEATURES],
        allowed: impl Fn(usize) -> bool,
    ) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for bounds in &self.bounds {
            if let Some((_, b)) = best {
                let mut floor = 0.0f32;
                for ((&q, &lo), &hi) in query.iter().zip(&bounds.min).zip(&bounds.max) {
                    let x = if q < lo {
                        lo - q
                    } else if q > hi {
                        q - hi
                    } else {
                        0.0
                    };
                    floor += x * x;
                }
                if floor >= b {
                    continue;
                }
            }
            for frame in bounds.start..bounds.end {
                if !allowed(self.frames[frame].clip as usize) {
                    continue;
                }
                let cost = self.cost(query, frame);
                if best.is_none_or(|(_, b)| cost < b) {
                    best = Some((frame, cost));
                }
            }
        }
        best
    }

    /// The `count` cheapest frames for `query` among the clips `allowed` lets through, each
    /// with its cost split by channel, cheapest first (lower index among equals). What the
    /// viewport's overlay and the animation debugger show; a full pass over the frames, so
    /// it is for looking at, not for every tick.
    pub fn candidates(
        &self,
        query: &[f32; FEATURES],
        count: usize,
        allowed: impl Fn(usize) -> bool,
    ) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = Vec::with_capacity(count + 1);
        if count == 0 {
            return out;
        }
        for frame in self.bounds.iter().flat_map(|b| b.start..b.end) {
            let (at, features) = (self.frames[frame], &self.features[frame]);
            if !allowed(at.clip as usize) {
                continue;
            }
            let mut channels = [0.0f32; 6];
            for (channel, &(a, b)) in channels.iter_mut().zip(GROUPS.iter()) {
                for d in a..b {
                    let x = query[d] - features[d];
                    *channel += x * x;
                }
            }
            let cost = self.cost(query, frame);
            if out.len() == count && out.last().is_some_and(|c| cost >= c.cost) {
                continue;
            }
            let at_index = out.partition_point(|c| c.cost <= cost);
            out.insert(
                at_index,
                Candidate {
                    frame,
                    clip: at.clip,
                    time: at.time,
                    cost,
                    channels,
                },
            );
            out.truncate(count);
        }
        out
    }

    /// The database as bytes: little-endian, versioned, everything but the boxes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        let u32s = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
        let f32s = |out: &mut Vec<u8>, v: f32| out.extend_from_slice(&v.to_le_bytes());
        u32s(&mut out, VERSION);
        f32s(&mut out, self.rate);
        for j in [
            self.joints.root,
            self.joints.hips,
            self.joints.left_foot,
            self.joints.right_foot,
        ] {
            u32s(&mut out, j as u32);
        }
        for w in self.weights.groups() {
            f32s(&mut out, w);
        }
        f32s(&mut out, self.forward[0]);
        f32s(&mut out, self.forward[1]);
        u32s(&mut out, self.clips.len() as u32);
        for clip in &self.clips {
            u32s(&mut out, clip.name.len() as u32);
            out.extend_from_slice(clip.name.as_bytes());
            out.push(u8::from(clip.looping));
        }
        u32s(&mut out, self.frames.len() as u32);
        for (i, frame) in self.frames.iter().enumerate() {
            u32s(&mut out, frame.clip);
            f32s(&mut out, frame.time);
            f32s(&mut out, self.root_velocity[i][0]);
            f32s(&mut out, self.root_velocity[i][1]);
            for v in self.features[i] {
                f32s(&mut out, v);
            }
        }
        for v in self.mean.iter().chain(&self.scale) {
            f32s(&mut out, *v);
        }
        out
    }

    /// A database from [`MotionDatabase::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let mut r = Reader { bytes, at: 0 };
        if r.take(8)? != MAGIC {
            return Err("not a motion database".into());
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(format!("a motion database of version {version}"));
        }
        let rate = r.f32()?;
        let mut j = [0usize; 4];
        for slot in &mut j {
            *slot = r.u32()? as usize;
        }
        let mut w = [0.0f32; 6];
        for slot in &mut w {
            *slot = r.f32()?;
        }
        let forward = [r.f32()?, r.f32()?];
        let clip_count = r.u32()? as usize;
        let mut clips = Vec::with_capacity(clip_count.min(1 << 16));
        for _ in 0..clip_count {
            let len = r.u32()? as usize;
            let name = std::str::from_utf8(r.take(len)?)
                .map_err(|_| "a clip name that is not UTF-8".to_owned())?
                .to_owned();
            let looping = r.take(1)?[0] != 0;
            clips.push(DatabaseClip { name, looping });
        }
        let frame_count = r.u32()? as usize;
        let mut frames = Vec::with_capacity(frame_count.min(1 << 20));
        let mut root_velocity = Vec::with_capacity(frame_count.min(1 << 20));
        let mut features = Vec::with_capacity(frame_count.min(1 << 20));
        for _ in 0..frame_count {
            let clip = r.u32()?;
            if clip as usize >= clips.len() {
                return Err("a frame of a clip the database has not got".into());
            }
            let time = r.f32()?;
            root_velocity.push([r.f32()?, r.f32()?]);
            let mut f = [0.0f32; FEATURES];
            for slot in &mut f {
                *slot = r.f32()?;
            }
            frames.push(FrameRef { clip, time });
            features.push(f);
        }
        let mut mean = [0.0f32; FEATURES];
        let mut scale = [0.0f32; FEATURES];
        for slot in mean.iter_mut().chain(&mut scale) {
            *slot = r.f32()?;
        }
        if r.at != bytes.len() {
            return Err("a motion database with bytes left over".into());
        }
        let mut database = Self {
            rate,
            joints: MatchJoints {
                root: j[0],
                hips: j[1],
                left_foot: j[2],
                right_foot: j[3],
            },
            weights: FeatureWeights {
                foot_position: w[0],
                foot_velocity: w[1],
                hip_position: w[2],
                hip_velocity: w[3],
                trajectory_position: w[4],
                trajectory_direction: w[5],
            },
            forward,
            clips,
            frames,
            root_velocity,
            features,
            mean,
            scale,
            ranges: Vec::new(),
            bounds: Vec::new(),
        };
        database.index();
        Ok(database)
    }
}

/// Reads a database's bytes front to back.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let slice = self
            .bytes
            .get(self.at..self.at.saturating_add(n))
            .ok_or_else(|| "a motion database cut short".to_owned())?;
        self.at += n;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, String> {
        self.take(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self) -> Result<f32, String> {
        self.take(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

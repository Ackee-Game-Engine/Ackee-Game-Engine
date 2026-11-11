//! 2D skeletons: bones in a hierarchy, slots that show an image or a mesh on a bone, IK
//! constraints, and clips that move the bones, bend the meshes and fire events over time,
//! imported from DragonBones JSON (MIT-licensed format and runtimes; the editor exports it).
//!
//! Positions are in pixels of the source art, y up (DragonBones' y down is turned over on
//! import, and with it the sense of its rotations). A pose is each bone's world transform as
//! a 2D affine matrix, which the engine multiplies under the entity's transform.
//!
//! Read from DragonBones 5.x:
//!
//! - bones, with their lengths, and slots with the default skin's first display: an image, or
//!   a mesh (vertices, UVs, triangles and, for a skinned mesh, each vertex's bones and
//!   weights);
//! - IK constraints of one bone or two ([`Ik`]), applied after the clip's pose;
//! - animations' translate, rotate and scale frames, and mesh deform (`ffd`) frames, each
//!   held, tweened linearly, eased by `tweenEasing` as DragonBones eases, or along a `curve`
//!   ([`Tween`]);
//! - animations' events and sounds ([`ClipEvent`]), found between two times with
//!   [`Clip::events_between`].
//!
//! Not read: skews that are not rotations, armature displays, bounding boxes, IK and colour
//! timelines, and every skin but the first.

use serde::{Deserialize, Serialize};

/// A 2D affine transform: `[a, b, c, d, tx, ty]`, mapping `(x, y)` to
/// `(a x + c y + tx, b x + d y + ty)`.
pub type Affine = [f32; 6];

pub const IDENTITY: Affine = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `outer` after `inner`.
pub fn mul(outer: Affine, inner: Affine) -> Affine {
    let [a, b, c, d, tx, ty] = outer;
    let [e, f, g, h, ux, uy] = inner;
    [
        a * e + c * f,
        b * e + d * f,
        a * g + c * h,
        b * g + d * h,
        a * ux + c * uy + tx,
        b * ux + d * uy + ty,
    ]
}

/// A point through a transform.
pub fn apply(m: Affine, p: [f32; 2]) -> [f32; 2] {
    [
        m[0] * p[0] + m[2] * p[1] + m[4],
        m[1] * p[0] + m[3] * p[1] + m[5],
    ]
}

/// The transform that undoes `m` (the identity for one that cannot be undone).
pub fn invert(m: Affine) -> Affine {
    let [a, b, c, d, tx, ty] = m;
    let det = a * d - b * c;
    if det == 0.0 {
        return IDENTITY;
    }
    let (ia, ib, ic, id) = (d / det, -b / det, -c / det, a / det);
    [ia, ib, ic, id, -(ia * tx + ic * ty), -(ib * tx + id * ty)]
}

/// A bone's or a display's local transform.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Local {
    pub x: f32,
    pub y: f32,
    /// Radians, counter-clockwise.
    pub rotation: f32,
    pub scale: [f32; 2],
}

impl Default for Local {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            rotation: 0.0,
            scale: [1.0, 1.0],
        }
    }
}

impl Local {
    pub fn matrix(&self) -> Affine {
        let (s, c) = self.rotation.sin_cos();
        [
            c * self.scale[0],
            s * self.scale[0],
            -s * self.scale[1],
            c * self.scale[1],
            self.x,
            self.y,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bone {
    pub name: String,
    /// Its parent, earlier in the list.
    pub parent: Option<usize>,
    pub setup: Local,
    /// Pixels along its x axis to its tip, which two-bone IK reaches with.
    #[serde(default)]
    pub length: f32,
}

/// One bone's hold on a skinned mesh's vertex.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeshWeight {
    pub bone: usize,
    pub weight: f32,
    /// The vertex in the bone's space at the setup pose (y up).
    pub point: [f32; 2],
}

/// A mesh a slot shows instead of a rectangle: triangles of its image, bent by its bones.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mesh {
    /// Each vertex in the slot's display space (y up). A skinned mesh is placed by its
    /// [`Mesh::weights`] instead.
    pub vertices: Vec<[f32; 2]>,
    /// Each vertex's place in the image: 0 to 1, v down.
    pub uvs: Vec<[f32; 2]>,
    /// Three vertex indices a triangle.
    pub triangles: Vec<u32>,
    /// Each vertex's bones, for a skinned mesh; empty for one that moves with its slot.
    pub weights: Vec<Vec<MeshWeight>>,
}

impl Mesh {
    /// How many numbers a deform frame of this mesh has: two a vertex, or two a weight of a
    /// skinned mesh.
    pub fn deform_len(&self) -> usize {
        match self.weights.is_empty() {
            true => self.vertices.len() * 2,
            false => self.weights.iter().map(Vec::len).sum::<usize>() * 2,
        }
    }
}

/// What a slot shows: an image by name, placed on its bone, or a mesh of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub name: String,
    pub bone: usize,
    /// The image, as the sprite (or atlas entry) of that name.
    pub image: Option<String>,
    pub display: Local,
    /// Draw order: slots draw in list order.
    pub z: i32,
    /// The mesh it shows the image as, when it is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<Mesh>,
}

/// How a key moves to the next: DragonBones' `tweenEasing` and `curve`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Tween {
    /// Holds its value until the next key (no `tweenEasing`).
    Hold,
    /// Straight to the next (`tweenEasing: 0`).
    Linear,
    /// Eased in quadratically, by this much (`tweenEasing` below 0).
    QuadIn(f32),
    /// Eased out quadratically (`tweenEasing` from 0 to 1).
    QuadOut(f32),
    /// Eased in and out along a half cosine (`tweenEasing` above 1, less 1).
    QuadInOut(f32),
    /// Along cubic Béziers from (0, 0) to (1, 1) through these points: two control points a
    /// segment and the point between segments (`curve`).
    Curve(Vec<[f32; 2]>),
}

impl Tween {
    /// How far to the next key the value is `progress` (0 to 1) of the way there in time, or
    /// `None` when it holds.
    pub fn ease(&self, progress: f32) -> Option<f32> {
        let p = progress;
        let eased = |value: f32, easing: f32| (value - p) * easing + p;
        Some(match self {
            Self::Hold => return None,
            Self::Linear => p,
            Self::QuadIn(e) => eased(p * p, *e),
            Self::QuadOut(e) => eased(1.0 - (1.0 - p) * (1.0 - p), *e),
            Self::QuadInOut(e) => eased(0.5 * (1.0 - (p * std::f32::consts::PI).cos()), *e),
            Self::Curve(points) => bezier_ease(points, p),
        })
    }
}

/// The curve's height where it is `x` across, for points as [`Tween::Curve`] keeps them.
fn bezier_ease(points: &[[f32; 2]], x: f32) -> f32 {
    let mut all = Vec::with_capacity(points.len() + 2);
    all.push([0.0, 0.0]);
    all.extend_from_slice(points);
    all.push([1.0, 1.0]);
    let x = x.clamp(0.0, 1.0);
    let segments = (all.len() - 1) / 3;
    if segments == 0 {
        return x;
    }
    let mut segment = 0;
    while segment + 1 < segments && x > all[segment * 3 + 3][0] {
        segment += 1;
    }
    let [p0, p1, p2, p3] = [0, 1, 2, 3].map(|i| all[segment * 3 + i]);
    let at = |t: f32, axis: usize| {
        let u = 1.0 - t;
        u * u * u * p0[axis]
            + 3.0 * u * u * t * p1[axis]
            + 3.0 * u * t * t * p2[axis]
            + t * t * t * p3[axis]
    };
    // The curve's x grows with t: halve the interval until t is found.
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..32 {
        let mid = 0.5 * (low + high);
        if at(mid, 0) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    at(0.5 * (low + high), 1)
}

/// Keys of one channel: `(time in seconds, value, how it moves to the next)`.
pub type Keys<T> = Vec<(f32, T, Tween)>;

/// How a clip moves one bone, as offsets from its setup pose.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BoneTrack {
    pub bone: usize,
    pub translate: Keys<[f32; 2]>,
    pub rotate: Keys<f32>,
    pub scale: Keys<[f32; 2]>,
}

/// How a clip bends one slot's mesh: offsets added to its vertices (or, skinned, to each
/// weight's point), [`Mesh::deform_len`] numbers a key, y up.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DeformTrack {
    pub slot: usize,
    pub keys: Keys<Vec<f32>>,
}

/// What a clip event is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    /// A named event (`events` or `event` on an animation's frame).
    Event,
    /// A sound to play, by name (`sound`).
    Sound,
}

/// Something a clip says happens at a time: a footstep, a sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipEvent {
    /// Seconds into the clip.
    pub time: f32,
    pub name: String,
    pub kind: EventKind,
    /// The bone it happens at, if it names one.
    pub bone: Option<usize>,
    pub ints: Vec<i32>,
    pub floats: Vec<f32>,
    pub strings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    /// Seconds.
    pub duration: f32,
    pub looping: bool,
    pub tracks: Vec<BoneTrack>,
    #[serde(default)]
    pub deforms: Vec<DeformTrack>,
    /// In time order.
    #[serde(default)]
    pub events: Vec<ClipEvent>,
}

impl Clip {
    /// The time in the clip `seconds` after it started: wrapped when it loops, held at its
    /// end when it does not.
    pub fn time_at(&self, seconds: f32) -> f32 {
        match (self.looping, self.duration > 0.0) {
            (true, true) => seconds.rem_euclid(self.duration),
            _ => seconds.clamp(0.0, self.duration.max(0.0)),
        }
    }

    /// The events between `from` and `to` seconds after the clip started (`from` included,
    /// `to` not), in the order they happen; a looping clip's events come round every loop.
    pub fn events_between(&self, from: f32, to: f32) -> Vec<&ClipEvent> {
        if to <= from || self.events.is_empty() {
            return Vec::new();
        }
        if !self.looping || self.duration <= 0.0 {
            return self
                .events
                .iter()
                .filter(|e| (from..to).contains(&e.time))
                .collect();
        }
        let mut out = Vec::new();
        let (first, last) = (
            (from / self.duration).floor() as i64,
            (to / self.duration).floor() as i64,
        );
        for lap in first..=last {
            let start = lap as f32 * self.duration;
            out.extend(
                self.events
                    .iter()
                    .filter(|e| (from..to).contains(&(start + e.time))),
            );
        }
        out
    }
}

/// An IK constraint: `bone` (with its parent when `chain` is 1) turns so that it points at,
/// or its tip reaches, `target`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ik {
    pub name: String,
    /// The bone at the end of the chain.
    pub bone: usize,
    pub target: usize,
    /// 0: the bone alone points at the target. 1: the bone and its parent bend to reach it.
    pub chain: u32,
    /// Which way a two-bone chain bends: clockwise on screen, as DragonBones' positive angles
    /// turn, or the other way.
    pub bend_positive: bool,
    /// How much of the turn is taken: 0 to 1.
    pub weight: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skeleton {
    pub name: String,
    pub bones: Vec<Bone>,
    pub slots: Vec<Slot>,
    pub clips: Vec<Clip>,
    /// Applied in order after a clip's pose.
    #[serde(default)]
    pub ik: Vec<Ik>,
}

fn sample<T: Clone>(keys: &Keys<T>, time: f32, lerp: impl Fn(&T, &T, f32) -> T) -> Option<T> {
    let first = keys.first()?;
    if time <= first.0 {
        return Some(first.1.clone());
    }
    let i = keys.partition_point(|k| k.0 <= time) - 1;
    let (t0, v0, tween) = &keys[i];
    match keys.get(i + 1) {
        Some((t1, v1, _)) if t1 > t0 => match tween.ease((time - t0) / (t1 - t0)) {
            Some(p) => Some(lerp(v0, v1, p)),
            None => Some(v0.clone()),
        },
        _ => Some(v0.clone()),
    }
}

fn lerp2(a: &[f32; 2], b: &[f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// An angle wrapped to (-π, π].
fn wrap(angle: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    let a = angle.rem_euclid(tau);
    if a > std::f32::consts::PI { a - tau } else { a }
}

/// The angle of a transform's x axis.
fn angle_of(m: Affine) -> f32 {
    m[1].atan2(m[0])
}

impl Skeleton {
    pub fn clip(&self, name: &str) -> Option<&Clip> {
        self.clips.iter().find(|c| c.name == name)
    }

    pub fn bone(&self, name: &str) -> Option<usize> {
        self.bones.iter().position(|b| b.name == name)
    }

    /// Every bone's local transform `seconds` into `clip` (the setup pose with no clip).
    pub fn local_pose(&self, clip: Option<&Clip>, seconds: f32) -> Vec<Local> {
        let mut pose: Vec<Local> = self.bones.iter().map(|b| b.setup).collect();
        let Some(clip) = clip else {
            return pose;
        };
        let time = clip.time_at(seconds);
        for track in &clip.tracks {
            let Some(local) = pose.get_mut(track.bone) else {
                continue;
            };
            if let Some([x, y]) = sample(&track.translate, time, lerp2) {
                local.x += x;
                local.y += y;
            }
            if let Some(r) = sample(&track.rotate, time, |a, b, t| a + (b - a) * t) {
                local.rotation += r;
            }
            if let Some([sx, sy]) = sample(&track.scale, time, lerp2) {
                local.scale = [local.scale[0] * sx, local.scale[1] * sy];
            }
        }
        pose
    }

    /// Every bone's world transform for a local pose.
    pub fn world_pose(&self, locals: &[Local]) -> Vec<Affine> {
        let mut world: Vec<Affine> = Vec::with_capacity(self.bones.len());
        for (bone, local) in self.bones.iter().zip(locals) {
            let parent = bone
                .parent
                .and_then(|p| world.get(p).copied())
                .unwrap_or(IDENTITY);
            world.push(mul(parent, local.matrix()));
        }
        world
    }

    /// Every bone's world transform `seconds` into `clip`, with the IK constraints applied:
    /// what the engine draws.
    pub fn pose(&self, clip: Option<&Clip>, seconds: f32) -> Vec<Affine> {
        let mut locals = self.local_pose(clip, seconds);
        let mut world = self.world_pose(&locals);
        for ik in &self.ik {
            if self.solve_ik(ik, &mut locals, &world) {
                world = self.world_pose(&locals);
            }
        }
        world
    }

    /// How a bone's local rotation turns its world angle: the same way, or (under a parent
    /// that mirrors) the other.
    fn turn_sense(&self, bone: usize, world: &[Affine]) -> f32 {
        let parent = self.bones[bone]
            .parent
            .and_then(|p| world.get(p).copied())
            .unwrap_or(IDENTITY);
        if parent[0] * parent[3] - parent[1] * parent[2] < 0.0 {
            -1.0
        } else {
            1.0
        }
    }

    /// Turns the chain's bones toward the target in `locals`; false when it names a bone
    /// that is not there.
    fn solve_ik(&self, ik: &Ik, locals: &mut [Local], world: &[Affine]) -> bool {
        let (Some(&end), Some(&target)) = (world.get(ik.bone), world.get(ik.target)) else {
            return false;
        };
        let goal = [target[4], target[5]];
        let weight = ik.weight.clamp(0.0, 1.0);
        let parent = self.bones[ik.bone].parent;
        if ik.chain >= 1
            && let Some(parent) = parent
        {
            let root = world[parent];
            let (p, c) = ([root[4], root[5]], [end[4], end[5]]);
            let a = ((c[0] - p[0]).powi(2) + (c[1] - p[1]).powi(2)).sqrt();
            let b = self.bones[ik.bone].length * (end[0] * end[0] + end[1] * end[1]).sqrt();
            let d = ((goal[0] - p[0]).powi(2) + (goal[1] - p[1]).powi(2)).sqrt();
            if a > 0.0 && d > 0.0 {
                let cos = ((a * a + d * d - b * b) / (2.0 * a * d)).clamp(-1.0, 1.0);
                // Clockwise on screen is a negative angle with y up.
                let bend = if ik.bend_positive { -1.0 } else { 1.0 } * cos.acos();
                let toward = (goal[1] - p[1]).atan2(goal[0] - p[0]);
                let now = (c[1] - p[1]).atan2(c[0] - p[0]);
                let turn = wrap(toward + bend - now) * weight * self.turn_sense(parent, world);
                locals[parent].rotation += turn;
            }
            let world = self.world_pose(locals);
            self.point_at(ik.bone, goal, weight, locals, &world);
            return true;
        }
        self.point_at(ik.bone, goal, weight, locals, world);
        true
    }

    /// Turns one bone so that its x axis points at `goal`, by `weight` of the turn.
    fn point_at(
        &self,
        bone: usize,
        goal: [f32; 2],
        weight: f32,
        locals: &mut [Local],
        world: &[Affine],
    ) {
        let m = world[bone];
        let toward = (goal[1] - m[5]).atan2(goal[0] - m[4]);
        let turn = wrap(toward - angle_of(m)) * weight * self.turn_sense(bone, world);
        locals[bone].rotation += turn;
    }

    /// Each slot's image placement for a world pose, in draw order.
    pub fn slot_transforms(&self, world: &[Affine]) -> Vec<(usize, Affine)> {
        let mut order: Vec<usize> = (0..self.slots.len()).collect();
        order.sort_by_key(|&i| (self.slots[i].z, i));
        order
            .into_iter()
            .map(|i| {
                let slot = &self.slots[i];
                let bone = world.get(slot.bone).copied().unwrap_or(IDENTITY);
                (i, mul(bone, slot.display.matrix()))
            })
            .collect()
    }

    /// A slot's mesh deform offsets `seconds` into `clip`, when the clip bends it.
    pub fn deform(&self, clip: Option<&Clip>, seconds: f32, slot: usize) -> Option<Vec<f32>> {
        let clip = clip?;
        let track = clip.deforms.iter().find(|d| d.slot == slot)?;
        sample(&track.keys, clip.time_at(seconds), |a, b, t| {
            a.iter()
                .zip(b)
                .map(|(a, b)| a + (b - a) * t)
                .collect::<Vec<f32>>()
        })
    }

    /// A mesh slot's vertices in the skeleton's space for a world pose, bent by `deform`
    /// (from [`Skeleton::deform`]); `None` for a slot that shows an image.
    pub fn mesh_vertices(
        &self,
        slot: usize,
        world: &[Affine],
        deform: Option<&[f32]>,
    ) -> Option<Vec<[f32; 2]>> {
        let slot = self.slots.get(slot)?;
        let mesh = slot.mesh.as_ref()?;
        let offset = |i: usize| {
            deform.map_or([0.0, 0.0], |d| {
                [
                    d.get(2 * i).copied().unwrap_or(0.0),
                    d.get(2 * i + 1).copied().unwrap_or(0.0),
                ]
            })
        };
        if mesh.weights.is_empty() {
            let bone = world.get(slot.bone).copied().unwrap_or(IDENTITY);
            let m = mul(bone, slot.display.matrix());
            return Some(
                mesh.vertices
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let o = offset(i);
                        apply(m, [v[0] + o[0], v[1] + o[1]])
                    })
                    .collect(),
            );
        }
        let mut entry = 0;
        Some(
            mesh.weights
                .iter()
                .map(|weights| {
                    let mut at = [0.0f32; 2];
                    for w in weights {
                        let o = offset(entry);
                        entry += 1;
                        let bone = world.get(w.bone).copied().unwrap_or(IDENTITY);
                        let p = apply(bone, [w.point[0] + o[0], w.point[1] + o[1]]);
                        at[0] += p[0] * w.weight;
                        at[1] += p[1] * w.weight;
                    }
                    at
                })
                .collect(),
        )
    }

    /// Reads a DragonBones JSON file (format 5.x): the first armature's bones, slots, IK
    /// constraints, the default skin's first display of each slot (an image or a mesh), and
    /// its animations' translate, rotate, scale and deform frames and their events. Frames
    /// tween as their `tweenEasing` or `curve` says; frames with neither hold.
    pub fn from_dragonbones(json: &str) -> Result<Self, String> {
        let file: db::File =
            serde_json::from_str(json).map_err(|e| format!("not DragonBones JSON: {e}"))?;
        let armature = file
            .armature
            .into_iter()
            .next()
            .ok_or("the file has no armature")?;
        let fps = armature
            .frame_rate
            .or(file.frame_rate)
            .unwrap_or(24.0)
            .max(1.0);
        let mut bones: Vec<Bone> = Vec::new();
        for bone in &armature.bone {
            let parent = match &bone.parent {
                Some(name) => {
                    Some(bones.iter().position(|b| &b.name == name).ok_or_else(|| {
                        format!("bone `{}`'s parent `{name}` comes after it", bone.name)
                    })?)
                }
                None => None,
            };
            bones.push(Bone {
                name: bone.name.clone(),
                parent,
                setup: bone.transform.local(),
                length: bone.length,
            });
        }
        let bone_index = |name: &str| bones.iter().position(|b| b.name == name);
        let skin = armature.skin.first();
        let mut slots = Vec::new();
        for (z, slot) in armature.slot.iter().enumerate() {
            let bone = bone_index(&slot.parent).ok_or_else(|| {
                format!(
                    "slot `{}` is on a bone `{}` that isn't there",
                    slot.name, slot.parent
                )
            })?;
            let display = skin
                .and_then(|skin| skin.slot.iter().find(|s| s.name == slot.name))
                .and_then(|s| s.display.first());
            let mesh = match display {
                Some(d) if d.kind.as_deref() == Some("mesh") => Some(
                    d.mesh(bones.len())
                        .map_err(|e| format!("slot `{}`'s mesh: {e}", slot.name))?,
                ),
                _ => None,
            };
            slots.push(Slot {
                name: slot.name.clone(),
                bone,
                image: display.map(|d| d.path.clone().unwrap_or_else(|| d.name.clone())),
                // A mesh's vertices are its display's own; only a skinned one ignores it.
                display: display.map(|d| d.transform.local()).unwrap_or_default(),
                z: z as i32,
                mesh,
            });
        }
        let mut ik = Vec::new();
        for constraint in &armature.ik {
            let find = |name: &str| {
                bone_index(name).ok_or_else(|| {
                    format!(
                        "IK `{}` names a bone `{name}` that isn't there",
                        constraint.name
                    )
                })
            };
            ik.push(Ik {
                name: constraint.name.clone(),
                bone: find(&constraint.bone)?,
                target: find(&constraint.target)?,
                chain: constraint.chain.min(1),
                bend_positive: constraint.bend_positive,
                weight: constraint.weight,
            });
        }
        let mut clips = Vec::new();
        for animation in &armature.animation {
            let mut tracks = Vec::new();
            for timeline in &animation.bone {
                let bone = bone_index(&timeline.name).ok_or_else(|| {
                    format!(
                        "animation `{}` moves a bone `{}` that isn't there",
                        animation.name, timeline.name
                    )
                })?;
                let keys = |frames: &[db::Frame], value: &dyn Fn(&db::Frame) -> [f32; 2]| {
                    let mut t = 0.0;
                    frames
                        .iter()
                        .map(|f| {
                            let key = (t / fps, value(f), f.tween());
                            t += f.duration;
                            key
                        })
                        .collect::<Vec<_>>()
                };
                tracks.push(BoneTrack {
                    bone,
                    translate: keys(&timeline.translate_frame, &|f| {
                        let [x, y] = f.offset();
                        [x, -y]
                    }),
                    rotate: keys(&timeline.rotate_frame, &|f| [-f.rotate.to_radians(), 0.0])
                        .into_iter()
                        .map(|(t, v, tw)| (t, v[0], tw))
                        .collect(),
                    scale: keys(&timeline.scale_frame, &|f| [f.x_or_one(), f.y_or_one()]),
                });
            }
            let mut deforms = Vec::new();
            for timeline in &animation.ffd {
                let slot = slots
                    .iter()
                    .position(|s| s.name == timeline.slot)
                    .ok_or_else(|| {
                        format!(
                            "animation `{}` bends a slot `{}` that isn't there",
                            animation.name, timeline.slot
                        )
                    })?;
                let Some(mesh) = &slots[slot].mesh else {
                    return Err(format!(
                        "animation `{}` bends slot `{}`, which shows no mesh",
                        animation.name, timeline.slot
                    ));
                };
                let len = mesh.deform_len();
                let mut t = 0.0;
                let keys = timeline
                    .frame
                    .iter()
                    .map(|f| {
                        let mut offsets = vec![0.0; len];
                        for (j, &v) in f.vertices.iter().enumerate() {
                            let at = f.offset + j;
                            if let Some(o) = offsets.get_mut(at) {
                                // Odd numbers are y, down in DragonBones.
                                *o = if at % 2 == 1 { -v } else { v };
                            }
                        }
                        let key = (t / fps, offsets, f.tween());
                        t += f.duration;
                        key
                    })
                    .collect();
                deforms.push(DeformTrack { slot, keys });
            }
            let mut events = Vec::new();
            let mut t = 0.0;
            for frame in &animation.frame {
                let time = t / fps;
                for event in &frame.events {
                    events.push(ClipEvent {
                        time,
                        name: event.name.clone(),
                        kind: EventKind::Event,
                        bone: event.bone.as_deref().and_then(bone_index),
                        ints: event.ints.clone(),
                        floats: event.floats.clone(),
                        strings: event.strings.clone(),
                    });
                }
                let named = [
                    (frame.event.as_ref(), EventKind::Event),
                    (frame.sound.as_ref(), EventKind::Sound),
                ];
                for (name, kind) in named {
                    if let Some(name) = name {
                        events.push(ClipEvent {
                            time,
                            name: name.clone(),
                            kind,
                            bone: frame.bone.as_deref().and_then(bone_index),
                            ints: Vec::new(),
                            floats: Vec::new(),
                            strings: Vec::new(),
                        });
                    }
                }
                t += frame.duration;
            }
            clips.push(Clip {
                name: animation.name.clone(),
                duration: animation.duration / fps,
                looping: animation.play_times == 0,
                tracks,
                deforms,
                events,
            });
        }
        Ok(Self {
            name: armature.name,
            bones,
            slots,
            clips,
            ik,
        })
    }
}

/// The parts of DragonBones' JSON that are read.
mod db {
    use serde::Deserialize;

    use super::{Affine, IDENTITY, Local, Mesh, MeshWeight, Tween, apply, invert};

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct File {
        pub frame_rate: Option<f32>,
        #[serde(default)]
        pub armature: Vec<Armature>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Armature {
        #[serde(default)]
        pub name: String,
        pub frame_rate: Option<f32>,
        #[serde(default)]
        pub bone: Vec<BoneDesc>,
        #[serde(default)]
        pub slot: Vec<SlotDesc>,
        #[serde(default)]
        pub skin: Vec<Skin>,
        #[serde(default)]
        pub ik: Vec<IkDesc>,
        #[serde(default)]
        pub animation: Vec<Animation>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    pub struct Transform {
        pub x: f32,
        pub y: f32,
        pub sk_y: f32,
        pub sc_x: f32,
        pub sc_y: f32,
    }

    impl Default for Transform {
        fn default() -> Self {
            Self {
                x: 0.0,
                y: 0.0,
                sk_y: 0.0,
                sc_x: 1.0,
                sc_y: 1.0,
            }
        }
    }

    impl Transform {
        /// y down and clockwise degrees to y up and counter-clockwise radians.
        pub fn local(&self) -> Local {
            Local {
                x: self.x,
                y: -self.y,
                rotation: -self.sk_y.to_radians(),
                scale: [self.sc_x, self.sc_y],
            }
        }
    }

    #[derive(Deserialize)]
    pub struct BoneDesc {
        pub name: String,
        pub parent: Option<String>,
        #[serde(default)]
        pub transform: Transform,
        #[serde(default)]
        pub length: f32,
    }

    #[derive(Deserialize)]
    pub struct SlotDesc {
        pub name: String,
        pub parent: String,
    }

    #[derive(Deserialize)]
    pub struct Skin {
        #[serde(default)]
        pub slot: Vec<SkinSlot>,
    }

    #[derive(Deserialize)]
    pub struct SkinSlot {
        pub name: String,
        #[serde(default)]
        pub display: Vec<Display>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Display {
        pub name: String,
        /// The image's name where it differs from the display's.
        pub path: Option<String>,
        #[serde(rename = "type")]
        pub kind: Option<String>,
        #[serde(default)]
        pub transform: Transform,
        #[serde(default)]
        pub vertices: Vec<f32>,
        #[serde(default)]
        pub uvs: Vec<f32>,
        #[serde(default)]
        pub triangles: Vec<u32>,
        #[serde(default)]
        pub weights: Vec<f32>,
        #[serde(default)]
        pub slot_pose: Vec<f32>,
        #[serde(default)]
        pub bone_pose: Vec<f32>,
    }

    /// A DragonBones matrix (y down) from six numbers.
    fn matrix(values: &[f32]) -> Affine {
        match values {
            [a, b, c, d, tx, ty, ..] => [*a, *b, *c, *d, *tx, *ty],
            _ => IDENTITY,
        }
    }

    impl Display {
        /// The mesh, y up; a skinned one's vertices bound to their bones as the setup pose
        /// (`bonePose`) has them, as DragonBones' runtimes bind them.
        pub fn mesh(&self, bones: usize) -> Result<Mesh, String> {
            let count = self.vertices.len() / 2;
            if !self.vertices.len().is_multiple_of(2) || self.uvs.len() != self.vertices.len() {
                return Err(format!(
                    "{} vertex numbers and {} UV numbers",
                    self.vertices.len(),
                    self.uvs.len()
                ));
            }
            if !self.triangles.len().is_multiple_of(3)
                || self.triangles.iter().any(|&t| t as usize >= count)
            {
                return Err("its triangles name vertices it does not have".into());
            }
            let mut mesh = Mesh {
                vertices: self.vertices.chunks(2).map(|v| [v[0], -v[1]]).collect(),
                uvs: self.uvs.chunks(2).map(|v| [v[0], v[1]]).collect(),
                triangles: self.triangles.clone(),
                weights: Vec::new(),
            };
            if self.weights.is_empty() {
                return Ok(mesh);
            }
            let slot_pose = matrix(&self.slot_pose);
            let mut poses = vec![None; bones];
            for pose in self.bone_pose.chunks(7) {
                if let [index, rest @ ..] = pose
                    && let Some(slot) = poses.get_mut(*index as usize)
                {
                    *slot = Some(matrix(rest));
                }
            }
            let mut at = 0;
            let mut next = || {
                let value = self.weights.get(at).copied();
                at += 1;
                value.ok_or("its weights end early")
            };
            for vertex in self.vertices.chunks(2) {
                let armature = apply(slot_pose, [vertex[0], vertex[1]]);
                let n = next()? as usize;
                let mut weights = Vec::with_capacity(n);
                for _ in 0..n {
                    let bone = next()? as usize;
                    let weight = next()?;
                    let pose =
                        poses.get(bone).copied().flatten().ok_or_else(|| {
                            format!("bone {bone} weighs a vertex but has no pose")
                        })?;
                    let local = apply(invert(pose), armature);
                    weights.push(MeshWeight {
                        bone,
                        weight,
                        point: [local[0], -local[1]],
                    });
                }
                mesh.weights.push(weights);
            }
            Ok(mesh)
        }
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct IkDesc {
        #[serde(default)]
        pub name: String,
        pub bone: String,
        pub target: String,
        #[serde(default)]
        pub chain: u32,
        #[serde(default = "yes")]
        pub bend_positive: bool,
        #[serde(default = "one")]
        pub weight: f32,
    }

    fn yes() -> bool {
        true
    }

    fn one() -> f32 {
        1.0
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Animation {
        pub name: String,
        #[serde(default)]
        pub duration: f32,
        #[serde(default)]
        pub play_times: u32,
        #[serde(default)]
        pub bone: Vec<BoneTimeline>,
        #[serde(default, alias = "deform")]
        pub ffd: Vec<DeformTimeline>,
        /// The animation's own frames: its events and sounds.
        #[serde(default)]
        pub frame: Vec<ActionFrame>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct BoneTimeline {
        pub name: String,
        #[serde(default)]
        pub translate_frame: Vec<Frame>,
        #[serde(default)]
        pub rotate_frame: Vec<Frame>,
        #[serde(default)]
        pub scale_frame: Vec<Frame>,
    }

    #[derive(Deserialize)]
    pub struct DeformTimeline {
        pub slot: String,
        #[serde(default)]
        pub frame: Vec<DeformFrame>,
    }

    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    pub struct DeformFrame {
        pub duration: f32,
        pub tween_easing: Option<f32>,
        pub curve: Vec<f32>,
        pub offset: usize,
        pub vertices: Vec<f32>,
    }

    impl DeformFrame {
        pub fn tween(&self) -> Tween {
            tween(self.tween_easing, &self.curve)
        }
    }

    #[derive(Deserialize, Default)]
    #[serde(default)]
    pub struct ActionFrame {
        pub duration: f32,
        pub events: Vec<EventDesc>,
        pub event: Option<String>,
        pub sound: Option<String>,
        pub bone: Option<String>,
    }

    #[derive(Deserialize, Default)]
    #[serde(default)]
    pub struct EventDesc {
        pub name: String,
        pub bone: Option<String>,
        pub ints: Vec<i32>,
        pub floats: Vec<f32>,
        pub strings: Vec<String>,
    }

    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    pub struct Frame {
        pub duration: f32,
        pub tween_easing: Option<f32>,
        pub curve: Vec<f32>,
        pub x: Option<f32>,
        pub y: Option<f32>,
        pub rotate: f32,
    }

    /// How DragonBones' runtimes read a frame's tween: a curve first, then `tweenEasing`
    /// (none holds, 0 is straight, below 0 eases in, up to 1 eases out, above 1 both).
    fn tween(easing: Option<f32>, curve: &[f32]) -> Tween {
        if curve.len() >= 4 {
            return Tween::Curve(curve.as_chunks::<2>().0.to_vec());
        }
        match easing {
            None => Tween::Hold,
            Some(0.0) => Tween::Linear,
            Some(e) if e < 0.0 => Tween::QuadIn(-e),
            Some(e) if e <= 1.0 => Tween::QuadOut(e),
            Some(e) => Tween::QuadInOut(e - 1.0),
        }
    }

    impl Frame {
        pub fn tween(&self) -> Tween {
            tween(self.tween_easing, &self.curve)
        }

        pub fn x_or_one(&self) -> f32 {
            self.x.unwrap_or(1.0)
        }

        pub fn y_or_one(&self) -> f32 {
            self.y.unwrap_or(1.0)
        }

        /// Translate frames read x and y as offsets, zero when absent.
        pub fn offset(&self) -> [f32; 2] {
            [self.x.unwrap_or(0.0), self.y.unwrap_or(0.0)]
        }
    }
}

/// A 2D skeleton on an entity, as a scene says it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Skeleton2dDesc {
    /// The DragonBones JSON (`*_ske.json`), relative to the asset directory.
    pub file: String,
    /// Where the slots' images are: `<images>/<image name>.png`, relative to the asset
    /// directory.
    pub images: String,
    /// The clip that plays from the start.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// Source pixels a world unit.
    pub pixels_per_unit: f32,
    /// The sprite layer of its first slot; the rest draw above it in slot order.
    pub layer: i32,
}

impl Default for Skeleton2dDesc {
    fn default() -> Self {
        Self {
            file: String::new(),
            images: String::new(),
            clip: None,
            pixels_per_unit: 100.0,
            layer: 0,
        }
    }
}

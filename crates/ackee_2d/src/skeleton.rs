//! 2D skeletons: bones in a hierarchy, slots that show an image on a bone, and clips that
//! move the bones over time, imported from DragonBones JSON (MIT-licensed format and
//! runtimes; the editor exports it).
//!
//! Positions are in pixels of the source art, y up (DragonBones' y down is turned over on
//! import, and with it the sense of its rotations). A pose is each bone's world transform as
//! a 2D affine matrix, which the engine multiplies under the entity's transform.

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
}

/// What a slot shows: an image by name, placed on its bone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub name: String,
    pub bone: usize,
    /// The image, as the sprite (or atlas entry) of that name.
    pub image: Option<String>,
    pub display: Local,
    /// Draw order: slots draw in list order.
    pub z: i32,
}

/// Keys of one channel: `(time in seconds, value, tweened to the next)`.
pub type Keys<T> = Vec<(f32, T, bool)>;

/// How a clip moves one bone, as offsets from its setup pose.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BoneTrack {
    pub bone: usize,
    pub translate: Keys<[f32; 2]>,
    pub rotate: Keys<f32>,
    pub scale: Keys<[f32; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    /// Seconds.
    pub duration: f32,
    pub looping: bool,
    pub tracks: Vec<BoneTrack>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skeleton {
    pub name: String,
    pub bones: Vec<Bone>,
    pub slots: Vec<Slot>,
    pub clips: Vec<Clip>,
}

fn sample<T: Copy>(keys: &Keys<T>, time: f32, lerp: impl Fn(T, T, f32) -> T) -> Option<T> {
    let first = keys.first()?;
    if time <= first.0 {
        return Some(first.1);
    }
    let i = keys.partition_point(|k| k.0 <= time) - 1;
    let (t0, v0, tween) = keys[i];
    match keys.get(i + 1) {
        Some(&(t1, v1, _)) if tween && t1 > t0 => Some(lerp(v0, v1, (time - t0) / (t1 - t0))),
        _ => Some(v0),
    }
}

fn lerp2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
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
        let time = match (clip.looping, clip.duration > 0.0) {
            (true, true) => seconds.rem_euclid(clip.duration),
            _ => seconds.clamp(0.0, clip.duration.max(0.0)),
        };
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

    /// Reads a DragonBones JSON file (format 5.x): the first armature's bones, slots, the
    /// default skin's first display of each slot, and its animations' translate, rotate and
    /// scale frames. Frames with `tweenEasing` tween linearly to the next; frames without it
    /// hold. Curves, skews that are not rotations, meshes, IK and events are not read.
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
            slots.push(Slot {
                name: slot.name.clone(),
                bone,
                image: display.map(|d| d.name.clone()),
                display: display.map(|d| d.transform.local()).unwrap_or_default(),
                z: z as i32,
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
                            let key = (t / fps, value(f), f.tween_easing.is_some());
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
            clips.push(Clip {
                name: animation.name.clone(),
                duration: animation.duration / fps,
                looping: animation.play_times == 0,
                tracks,
            });
        }
        Ok(Self {
            name: armature.name,
            bones,
            slots,
            clips,
        })
    }
}

/// The parts of DragonBones' JSON that are read.
mod db {
    use serde::Deserialize;

    use super::Local;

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
    pub struct Display {
        pub name: String,
        #[serde(default)]
        pub transform: Transform,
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

    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase", default)]
    pub struct Frame {
        pub duration: f32,
        pub tween_easing: Option<f32>,
        pub x: Option<f32>,
        pub y: Option<f32>,
        pub rotate: f32,
    }

    impl Frame {
        pub fn x_or_one(&self) -> f32 {
            self.x.unwrap_or(1.0)
        }
        pub fn y_or_one(&self) -> f32 {
            self.y.unwrap_or(1.0)
        }
    }

    // Translate frames read x and y as offsets, zero when absent.
    impl Frame {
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

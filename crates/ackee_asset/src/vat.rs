//! Vertex animation textures (Phase 63b): a skinned mesh's clips baked into two textures, the
//! position and the normal of every vertex at every frame, so that thousands of instances
//! play animation with no skeleton at all. This is how Phase 67's crowds are drawn.
//!
//! The textures are RGBA32F, `VAT_WIDTH` texels wide. Texel `i = frame * vertex_count + vertex`
//! is at `(i % width, i / width)`, so a mesh of any size fits under the device's width limit.
//! A frame's positions and normals are in the mesh's own space, as skinning on the GPU would
//! put them (the skeleton's root transform included). Clips sit one after another in the
//! frames: [`VatClip`] says where each starts, how many frames it has and at what rate.
//!
//! Baking is plain arithmetic on `f32`, in vertex and frame order, so a bake is the same on
//! every machine.

use glam::{Mat4, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::MeshData;
use crate::animation::{AnimationClip, Skeleton};

/// Texels per row of a vertex animation texture.
pub const VAT_WIDTH: u32 = 4096;

/// One clip's frames in a [`VatAsset`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VatClip {
    pub name: String,
    /// The clip's first frame among all the frames.
    pub start: u32,
    pub frames: u32,
    /// Frames a second it was sampled at.
    pub fps: f32,
}

/// A mesh's clips, baked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VatAsset {
    pub vertex_count: u32,
    /// Every clip's frames, one after another.
    pub frame_count: u32,
    pub clips: Vec<VatClip>,
    /// `frame_count * vertex_count` positions (w is 1).
    pub positions: Vec<[f32; 4]>,
    /// The same number of normals (w is 0).
    pub normals: Vec<[f32; 4]>,
    /// The box every frame's positions fit in, for culling.
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

impl VatAsset {
    /// The textures' size: `VAT_WIDTH` (or less, for a small mesh) by as many rows as it takes.
    pub fn texture_size(&self) -> (u32, u32) {
        let texels = u64::from(self.frame_count) * u64::from(self.vertex_count);
        let width = (texels.min(u64::from(VAT_WIDTH)) as u32).max(1);
        let height = texels.div_ceil(u64::from(width)).max(1) as u32;
        (width, height)
    }

    /// A clip by name.
    pub fn clip(&self, name: &str) -> Option<&VatClip> {
        self.clips.iter().find(|c| c.name == name)
    }

    /// One frame's positions.
    pub fn frame_positions(&self, frame: u32) -> &[[f32; 4]] {
        let n = self.vertex_count as usize;
        let at = frame.min(self.frame_count.saturating_sub(1)) as usize * n;
        &self.positions[at..at + n]
    }

    /// The textures' texels, row by row, padded out to the last row: (positions, normals).
    pub fn texels(&self) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let (w, h) = self.texture_size();
        let total = (w * h) as usize;
        let pad = |data: &[[f32; 4]]| {
            let mut out = data.to_vec();
            out.resize(total, [0.0; 4]);
            out
        };
        (pad(&self.positions), pad(&self.normals))
    }
}

/// The skinning matrix of a vertex: its influences' palette matrices, weighted.
fn blend(palette: &[Mat4], influences: &[(u16, f32); 12]) -> Option<Mat4> {
    let mut total = 0.0;
    let mut m = Mat4::ZERO;
    for &(joint, weight) in influences {
        if weight <= 0.0 {
            continue;
        }
        let joint = palette.get(joint as usize)?;
        m += *joint * weight;
        total += weight;
    }
    (total > 0.0).then(|| m * (1.0 / total))
}

/// The mesh skinned by `palette`: (positions, normals), in the mesh's space.
pub fn skin(mesh: &MeshData, palette: &[Mat4]) -> (Vec<Vec3>, Vec<Vec3>) {
    let mut positions = Vec::with_capacity(mesh.positions.len());
    let mut normals = Vec::with_capacity(mesh.positions.len());
    for v in 0..mesh.positions.len() {
        let p = Vec3::from(mesh.positions[v]);
        let n = mesh.normals.get(v).map_or(Vec3::Y, |n| Vec3::from(*n));
        match blend(palette, &mesh.influences(v)) {
            Some(m) => {
                positions.push(m.transform_point3(p));
                normals.push(m.transform_vector3(n).normalize_or(Vec3::Y));
            }
            None => {
                positions.push(p);
                normals.push(n);
            }
        }
    }
    (positions, normals)
}

/// The skinning palette of `clip` at `time` on `skeleton`.
pub fn palette_at(skeleton: &Skeleton, clip: &AnimationClip, time: f32) -> Vec<Mat4> {
    let mut poses = skeleton.rest_pose();
    clip.sample(time, &mut poses);
    skeleton.palette(&poses)
}

/// Bakes `clips` (each with the rate to sample it at) of a skinned `mesh`. A clip of duration
/// `d` at `fps` gets `floor(d * fps) + 1` frames, its last at its end.
pub fn bake(
    mesh: &MeshData,
    skeleton: &Skeleton,
    clips: &[(&AnimationClip, f32)],
) -> Result<VatAsset, String> {
    if mesh.positions.is_empty() {
        return Err("the mesh has no vertices".into());
    }
    if mesh.joints.is_empty() {
        return Err("the mesh is not skinned".into());
    }
    if clips.is_empty() {
        return Err("no clips to bake".into());
    }
    let vertex_count = mesh.positions.len() as u32;
    let mut asset = VatAsset {
        vertex_count,
        frame_count: 0,
        clips: Vec::new(),
        positions: Vec::new(),
        normals: Vec::new(),
        bounds_min: [f32::INFINITY; 3],
        bounds_max: [f32::NEG_INFINITY; 3],
    };
    for (clip, fps) in clips {
        let fps = if fps.is_finite() && *fps > 0.0 {
            *fps
        } else {
            30.0
        };
        let frames = (clip.duration.max(0.0) * fps).floor() as u32 + 1;
        asset.clips.push(VatClip {
            name: clip.name.clone(),
            start: asset.frame_count,
            frames,
            fps,
        });
        for frame in 0..frames {
            let time = (frame as f32 / fps).min(clip.duration.max(0.0));
            let palette = palette_at(skeleton, clip, time);
            let (positions, normals) = skin(mesh, &palette);
            for (p, n) in positions.iter().zip(&normals) {
                for k in 0..3 {
                    asset.bounds_min[k] = asset.bounds_min[k].min(p[k]);
                    asset.bounds_max[k] = asset.bounds_max[k].max(p[k]);
                }
                asset.positions.push(Vec4::from((*p, 1.0)).to_array());
                asset.normals.push(Vec4::from((*n, 0.0)).to_array());
            }
        }
        asset.frame_count += frames;
    }
    let texels = u64::from(asset.frame_count) * u64::from(vertex_count);
    if texels.div_ceil(u64::from(VAT_WIDTH)) > 16384 {
        return Err(format!(
            "{} frames of {vertex_count} vertices do not fit a 4096×16384 texture",
            asset.frame_count
        ));
    }
    Ok(asset)
}

/// Where an instance is in its clip: the two frames around `time` and how far between them.
/// Looping clips wrap; others hold their last frame.
pub fn frames_at(clip: &VatClip, time: f32, looping: bool) -> (u32, u32, f32) {
    let span = (clip.frames.saturating_sub(1)) as f32 / clip.fps;
    let t = if looping && span > 0.0 {
        time.rem_euclid(span)
    } else {
        time.clamp(0.0, span)
    };
    let x = t * clip.fps;
    let a = (x.floor() as u32).min(clip.frames.saturating_sub(1));
    let b = (a + 1).min(clip.frames.saturating_sub(1));
    (clip.start + a, clip.start + b, x - x.floor())
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;
    use crate::animation::{Channel, Joint, JointPose, Keyframes};

    /// A bar along +Y, two metres long: its bottom half on the root joint, its top half on a
    /// joint at y = 1 that a clip bends by 90 degrees about Z over one second.
    fn bar() -> (MeshData, Skeleton, AnimationClip) {
        let mut mesh = MeshData::default();
        for y in [0.0, 0.5, 1.0, 1.5, 2.0] {
            for x in [-0.1, 0.1] {
                mesh.positions.push([x, y, 0.0]);
                mesh.normals.push([0.0, 0.0, 1.0]);
                let top = y > 1.0;
                mesh.joints.push([u16::from(top), 0, 0, 0]);
                mesh.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
        }
        for row in 0..4u32 {
            let a = row * 2;
            mesh.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
        let skeleton = Skeleton {
            joints: vec![
                Joint {
                    name: "root".into(),
                    parent: None,
                    rest: JointPose::default(),
                },
                Joint {
                    name: "elbow".into(),
                    parent: Some(0),
                    rest: JointPose {
                        translation: Vec3::Y,
                        ..Default::default()
                    },
                },
            ],
            inverse_bind: vec![Mat4::IDENTITY, Mat4::from_translation(-Vec3::Y)],
            root: Mat4::IDENTITY,
        };
        let clip = AnimationClip {
            name: "bend".into(),
            duration: 1.0,
            channels: vec![Channel {
                joint: 1,
                times: vec![0.0, 1.0],
                values: Keyframes::Rotation(vec![
                    Quat::IDENTITY,
                    Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                ]),
                step: false,
            }],
            morph_channels: Vec::new(),
        };
        (mesh, skeleton, clip)
    }

    #[test]
    fn a_baked_frame_is_the_skinned_pose() {
        let (mesh, skeleton, clip) = bar();
        let vat = bake(&mesh, &skeleton, &[(&clip, 30.0)]).unwrap();
        assert_eq!(vat.vertex_count, 10);
        assert_eq!(vat.frame_count, 31);
        assert_eq!(vat.clips[0].frames, 31);
        // Every frame matches skinning on the CPU at its time.
        for frame in [0, 7, 15, 30] {
            let palette = palette_at(&skeleton, &clip, frame as f32 / 30.0);
            let (positions, _) = skin(&mesh, &palette);
            for (baked, skinned) in vat.frame_positions(frame).iter().zip(&positions) {
                let d = (Vec3::new(baked[0], baked[1], baked[2]) - *skinned).length();
                assert!(d < 1e-6, "frame {frame}: {d}");
            }
        }
        // At the end the top bends to point along -X.
        let tip = vat.frame_positions(30)[9];
        assert!(
            (tip[0] + 1.0).abs() < 1e-4 && (tip[1] - 1.1).abs() < 1e-4,
            "{tip:?}"
        );
        // The bottom never moves.
        assert_eq!(vat.frame_positions(30)[0], vat.frame_positions(0)[0]);
        assert_eq!(vat.texture_size(), (310, 1));
    }

    #[test]
    fn instances_find_their_frames() {
        let clip = VatClip {
            name: "walk".into(),
            start: 10,
            frames: 31,
            fps: 30.0,
        };
        assert_eq!(frames_at(&clip, 0.0, true), (10, 11, 0.0));
        let (a, b, t) = frames_at(&clip, 0.5 + 1.0 / 60.0, true);
        assert_eq!((a, b), (25, 26));
        assert!((t - 0.5).abs() < 1e-4);
        // A second loops back to the start; held, it stays on the last frame.
        assert_eq!(frames_at(&clip, 1.0, true).0, 10);
        assert_eq!(frames_at(&clip, 2.0, false), (40, 40, 0.0));
    }
}

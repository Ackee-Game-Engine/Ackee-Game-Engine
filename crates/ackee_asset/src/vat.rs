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

use crate::animation::{AnimationClip, Skeleton};
use crate::{MeshData, ModelData};

/// Texels per row of a vertex animation texture.
pub const VAT_WIDTH: u32 = 4096;
/// Rows a vertex animation texture may have: what every GPU the engine runs on takes.
pub const VAT_MAX_ROWS: u32 = 16_384;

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

    /// The textures' size on a device whose 2D textures are at most `max_dimension` texels a
    /// side: [`VatAsset::texture_size`] where that fits, narrower rows where the width does not
    /// (texel `i` is at `(i % width, i / width)` for any width, which the shader is told), and
    /// an error saying what it would take where no shape fits.
    pub fn texture_size_within(&self, max_dimension: u32) -> Result<(u32, u32), String> {
        let texels = u64::from(self.frame_count) * u64::from(self.vertex_count);
        let max = max_dimension.max(1);
        let width = (texels.min(u64::from(VAT_WIDTH.min(max))) as u32).max(1);
        let height = texels.div_ceil(u64::from(width)).max(1);
        if height > u64::from(max) {
            return Err(format!(
                "{} vertices over {} frames are {texels} texels: {height} rows of {width}, \
                 and this device's 2D textures are at most {max} a side; bake fewer frames, \
                 fewer clips or a lighter mesh",
                self.vertex_count, self.frame_count
            ));
        }
        Ok((width, height as u32))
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
        self.texels_in(self.texture_size())
    }

    /// The same for textures of `size` ([`VatAsset::texture_size_within`]).
    pub fn texels_in(&self, (w, h): (u32, u32)) -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let total = (w as usize) * (h as usize);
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
    if texels.div_ceil(u64::from(VAT_WIDTH)) > u64::from(VAT_MAX_ROWS) {
        return Err(format!(
            "{} frames of {vertex_count} vertices do not fit a {VAT_WIDTH}×{VAT_MAX_ROWS} texture",
            asset.frame_count
        ));
    }
    Ok(asset)
}

/// Bakes clips of a model's skinned primitive: `primitive`, or the first with joints. `clips`
/// names the clips with their rates; empty, every clip the model has at 30 frames a second.
/// Returns the asset and the primitive's index, whose mesh is the one to draw it with.
pub fn bake_model(
    model: &ModelData,
    primitive: Option<usize>,
    clips: &[(String, f32)],
) -> Result<(VatAsset, usize), String> {
    let skeleton = model.skeleton.as_ref().ok_or("the model has no skeleton")?;
    let index = match primitive {
        Some(i) if i < model.primitives.len() => i,
        Some(i) => return Err(format!("the model has no primitive {i}")),
        None => model
            .primitives
            .iter()
            .position(|p| !p.mesh.joints.is_empty())
            .ok_or("the model has no skinned primitive")?,
    };
    let chosen: Vec<(&AnimationClip, f32)> = if clips.is_empty() {
        model.animations.iter().map(|clip| (clip, 30.0)).collect()
    } else {
        clips
            .iter()
            .map(|(name, fps)| {
                model
                    .animations
                    .iter()
                    .find(|clip| &clip.name == name)
                    .map(|clip| (clip, *fps))
                    .ok_or_else(|| format!("the model has no clip `{name}`"))
            })
            .collect::<Result<_, _>>()?
    };
    let asset = bake(&model.primitives[index].mesh, skeleton, &chosen)?;
    Ok((asset, index))
}

/// The first bytes of a cooked `.vat`.
const MAGIC: &[u8; 8] = b"ACKVAT01";

impl VatAsset {
    /// The cooked form: a header, the clips, then the positions and normals as little-endian
    /// `f32`s.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.positions.len() * 32);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.vertex_count.to_le_bytes());
        out.extend_from_slice(&self.frame_count.to_le_bytes());
        out.extend_from_slice(&(self.clips.len() as u32).to_le_bytes());
        for clip in &self.clips {
            out.extend_from_slice(&(clip.name.len() as u32).to_le_bytes());
            out.extend_from_slice(clip.name.as_bytes());
            out.extend_from_slice(&clip.start.to_le_bytes());
            out.extend_from_slice(&clip.frames.to_le_bytes());
            out.extend_from_slice(&clip.fps.to_le_bytes());
        }
        for v in self.bounds_min.iter().chain(&self.bounds_max) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for texel in self.positions.iter().chain(&self.normals) {
            for v in texel {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }

    /// Reads [`VatAsset::to_bytes`]' form.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        struct Cursor<'a>(&'a [u8]);
        impl<'a> Cursor<'a> {
            fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
                if self.0.len() < n {
                    return Err("not a cooked VAT".into());
                }
                let (head, rest) = self.0.split_at(n);
                self.0 = rest;
                Ok(head)
            }
            fn u32(&mut self) -> Result<u32, String> {
                let b = self.take(4)?;
                Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
        }
        let bad = || "not a cooked VAT".to_owned();
        let mut cursor = Cursor(bytes);
        if cursor.take(8)? != MAGIC {
            return Err(bad());
        }
        let vertex_count = cursor.u32()?;
        let frame_count = cursor.u32()?;
        let clip_count = cursor.u32()?;
        let mut clips = Vec::new();
        for _ in 0..clip_count.min(4096) {
            let len = cursor.u32()? as usize;
            let name = String::from_utf8(cursor.take(len)?.to_vec()).map_err(|_| bad())?;
            let start = cursor.u32()?;
            let frames = cursor.u32()?;
            let fps = f32::from_bits(cursor.u32()?);
            clips.push(VatClip {
                name,
                start,
                frames,
                fps,
            });
        }
        let mut bounds = [0.0f32; 6];
        for b in &mut bounds {
            *b = f32::from_bits(cursor.u32()?);
        }
        let texels = (vertex_count as usize)
            .checked_mul(frame_count as usize)
            .ok_or_else(bad)?;
        let mut read = |count: usize| -> Result<Vec<[f32; 4]>, String> {
            let raw = cursor.take(count.checked_mul(16).ok_or_else(bad)?)?;
            Ok(raw
                .as_chunks::<16>()
                .0
                .iter()
                .map(|t| {
                    let f = |i: usize| f32::from_le_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
                    [f(0), f(4), f(8), f(12)]
                })
                .collect())
        };
        let positions = read(texels)?;
        let normals = read(texels)?;
        Ok(Self {
            vertex_count,
            frame_count,
            clips,
            positions,
            normals,
            bounds_min: [bounds[0], bounds[1], bounds[2]],
            bounds_max: [bounds[3], bounds[4], bounds[5]],
        })
    }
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

    fn sized(vertex_count: u32, frame_count: u32) -> VatAsset {
        VatAsset {
            vertex_count,
            frame_count,
            clips: Vec::new(),
            positions: Vec::new(),
            normals: Vec::new(),
            bounds_min: [0.0; 3],
            bounds_max: [0.0; 3],
        }
    }

    /// A VAT is laid out to fit the device's 2D textures: as wide as `VAT_WIDTH` where it may
    /// be, narrower rows where the device's width is less, and refused with what it would need
    /// where no shape fits; and its texels pad out to the shape chosen.
    #[test]
    fn a_vat_fits_the_device_or_says_why_not() {
        let big = sized(8_000, 120);
        assert_eq!(big.texture_size(), (4096, 235));
        assert_eq!(big.texture_size_within(16_384), Ok((4096, 235)));
        // A GL device of 2,048 a side: rows of 2,048, twice as many.
        assert_eq!(big.texture_size_within(2048), Ok((2048, 469)));
        // Too many texels for any shape: refused, saying how many rows it would take.
        let error = sized(40_000, 120).texture_size_within(2048).unwrap_err();
        assert!(error.contains("2344 rows of 2048"), "{error}");
        assert!(error.contains("at most 2048"), "{error}");
        // A small mesh stays one short row.
        assert_eq!(sized(10, 3).texture_size_within(2048), Ok((30, 1)));
        let mut small = sized(3, 2);
        small.positions = vec![[1.0; 4]; 6];
        small.normals = vec![[0.0; 4]; 6];
        let (positions, _) = small.texels_in((4, 2));
        assert_eq!(positions.len(), 8);
        assert_eq!(positions[5], [1.0; 4]);
        assert_eq!(positions[6], [0.0; 4]);
    }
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
        // The cooked form reads back as it was written.
        assert_eq!(VatAsset::from_bytes(&vat.to_bytes()).unwrap(), vat);
        assert!(VatAsset::from_bytes(&vat.to_bytes()[..40]).is_err());
        assert!(VatAsset::from_bytes(b"not a vat").is_err());
    }

    #[test]
    fn a_model_bakes_its_skinned_primitive_and_named_clips() {
        let (mesh, skeleton, clip) = bar();
        let model = ModelData {
            primitives: vec![
                crate::Primitive {
                    mesh: MeshData::cube(1.0),
                    material: None,
                    transform: Mat4::IDENTITY.to_cols_array_2d(),
                    name: None,
                    variant_materials: Vec::new(),
                },
                crate::Primitive {
                    mesh,
                    material: None,
                    transform: Mat4::IDENTITY.to_cols_array_2d(),
                    name: None,
                    variant_materials: Vec::new(),
                },
            ],
            skeleton: Some(skeleton),
            animations: vec![clip],
            ..Default::default()
        };
        let (vat, primitive) = bake_model(&model, None, &[]).unwrap();
        assert_eq!((primitive, vat.frame_count), (1, 31));
        let (vat, _) = bake_model(&model, None, &[("bend".into(), 10.0)]).unwrap();
        assert_eq!(vat.frame_count, 11);
        assert!(
            bake_model(&model, None, &[("run".into(), 10.0)])
                .unwrap_err()
                .contains("run")
        );
        assert!(
            bake_model(&model, Some(0), &[])
                .unwrap_err()
                .contains("not skinned")
        );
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

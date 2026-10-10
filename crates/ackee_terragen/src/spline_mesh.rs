//! Meshes laid along splines (Phase 51c): a cross-section swept along the curve, or a model
//! bent along it and repeated over its length. Roads use it now; rails and pipes are meant to
//! later.
//!
//! The curve is followed by its length ([`CurvePath`]): a point a distance along it, with the
//! direction it runs (its tangent), its right (level, at right angles to the tangent) and its
//! up (at right angles to both). A cross-section's `(across, up)` points and a model's `(x, y)`
//! are laid in that frame, so a road over a hill tilts with the climb but stays level across.
//!
//! A model is bent with its **−Z running along the curve, +X to the right and +Y up** (a model
//! looking down −Z, as glTF's cameras do): its length along Z is one segment, repeated as many
//! whole times as fit and stretched a little so they fill the curve exactly.

use ackee_asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_core::math::Mat4;

/// A polyline followed by its length.
#[derive(Debug, Clone)]
pub struct CurvePath {
    points: Vec<[f32; 3]>,
    /// The distance along the curve to each point.
    along: Vec<f32>,
}

/// Where a curve is a distance along it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveFrame {
    pub position: [f32; 3],
    /// The direction the curve runs, unit length.
    pub tangent: [f32; 3],
    /// Level and at right angles to the tangent, to its right.
    pub right: [f32; 3],
    /// At right angles to both, upward.
    pub up: [f32; 3],
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn length(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn normalize(a: [f32; 3]) -> [f32; 3] {
    scale(a, 1.0 / length(a).max(1e-12))
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

impl CurvePath {
    /// The path through `points` (two or more, in order).
    pub fn new(points: Vec<[f32; 3]>) -> Self {
        let mut along = Vec::with_capacity(points.len());
        let mut total = 0.0;
        for (i, p) in points.iter().enumerate() {
            if i > 0 {
                total += length(sub(*p, points[i - 1]));
            }
            along.push(total);
        }
        Self { points, along }
    }

    pub fn length(&self) -> f32 {
        self.along.last().copied().unwrap_or(0.0)
    }

    /// The frame `s` metres along the curve (clamped to its ends).
    pub fn frame(&self, s: f32) -> CurveFrame {
        let n = self.points.len();
        let s = s.clamp(0.0, self.length());
        // The piece holding `s`: the last point at or before it.
        let i = match self.along.binary_search_by(|a| a.total_cmp(&s)) {
            Ok(i) => i.min(n.saturating_sub(2)),
            Err(i) => i.saturating_sub(1).min(n.saturating_sub(2)),
        };
        let (a, b) = (self.points[i], self.points[(i + 1).min(n - 1)]);
        let span = (self.along[(i + 1).min(n - 1)] - self.along[i]).max(1e-9);
        let t = ((s - self.along[i]) / span).clamp(0.0, 1.0);
        let position = add(a, scale(sub(b, a), t));
        // The tangent eased between the pieces either side, so a bend is smooth.
        let piece = |k: usize| normalize(sub(self.points[(k + 1).min(n - 1)], self.points[k]));
        let here = piece(i);
        let tangent = if t > 0.5 && i + 2 < n {
            normalize(add(scale(here, 1.5 - t), scale(piece(i + 1), t - 0.5)))
        } else if t < 0.5 && i > 0 {
            normalize(add(scale(piece(i - 1), 0.5 - t), scale(here, 0.5 + t)))
        } else {
            here
        };
        let right = normalize([-tangent[2], 0.0, tangent[0]]);
        let up = cross(right, tangent);
        CurveFrame {
            position,
            tangent,
            right,
            up,
        }
    }
}

/// A cross-section swept along a curve: `profile` is `(across, up)` points in metres from the
/// curve, left to right as the curve runs. `repeat` is the metres along it one texture repeat
/// covers.
pub fn sweep(path: &CurvePath, profile: &[[f32; 2]], repeat: f32, origin: [f32; 3]) -> MeshData {
    let mut mesh = MeshData::default();
    if profile.len() < 2 || path.points.len() < 2 {
        return mesh;
    }
    // The profile's own normals (in its plane), averaged at each point, and how far across it
    // each point is, for the texture.
    let segment_normal = |k: usize| {
        let (a, b) = (profile[k], profile[k + 1]);
        let (da, du) = (b[0] - a[0], b[1] - a[1]);
        let l = (da * da + du * du).sqrt().max(1e-9);
        // Left to right, the outside is up: (-du, da).
        [-du / l, da / l]
    };
    let count = profile.len();
    let normals2: Vec<[f32; 2]> = (0..count)
        .map(|k| {
            let (a, b) = (
                segment_normal(k.saturating_sub(1).min(count - 2)),
                segment_normal(k.min(count - 2)),
            );
            let (x, y) = (a[0] + b[0], a[1] + b[1]);
            let l = (x * x + y * y).sqrt().max(1e-9);
            [x / l, y / l]
        })
        .collect();
    let mut across = vec![0.0f32; count];
    for k in 1..count {
        let (a, b) = (profile[k - 1], profile[k]);
        across[k] = across[k - 1] + ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
    }
    let width = across[count - 1].max(1e-6);
    let rings: Vec<f32> = path.along.clone();
    for &s in &rings {
        let frame = path.frame(s);
        for (k, p) in profile.iter().enumerate() {
            let at = add(
                add(frame.position, scale(frame.right, p[0])),
                scale(frame.up, p[1]),
            );
            mesh.positions.push(add(at, origin));
            let n = normals2[k];
            mesh.normals.push(normalize(add(
                scale(frame.right, n[0]),
                scale(frame.up, n[1]),
            )));
            mesh.tangents
                .push([frame.right[0], frame.right[1], frame.right[2], 1.0]);
            mesh.uvs.push([across[k] / width, s / repeat.max(1e-3)]);
        }
    }
    for ring in 0..rings.len().saturating_sub(1) as u32 {
        for k in 0..count as u32 - 1 {
            let a = ring * count as u32 + k;
            let (b, c, d) = (a + 1, a + count as u32, a + count as u32 + 1);
            // Counter-clockwise seen from outside (above, for a road).
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    mesh
}

/// A mesh bent along a curve: its −Z along the curve, +X right and +Y up, repeated as many
/// whole times as fit over the curve's length and stretched to fill it.
pub fn bend(path: &CurvePath, source: &MeshData, origin: [f32; 3]) -> MeshData {
    let mut mesh = MeshData::default();
    if source.positions.is_empty() || path.points.len() < 2 {
        return mesh;
    }
    let (z0, z1) = source
        .positions
        .iter()
        .fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p[2]), hi.max(p[2]))
        });
    let segment = (z1 - z0).max(1e-3);
    let total = path.length();
    let copies = ((total / segment).round() as usize).max(1);
    let stretch = total / (copies as f32 * segment);
    for copy in 0..copies {
        let base = mesh.positions.len() as u32;
        for (v, p) in source.positions.iter().enumerate() {
            // −Z runs along the curve: the segment's far end (z0) is its start.
            let s = ((z1 - p[2]) + copy as f32 * segment) * stretch;
            let frame = path.frame(s);
            let at = add(
                add(frame.position, scale(frame.right, p[0])),
                scale(frame.up, p[1]),
            );
            mesh.positions.push(add(at, origin));
            let turn = |d: [f32; 3]| {
                add(
                    add(scale(frame.right, d[0]), scale(frame.up, d[1])),
                    scale(frame.tangent, -d[2]),
                )
            };
            if let Some(n) = source.normals.get(v) {
                mesh.normals.push(normalize(turn(*n)));
            }
            if let Some(t) = source.tangents.get(v) {
                let d = normalize(turn([t[0], t[1], t[2]]));
                mesh.tangents.push([d[0], d[1], d[2], t[3]]);
            }
            if let Some(uv) = source.uvs.get(v) {
                mesh.uvs.push(*uv);
            }
            if let Some(color) = source.colors.get(v) {
                mesh.colors.push(*color);
            }
        }
        mesh.indices
            .extend(source.indices.iter().map(|&i| base + i));
    }
    mesh
}

/// A model of one primitive with one material.
pub fn single(mesh: MeshData, material: MaterialData) -> ModelData {
    let mut model = ModelData::default();
    model.materials.push(material);
    model.primitives.push(Primitive::new(
        mesh,
        Some(0),
        Mat4::IDENTITY.to_cols_array_2d(),
    ));
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    fn straight() -> CurvePath {
        CurvePath::new(vec![[0.0, 0.0, 0.0], [0.0, 0.0, -10.0], [0.0, 5.0, -20.0]])
    }

    #[test]
    fn a_frame_is_level_across_and_follows_the_climb() {
        let path = straight();
        assert!((path.length() - (10.0 + 125f32.sqrt())).abs() < 1e-4);
        let start = path.frame(0.0);
        assert_eq!(start.right, [1.0, 0.0, 0.0]);
        assert!((start.up[1] - 1.0).abs() < 1e-6);
        let climbing = path.frame(path.length());
        assert_eq!(climbing.right[1], 0.0, "level across");
        assert!(climbing.tangent[1] > 0.4 && climbing.up[2] > 0.0);
        let end = climbing.position;
        assert!((end[1] - 5.0).abs() < 1e-4 && (end[2] + 20.0).abs() < 1e-4);
    }

    #[test]
    fn a_cross_section_is_swept_along_the_curve() {
        let profile = [
            [-4.0, -0.5],
            [-3.0, 0.0],
            [0.0, 0.1],
            [3.0, 0.0],
            [4.0, -0.5],
        ];
        let mesh = sweep(&straight(), &profile, 8.0, [0.0; 3]);
        assert_eq!(mesh.positions.len(), 3 * profile.len());
        assert_eq!(mesh.indices.len(), 2 * 4 * 6);
        // The crown is above the curve; the shoulders reach down below it.
        assert!((mesh.positions[2][1] - 0.1).abs() < 1e-6);
        assert!((mesh.positions[0][0] + 4.0).abs() < 1e-6 && mesh.positions[0][1] < 0.0);
        // Faces point up on the carriageway, and are wound to.
        assert!(mesh.normals[2][1] > 0.99);
        let (a, b, c) = (
            mesh.positions[mesh.indices[6] as usize],
            mesh.positions[mesh.indices[7] as usize],
            mesh.positions[mesh.indices[8] as usize],
        );
        assert!(cross(sub(b, a), sub(c, a))[1] > 0.0);
    }

    #[test]
    fn a_model_is_bent_along_the_curve_and_fills_it() {
        // A plank 2 m long along −Z, 1 m wide.
        let plank = MeshData {
            positions: vec![
                [-0.5, 0.0, 0.0],
                [0.5, 0.0, 0.0],
                [-0.5, 0.0, -2.0],
                [0.5, 0.0, -2.0],
            ],
            normals: vec![[0.0, 1.0, 0.0]; 4],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
            indices: vec![0, 1, 2, 1, 3, 2],
            ..Default::default()
        };
        let path = straight();
        let mesh = bend(&path, &plank, [0.0; 3]);
        let copies = (path.length() / 2.0).round() as usize;
        assert_eq!(mesh.positions.len(), 4 * copies);
        assert_eq!(mesh.indices.len(), 6 * copies);
        // The first plank starts at the curve's start, the last ends at its end, and every
        // plank stays a metre wide.
        assert!(mesh.positions[0][2].abs() < 1e-4);
        let last = mesh.positions[mesh.positions.len() - 1];
        assert!((last[1] - 5.0).abs() < 1e-3 && (last[2] + 20.0).abs() < 1e-3);
        for pair in mesh.positions.chunks(2) {
            assert!((length(sub(pair[1], pair[0])) - 1.0).abs() < 1e-4);
        }
        // Winding kept: the plank still faces up.
        let (a, b, c) = (
            mesh.positions[mesh.indices[0] as usize],
            mesh.positions[mesh.indices[1] as usize],
            mesh.positions[mesh.indices[2] as usize],
        );
        assert!(cross(sub(b, a), sub(c, a))[1] > 0.0);
    }
}

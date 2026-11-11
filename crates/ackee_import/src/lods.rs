//! Levels of detail generated at import, through the engine's quadric simplifier
//! (`ackee_geometry::simplify`), and the screen sizes the levels take over at.
//!
//! Each level is simplified from the source, not from the level before it, so the error does
//! not pile up down the chain, and each primitive is simplified on its own, so materials stay
//! where they were. Level `n` keeps `ratio`ⁿ of the source's triangles: every primitive gets
//! that share of its own, rounded down, and a primitive whose share rounds to nothing is left
//! out of the level (a bolt on a crate is not worth a triangle at a hundred metres).
//!
//! Open edges are held still where the budget allows, so a sheet or a leaf keeps its outline;
//! where holding them would leave the level over its budget, the level is made again with
//! nothing held. The simplifier only ever places a vertex at an end or the middle of the edge
//! it collapses, so a level never leaves the source's bounds.
//!
//! What a level keeps of each vertex is what the simplifier carries: position, normal, both
//! texture coordinates and the tangent. A skinned mesh's levels (Phase 75f) keep the skeleton,
//! and each of their vertices takes the joints and weights of the source vertex at its place,
//! or of the nearest one where the simplifier put it between two (the middle of an edge it
//! collapsed): every vertex still follows a bone, and only along a collapsed edge between two
//! differently weighted vertices does a level bend a little differently. Vertex colours and
//! morph targets do not survive simplification; a level is for the distance, where neither
//! shows.

use std::collections::HashMap;

use ackee_asset::{MeshData, ModelData, Primitive};
use ackee_geometry::{Mesh, Vertex, simplify};

pub use ackee_scene::format::AutoLods;

/// The screen size the model itself hands over at, when nothing written by hand says
/// otherwise: half the screen's height.
pub const FIRST_SCREEN_SIZE: f32 = 0.5;

/// The coarser levels of a static model, finest first: `lods.count` of them, each keeping
/// `lods.ratio` of the triangles of the one before.
pub fn generate(model: &ModelData, lods: AutoLods) -> Vec<ModelData> {
    let ratio = if lods.ratio.is_finite() {
        lods.ratio.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let mut levels = Vec::new();
    for level in 1..=lods.count {
        let keep = ratio.powi(level as i32);
        let mut out = ModelData {
            materials: model.materials.clone(),
            variants: model.variants.clone(),
            copyright: model.copyright.clone(),
            // A skinned level is drawn by the same skeleton and animated by the same clips'
            // joints; the clips themselves stay with the model.
            skeleton: model.skeleton.clone(),
            ..Default::default()
        };
        without_maps(&mut out);
        for primitive in &model.primitives {
            let triangles = primitive.mesh.indices.len() / 3;
            let budget = (triangles as f64 * f64::from(keep)).floor() as usize;
            if budget == 0 {
                continue;
            }
            let mut simplified = Primitive::new(
                simplify_mesh(&primitive.mesh, budget),
                primitive.material,
                primitive.transform,
            );
            simplified.name = primitive.name.clone();
            simplified.variant_materials = primitive.variant_materials.clone();
            if !simplified.mesh.indices.is_empty() {
                out.primitives.push(simplified);
            }
        }
        if out.primitives.is_empty() {
            break;
        }
        levels.push(out);
    }
    levels
}

/// Drops a level's images and every material's reference to them.
///
/// A level is drawn with the model's own material — the renderer swaps the mesh and keeps the
/// material — so the maps in a level's file would be the model's textures copied once per
/// level, and decoded again each time a level is loaded. The factors stay, so the file still
/// opens as the right colours on its own.
pub fn without_maps(model: &mut ModelData) {
    model.images.clear();
    for material in &mut model.materials {
        material.base_color_texture = None;
        material.metallic_roughness_texture = None;
        material.normal_texture = None;
        material.occlusion_texture = None;
        material.emissive_texture = None;
        material.clearcoat_texture = None;
        material.sheen_texture = None;
        material.layer_texture = None;
    }
}

/// A mesh brought down to at most `budget` triangles (or as near as the simplifier gets).
pub fn simplify_mesh(mesh: &MeshData, budget: usize) -> MeshData {
    let count = mesh.positions.len();
    let vertices: Vec<Vertex> = (0..count)
        .map(|i| Vertex {
            position: mesh.positions[i],
            normal: mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
            uv: mesh.uvs.get(i).copied().unwrap_or([0.0; 2]),
            tangent: mesh
                .tangents
                .get(i)
                .copied()
                .unwrap_or([1.0, 0.0, 0.0, 1.0]),
            uv1: mesh.uvs1.get(i).copied().unwrap_or([0.0; 2]),
        })
        .collect();
    let source = Mesh {
        vertices,
        indices: mesh.indices.clone(),
    };
    let mut simplified = simplify(&source, &open_edges(mesh), budget);
    if simplified.mesh.triangle_count() > budget {
        simplified = simplify(&source, &[], budget);
    }
    let vertices = &simplified.mesh.vertices;
    let keep = |present: bool| present && !vertices.is_empty();
    let mut out = MeshData {
        positions: vertices.iter().map(|v| v.position).collect(),
        normals: if keep(mesh.normals.len() == count) {
            vertices.iter().map(|v| v.normal).collect()
        } else {
            Vec::new()
        },
        uvs: if keep(mesh.uvs.len() == count) {
            vertices.iter().map(|v| v.uv).collect()
        } else {
            Vec::new()
        },
        uvs1: if keep(mesh.uvs1.len() == count) {
            vertices.iter().map(|v| v.uv1).collect()
        } else {
            Vec::new()
        },
        tangents: if keep(mesh.tangents.len() == count) {
            vertices.iter().map(|v| v.tangent).collect()
        } else {
            Vec::new()
        },
        indices: simplified.mesh.indices,
        ..Default::default()
    };
    if mesh.is_skinned() {
        carry_skin(mesh, &mut out);
    }
    out
}

/// Gives each vertex of `level` (simplified from `source`) the skin of the source vertex at its
/// position, or of the nearest one: an exact match for a vertex the simplifier kept, the
/// nearest (lowest index on a tie) for one it placed mid-edge.
fn carry_skin(source: &MeshData, level: &mut MeshData) {
    let mut exact: HashMap<[u32; 3], usize> = HashMap::new();
    for (index, p) in source.positions.iter().enumerate() {
        exact.entry(p.map(|f| (f + 0.0).to_bits())).or_insert(index);
    }
    let grid = Grid::new(&source.positions);
    let from: Vec<usize> = level
        .positions
        .iter()
        .map(|p| match exact.get(&p.map(|f| (f + 0.0).to_bits())) {
            Some(&index) => index,
            None => grid.nearest(&source.positions, *p),
        })
        .collect();
    let pick = |sets: &Vec<[u16; 4]>| -> Vec<[u16; 4]> {
        match sets.len() == source.positions.len() {
            true => from.iter().map(|&i| sets[i]).collect(),
            false => Vec::new(),
        }
    };
    let pick_weights = |sets: &Vec<[f32; 4]>| -> Vec<[f32; 4]> {
        match sets.len() == source.positions.len() {
            true => from.iter().map(|&i| sets[i]).collect(),
            false => Vec::new(),
        }
    };
    level.joints = pick(&source.joints);
    level.weights = pick_weights(&source.weights);
    level.joints1 = pick(&source.joints1);
    level.weights1 = pick_weights(&source.weights1);
    level.joints2 = pick(&source.joints2);
    level.weights2 = pick_weights(&source.weights2);
}

/// A uniform grid over a mesh's vertices, for the nearest one to a point.
struct Grid {
    min: [f32; 3],
    cell: f32,
    cells: HashMap<[i32; 3], Vec<usize>>,
}

impl Grid {
    fn new(points: &[[f32; 3]]) -> Self {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for p in points {
            for c in 0..3 {
                min[c] = min[c].min(p[c]);
                max[c] = max[c].max(p[c]);
            }
        }
        let extent = (0..3).map(|c| max[c] - min[c]).fold(0.0f32, f32::max);
        // About two points a cell for a mesh spread over a surface.
        let cell = (extent / (points.len() as f32).sqrt().max(1.0)).max(1e-6);
        let mut grid = Self {
            min,
            cell,
            cells: HashMap::new(),
        };
        for (index, p) in points.iter().enumerate() {
            let key = grid.key(*p);
            grid.cells.entry(key).or_default().push(index);
        }
        grid
    }

    fn key(&self, p: [f32; 3]) -> [i32; 3] {
        std::array::from_fn(|c| ((p[c] - self.min[c]) / self.cell).floor() as i32)
    }

    /// The nearest point to `p` (the lowest index among equals), searching rings of cells
    /// outwards until one more ring cannot hold anything nearer.
    fn nearest(&self, points: &[[f32; 3]], p: [f32; 3]) -> usize {
        let centre = self.key(p);
        let mut best: Option<(f32, usize)> = None;
        for ring in 0..=4096i32 {
            for dx in -ring..=ring {
                for dy in -ring..=ring {
                    for dz in -ring..=ring {
                        if dx.abs().max(dy.abs()).max(dz.abs()) != ring {
                            continue;
                        }
                        let key = [centre[0] + dx, centre[1] + dy, centre[2] + dz];
                        for &index in self.cells.get(&key).into_iter().flatten() {
                            let q = points[index];
                            let d = (0..3).map(|c| (q[c] - p[c]) * (q[c] - p[c])).sum::<f32>();
                            if best.is_none_or(|(bd, bi)| d < bd || (d == bd && index < bi)) {
                                best = Some((d, index));
                            }
                        }
                    }
                }
            }
            // Anything in a further ring is at least `ring` cells away.
            if let Some((d, _)) = best
                && d.sqrt() <= ring as f32 * self.cell
            {
                break;
            }
        }
        best.map_or(0, |(_, index)| index)
    }
}

/// One flag per vertex: whether it sits on an edge only one triangle uses, with vertices
/// welded by position as the simplifier welds them.
fn open_edges(mesh: &MeshData) -> Vec<bool> {
    let mut ids: HashMap<[u32; 3], u32> = HashMap::new();
    let weld: Vec<u32> = mesh
        .positions
        .iter()
        .map(|p| {
            let next = ids.len() as u32;
            *ids.entry(p.map(|f| (f + 0.0).to_bits())).or_insert(next)
        })
        .collect();
    let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let w = triangle.map(|i| weld.get(i as usize).copied().unwrap_or(u32::MAX));
        for (a, b) in [(w[0], w[1]), (w[1], w[2]), (w[2], w[0])] {
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    let mut open = vec![false; ids.len()];
    for (&(a, b), &uses) in &edges {
        if uses == 1 {
            for v in [a, b] {
                if let Some(flag) = open.get_mut(v as usize) {
                    *flag = true;
                }
            }
        }
    }
    weld.iter().map(|&w| open[w as usize]).collect()
}

/// The screen sizes for a model's levels, finest first, from each level's share of the
/// model's triangles: the model itself holds until `first` of the screen's height, and a
/// level keeping `f` of the triangles until `first × √f`. Detail is spread over an area, so
/// half the triangles look the same at `1/√2` of the size.
pub fn screen_sizes(first: f32, fractions: &[f32]) -> Vec<f32> {
    let mut sizes = Vec::with_capacity(fractions.len() + 1);
    sizes.push(first);
    let mut previous = first;
    for &fraction in fractions {
        let size = (first * fraction.clamp(0.0, 1.0).sqrt()).min(previous);
        sizes.push(size);
        previous = size;
    }
    sizes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_fall_with_the_square_root() {
        let sizes = screen_sizes(0.5, &[0.5, 0.25]);
        assert_eq!(sizes[0], 0.5);
        assert!((sizes[1] - 0.353_553).abs() < 1e-5);
        assert!((sizes[2] - 0.25).abs() < 1e-6);
        // A level with more triangles than the one before does not climb back up.
        assert_eq!(screen_sizes(0.5, &[0.25, 0.5])[2], 0.25);
    }

    #[test]
    fn a_plane_keeps_its_outline() {
        let mut plane = MeshData::default();
        let n = 8;
        for z in 0..=n {
            for x in 0..=n {
                plane.positions.push([x as f32, 0.0, z as f32]);
            }
        }
        for z in 0..n {
            for x in 0..n {
                let i = z * (n + 1) + x;
                plane
                    .indices
                    .extend([i, i + n + 1, i + 1, i + 1, i + n + 1, i + n + 2]);
            }
        }
        let open = open_edges(&plane);
        assert!(open[0] && open[n as usize]);
        assert!(!open[(n + 2) as usize]);
    }
}

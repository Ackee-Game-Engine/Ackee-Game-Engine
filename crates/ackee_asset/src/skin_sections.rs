//! Skin sections: a skinned mesh cut into runs of triangles whose joints fit one Downlevel
//! palette.
//!
//! The Full tier reads a character's palette out of a storage buffer as long as its skeleton.
//! A WebGL2-class device has no storage buffer in the vertex stage, only a uniform block of
//! sixteen kilobytes, which is [`MAX_JOINTS_DOWNLEVEL`] matrices; before Phase 25 a character
//! with more joints than that was drawn there by its first 192 and the rest collapsed. Unreal
//! solves the same problem by splitting a skinned mesh into "chunks" whose bones each fit what
//! the GPU can bind, and so does this: a section is a run of the mesh's triangles, in index
//! order, and the skeleton joints they name, few enough for one block. Each section is its own
//! draw on Downlevel, with its own block of the palette gathered through the section's table.
//!
//! The split is greedy and deterministic: triangles are taken in index order, and a triangle
//! whose joints would take the running section past the limit starts the next one. The joints a
//! triangle names are the weighted ones the Downlevel tier keeps
//! ([`MeshData::folded_influences`]), since a joint folded away is one no Downlevel vertex reads.
//! A mesh whose weighted joints all sit below the limit needs no sections at all and gets none,
//! which is what keeps every character before Phase 25 drawing exactly as it did.
//!
//! [`MAX_JOINTS_DOWNLEVEL`]: crate::animation::MAX_JOINTS_DOWNLEVEL

use crate::MeshData;

/// One run of a skinned mesh's triangles, and the joints it binds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkinSection {
    /// The section's triangles are `first_triangle..first_triangle + triangles`, counted in
    /// triangles of the mesh's index list.
    pub first_triangle: u32,
    pub triangles: u32,
    /// The skeleton joints the section's vertices name, ascending. A vertex drawn in this
    /// section names its joints by their position in this list, and the section's palette
    /// block is the pose of these joints in this order.
    pub joints: Vec<u16>,
}

impl SkinSection {
    /// Where `joint` sits in the section's table, if the section names it.
    pub fn local(&self, joint: u16) -> Option<u16> {
        self.joints.binary_search(&joint).ok().map(|i| i as u16)
    }
}

/// The weighted joints each vertex keeps on the Downlevel tier.
fn vertex_joints(mesh: &MeshData) -> Vec<Vec<u16>> {
    (0..mesh.positions.len())
        .map(|vertex| {
            let (joints, weights) = mesh.folded_influences(vertex);
            let mut named: Vec<u16> = joints
                .iter()
                .flatten()
                .zip(weights.iter().flatten())
                .filter(|&(_, &w)| w > 0.0)
                .map(|(&j, _)| j)
                .collect();
            named.sort_unstable();
            named.dedup();
            named
        })
        .collect()
}

/// Cuts `mesh` into sections of at most `limit` joints each, or returns none where it needs
/// none: an unskinned mesh, or one whose weighted joints all sit below `limit`.
pub fn split(mesh: &MeshData, limit: usize) -> Vec<SkinSection> {
    if !mesh.is_skinned() || limit == 0 {
        return Vec::new();
    }
    // Most meshes fit, and saying so needs no list per vertex: where every weighted joint of
    // all twelve influences is below the limit, so is every one the Downlevel tier keeps (the
    // folded influences are some of the weighted ones). This is what a skinned mesh's upload
    // asks of every mesh without sections, and building the lists took a 40,000-vertex
    // creature about 2 ms (Phase 32b's first spawns).
    let below = |joints: &[[u16; 4]], weights: &[[f32; 4]]| {
        joints.iter().zip(weights).all(|(joints, weights)| {
            joints
                .iter()
                .zip(weights)
                .all(|(&joint, &weight)| weight <= 0.0 || usize::from(joint) < limit)
        })
    };
    if below(&mesh.joints, &mesh.weights)
        && below(&mesh.joints1, &mesh.weights1)
        && below(&mesh.joints2, &mesh.weights2)
    {
        return Vec::new();
    }
    let named = vertex_joints(mesh);
    let fits = named.iter().flatten().all(|&j| usize::from(j) < limit);
    if fits {
        return Vec::new();
    }
    let mut sections = Vec::new();
    let mut current = SkinSection::default();
    let mut joints: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    for (triangle, corners) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
        let mut wanted: Vec<u16> = corners
            .iter()
            .flat_map(|&v| named.get(v as usize).into_iter().flatten().copied())
            .collect();
        wanted.sort_unstable();
        wanted.dedup();
        let new = wanted.iter().filter(|j| !joints.contains(j)).count();
        if current.triangles > 0 && joints.len() + new > limit {
            current.joints = joints.iter().copied().collect();
            sections.push(std::mem::take(&mut current));
            joints.clear();
        }
        if current.triangles == 0 {
            current.first_triangle = triangle as u32;
        }
        joints.extend(wanted);
        current.triangles += 1;
    }
    if current.triangles > 0 {
        current.joints = joints.into_iter().collect();
        sections.push(current);
    }
    sections
}

/// A sectioned mesh laid out for drawing: each section's vertices on their own, with joint
/// indices local to the section.
///
/// A vertex two sections share is copied into both, because it names its joints by position in
/// its section's table and the two tables differ. The copies are what a Downlevel draw binds:
/// `source` says which of the mesh's vertices each one is, so the renderer gathers positions,
/// normals and everything else through it, and takes the joints and weights from here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Expanded {
    /// The mesh's vertex each drawn vertex copies.
    pub source: Vec<u32>,
    /// The triangles, indexing the copies, in the mesh's order.
    pub indices: Vec<u32>,
    /// Each copy's eight influences, joints local to its section.
    pub joints: Vec<[[u16; 4]; 2]>,
    pub weights: Vec<[[f32; 4]; 2]>,
    /// Each section's range of `indices`.
    pub ranges: Vec<std::ops::Range<u32>>,
}

/// Lays `mesh` out by its `sections` (see [`Expanded`]).
pub fn expand(mesh: &MeshData, sections: &[SkinSection]) -> Expanded {
    let mut out = Expanded::default();
    for section in sections {
        let start = out.indices.len() as u32;
        let mut copies: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        let first = section.first_triangle as usize * 3;
        let last = first + section.triangles as usize * 3;
        for &vertex in &mesh.indices[first..last] {
            let copy = *copies.entry(vertex).or_insert_with(|| {
                let (joints, weights) = mesh.folded_influences(vertex as usize);
                let local = joints.map(|set| set.map(|joint| section.local(joint).unwrap_or(0)));
                // A slot with no weight names joint 0 of the section, which it reads nothing
                // from; a weighted one is in the table by construction.
                let local = std::array::from_fn(|s| {
                    std::array::from_fn(|i| if weights[s][i] > 0.0 { local[s][i] } else { 0 })
                });
                out.source.push(vertex);
                out.joints.push(local);
                out.weights.push(weights);
                out.source.len() as u32 - 1
            });
            out.indices.push(copy);
        }
        out.ranges.push(start..out.indices.len() as u32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A strip of quads along X, one quad per joint pair, each vertex bound to one joint.
    fn strip(joints: u16) -> MeshData {
        let mut mesh = MeshData::default();
        for j in 0..=joints {
            for y in [0.0, 1.0] {
                mesh.positions.push([f32::from(j), y, 0.0]);
                mesh.normals.push([0.0, 0.0, 1.0]);
                mesh.uvs.push([0.0, 0.0]);
                mesh.joints.push([j.min(joints - 1), 0, 0, 0]);
                mesh.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
        }
        for j in 0..u32::from(joints) {
            let a = j * 2;
            mesh.indices
                .extend_from_slice(&[a, a + 2, a + 1, a + 1, a + 2, a + 3]);
        }
        mesh
    }

    #[test]
    fn a_mesh_whose_joints_fit_gets_no_sections() {
        assert!(split(&strip(150), 192).is_empty());
        assert!(split(&MeshData::cube(1.0), 192).is_empty());
    }

    #[test]
    fn sections_cover_every_triangle_once_within_the_limit() {
        let mesh = strip(1000);
        let sections = split(&mesh, 192);
        assert!(sections.len() >= 6, "{} sections", sections.len());
        let mut next = 0;
        for section in &sections {
            assert_eq!(section.first_triangle, next);
            assert!(section.joints.len() <= 192);
            assert!(section.joints.is_sorted());
            next += section.triangles;
        }
        assert_eq!(next as usize, mesh.indices.len() / 3);
        // Deterministic.
        assert_eq!(split(&mesh, 192), sections);

        let expanded = expand(&mesh, &sections);
        assert_eq!(expanded.indices.len(), mesh.indices.len());
        for (section, range) in sections.iter().zip(&expanded.ranges) {
            for &copy in &expanded.indices[range.start as usize..range.end as usize] {
                let source = expanded.source[copy as usize] as usize;
                let local = expanded.joints[copy as usize][0][0];
                assert_eq!(section.joints[usize::from(local)], mesh.joints[source][0]);
            }
        }
    }

    /// The quick answer (every weighted joint below the limit) and the full one (the folded
    /// influences' joints below it) agree: a joint past the limit that carries no weight, or that
    /// folding drops, still leaves a mesh with no sections.
    #[test]
    fn joints_past_the_limit_that_draw_nothing_need_no_sections() {
        let mut mesh = strip(4);
        mesh.joints[0] = [0, 500, 0, 0];
        mesh.weights[0] = [1.0, 0.0, 0.0, 0.0];
        assert!(split(&mesh, 192).is_empty());
        // Twelve influences, the weakest of them past the limit: folded away on Downlevel.
        let mut folded = strip(1);
        folded.joints = vec![[0, 1, 2, 3]; 4];
        folded.weights = vec![[0.3, 0.02, 0.1, 0.1]; 4];
        folded.joints1 = vec![[4, 5, 6, 7]; 4];
        folded.weights1 = vec![[0.1, 0.1, 0.05, 0.05]; 4];
        folded.joints2 = vec![[8, 300, 10, 11]; 4];
        folded.weights2 = vec![[0.1, 0.01, 0.03, 0.02]; 4];
        assert!(split(&folded, 192).is_empty());
        // And one it keeps does need them.
        folded.weights2 = vec![[0.1, 0.2, 0.03, 0.02]; 4];
        assert!(!split(&folded, 12).is_empty());
    }

    #[test]
    fn twelve_influences_fold_to_the_strongest_eight() {
        let mut mesh = strip(1);
        mesh.joints = vec![[0, 1, 2, 3]; 4];
        mesh.weights = vec![[0.3, 0.02, 0.1, 0.1]; 4];
        mesh.joints1 = vec![[4, 5, 6, 7]; 4];
        mesh.weights1 = vec![[0.1, 0.1, 0.05, 0.05]; 4];
        mesh.joints2 = vec![[8, 9, 10, 11]; 4];
        mesh.weights2 = vec![[0.1, 0.03, 0.03, 0.02]; 4];
        assert!(mesh.has_twelve_influences());
        assert_eq!(mesh.max_influences(), 12);
        let (joints, weights) = mesh.folded_influences(0);
        assert_eq!(joints, [[0, 2, 3, 4], [5, 8, 6, 7]]);
        let sum: f32 = weights.iter().flatten().sum();
        assert!((sum - 1.0).abs() < 1e-6, "{sum}");
        assert!((weights[0][0] - 0.3 / 0.9).abs() < 1e-6);

        // Eight or fewer come back exactly as stored.
        let eight = strip(3);
        assert_eq!(
            eight.folded_influences(2),
            ([eight.joints[2], [0; 4]], [eight.weights[2], [0.0; 4]])
        );
    }
}

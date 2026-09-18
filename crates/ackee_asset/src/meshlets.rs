//! Meshlets: a mesh cut into small clusters the GPU can cull and draw one at a time.
//!
//! A meshlet is at most [`MESHLET_MAX_VERTICES`] vertices and [`MESHLET_MAX_TRIANGLES`]
//! triangles, which is what a mesh-shader workgroup emits in one go and what a compute cull
//! can append as a single unit. Each one carries:
//!
//! - a run of [`MeshletData::vertices`]: the mesh vertex indices it uses, in first-use order;
//! - a run of [`MeshletData::triangles`]: three `u8` indices per triangle, into that run, so a
//!   triangle is three bytes however large the mesh is;
//! - a bounding sphere, for frustum and occlusion culling;
//! - a normal cone, for backface culling of the whole cluster at once.
//!
//! [`build`] cuts a mesh with the same binned surface-area split the bounding volume hierarchy
//! uses ([`ackee_core::spatial::sah_split`]), recursing until a group fits both limits. It is
//! deterministic — no hashing, no threads, no floating-point accumulation whose order could
//! change — so a mesh cooked twice gives the same bytes, which is what
//! [parity](../../../docs/ROADMAP.md) rests on.

use ackee_core::spatial::{Bounds, sah_split};
use glam::Vec3;

use crate::mesh::MeshData;

/// Vertices a meshlet holds at most. 64 is the usual ceiling, and it is the right one: a local
/// index fits in a byte either way, and 128 was measured.
///
/// It is tempting to raise it. On flat-shaded geometry — a slatted crate is boxes, four
/// vertices a face and no sharing between them — the vertex limit binds long before the
/// triangle one, so 64 vertices is a meshlet a fifth full by triangles and twice as many of
/// them to cull. Doubling the limit did halve the count, and made the warehouse's frame *half
/// again slower*: a mesh shader's output is allocated on chip from `max_vertices` and
/// `max_primitives`, so a wider meshlet is fewer workgroups in flight. Fewer, fatter clusters
/// is the wrong trade on hardware that schedules them 64 at a time.
pub const MESHLET_MAX_VERTICES: usize = 64;
/// Triangles a meshlet holds at most. 124 rather than 128 so the triangle run of a full
/// meshlet (372 bytes) and its vertex run stay under the output limits with room for the
/// counts, which is the number every meshlet pipeline in the wild settles on.
pub const MESHLET_MAX_TRIANGLES: usize = 124;

/// One cluster of a mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Meshlet {
    /// First entry of this meshlet's run in [`MeshletData::vertices`].
    pub vertex_offset: u32,
    pub vertex_count: u32,
    /// First byte of this meshlet's run in [`MeshletData::triangles`]; three bytes per
    /// triangle.
    pub triangle_offset: u32,
    pub triangle_count: u32,
    /// A sphere containing every vertex, in the mesh's own space.
    pub center: [f32; 3],
    pub radius: f32,
    /// The axis of a cone containing every triangle normal, and the cosine of the angle a view
    /// direction has to beat for the whole cluster to be facing away:
    /// `dot(axis, direction) > cone_cutoff` means every triangle is backfacing.
    ///
    /// A cluster whose normals span more than a hemisphere cannot be culled this way, and gets
    /// `cone_cutoff` of 1, which no dot product exceeds.
    pub cone_axis: [f32; 3],
    pub cone_cutoff: f32,
}

/// What no direction beats, for a cluster whose normals are too spread out to cull as one.
const CONE_NEVER_CULLS: f32 = 1.0;

/// A mesh's meshlets and the tables they index.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshletData {
    pub meshlets: Vec<Meshlet>,
    /// Mesh vertex indices, in runs named by [`Meshlet::vertex_offset`].
    pub vertices: Vec<u32>,
    /// Three indices per triangle into the meshlet's own vertex run, in runs named by
    /// [`Meshlet::triangle_offset`]. Padded to a multiple of four bytes per meshlet so every
    /// run starts on a word, which is what lets the GPU read them as `array<u32>`.
    pub triangles: Vec<u8>,
}

impl MeshletData {
    /// Triangles over every meshlet, which is the mesh's triangle count.
    pub fn triangle_count(&self) -> usize {
        self.meshlets
            .iter()
            .map(|m| m.triangle_count as usize)
            .sum()
    }

    /// A meshlet's triangles as `(a, b, c)` triples of mesh vertex indices.
    pub fn triangles_of(&self, meshlet: &Meshlet) -> impl Iterator<Item = [u32; 3]> + '_ {
        let vertices = meshlet.vertex_offset as usize;
        let first = meshlet.triangle_offset as usize;
        (0..meshlet.triangle_count as usize).map(move |t| {
            let at = first + t * 3;
            std::array::from_fn(|i| self.vertices[vertices + self.triangles[at + i] as usize])
        })
    }
}

/// Splits a mesh into meshlets.
///
/// Returns `None` for a mesh with no triangles and for a skinned one: skinned meshes stay on
/// the vertex path, where their pose is applied, so meshlets for them would be tables nothing
/// reads.
pub fn build(mesh: &MeshData) -> Option<MeshletData> {
    if mesh.indices.len() < 3 || mesh.is_skinned() {
        return None;
    }
    let triangles: Vec<[u32; 3]> = mesh
        .indices
        .chunks_exact(3)
        .filter(|t| t.iter().all(|&i| (i as usize) < mesh.positions.len()))
        .map(|t| [t[0], t[1], t[2]])
        .collect();
    if triangles.is_empty() {
        return None;
    }

    let mut groups: Vec<Vec<[u32; 3]>> = Vec::new();
    split(&mut { triangles }, &mesh.positions, &mut groups);
    let groups = pack(groups);

    let mut data = MeshletData::default();
    for group in &groups {
        data.meshlets
            .push(emit(group, mesh, &mut data.vertices, &mut data.triangles));
    }
    Some(data)
}

/// Merges neighbouring groups back together while the result still fits.
///
/// The split halves a group whenever it does not fit, so a group of 130 triangles becomes two
/// of 65 and most meshlets come out about half full. Half-full meshlets are not wrong, but they
/// are twice as many descriptors to cull and — on the compute path, which draws a fixed 124
/// triangles per meshlet whatever it holds — twice the vertex work. The groups arrive in the
/// order the split produced them, which is spatial, so neighbours are neighbours in space too.
fn pack(groups: Vec<Vec<[u32; 3]>>) -> Vec<Vec<[u32; 3]>> {
    let mut packed: Vec<Vec<[u32; 3]>> = Vec::with_capacity(groups.len());
    for group in groups {
        if let Some(last) = packed.last_mut() {
            let before = last.len();
            last.extend_from_slice(&group);
            if fits(last) {
                continue;
            }
            last.truncate(before);
        }
        packed.push(group);
    }
    packed
}

/// Cuts `triangles` until each group fits the limits, appending the groups in order.
///
/// A group that cannot be cut by the heuristic — every centroid at the same place, which is
/// what a fan of degenerate triangles looks like — is cut in half by index instead, so the
/// recursion always ends.
fn split(triangles: &mut [[u32; 3]], positions: &[[f32; 3]], out: &mut Vec<Vec<[u32; 3]>>) {
    if fits(triangles) {
        out.push(triangles.to_vec());
        return;
    }
    let middle = sah_split(triangles, |t| triangle_bounds(t, positions))
        .map(|split| split.middle)
        .unwrap_or(triangles.len() / 2)
        .clamp(1, triangles.len() - 1);
    let (left, right) = triangles.split_at_mut(middle);
    split(left, positions, out);
    split(right, positions, out);
}

/// Whether a group is small enough to be one meshlet: both limits, the vertex one counted over
/// the distinct vertices it actually uses.
fn fits(triangles: &[[u32; 3]]) -> bool {
    if triangles.len() > MESHLET_MAX_TRIANGLES {
        return false;
    }
    if triangles.len() <= 1 {
        return true;
    }
    // At most 124 * 3 indices, so a small sorted list beats a hash set here.
    let mut distinct: Vec<u32> = triangles.iter().flatten().copied().collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.len() <= MESHLET_MAX_VERTICES
}

fn triangle_bounds(t: &[u32; 3], positions: &[[f32; 3]]) -> Bounds {
    Bounds::from_points(t.iter().map(|&i| Vec3::from(positions[i as usize])))
}

/// Writes one group's tables and returns its descriptor.
fn emit(
    group: &[[u32; 3]],
    mesh: &MeshData,
    vertices: &mut Vec<u32>,
    triangles: &mut Vec<u8>,
) -> Meshlet {
    let vertex_offset = vertices.len() as u32;
    let triangle_offset = triangles.len() as u32;
    // Local indices in first-use order, which keeps a meshlet's vertices in the order its
    // triangles need them and makes the table independent of the mesh's own numbering.
    let mut local: Vec<u32> = Vec::with_capacity(MESHLET_MAX_VERTICES);
    for triangle in group {
        for &index in triangle {
            let local_index = match local.iter().position(|&v| v == index) {
                Some(at) => at,
                None => {
                    local.push(index);
                    local.len() - 1
                }
            };
            triangles.push(local_index as u8);
        }
    }
    // Pad so the next meshlet's run starts on a word: the GPU reads the table as `array<u32>`.
    while !triangles.len().is_multiple_of(4) {
        triangles.push(0);
    }
    vertices.extend_from_slice(&local);

    let bounds = Bounds::from_points(
        local
            .iter()
            .map(|&i| Vec3::from(mesh.positions[i as usize])),
    );
    let (center, radius) = bounds.bounding_sphere();
    let (cone_axis, cone_cutoff) = normal_cone(group, &mesh.positions);
    Meshlet {
        vertex_offset,
        vertex_count: local.len() as u32,
        triangle_offset,
        triangle_count: group.len() as u32,
        center: center.to_array(),
        radius,
        cone_axis: cone_axis.to_array(),
        cone_cutoff,
    }
}

/// The cone every triangle normal of a group lies in.
///
/// The axis is the normalized sum of the face normals and the cutoff follows from the widest
/// one: if every normal is within `α` of the axis, then a view direction `v` sees every
/// triangle from behind exactly when the angle between `v` and the axis is under `90° - α`,
/// which is `dot(axis, v) > sin α`. A cluster spanning more than a hemisphere has no such
/// cone, and gets a cutoff no dot product beats.
fn normal_cone(group: &[[u32; 3]], positions: &[[f32; 3]]) -> (Vec3, f32) {
    let normals: Vec<Vec3> = group
        .iter()
        .filter_map(|t| {
            let [a, b, c] = t.map(|i| Vec3::from(positions[i as usize]));
            let normal = (b - a).cross(c - a);
            (normal.length_squared() > 1e-24).then(|| normal.normalize())
        })
        .collect();
    let axis = normals
        .iter()
        .fold(Vec3::ZERO, |sum, n| sum + *n)
        .normalize_or_zero();
    if axis == Vec3::ZERO {
        return (Vec3::Z, CONE_NEVER_CULLS);
    }
    let widest = normals
        .iter()
        .fold(1.0f32, |lowest, n| lowest.min(axis.dot(*n)));
    if widest <= 0.0 {
        return (axis, CONE_NEVER_CULLS);
    }
    (axis, (1.0 - widest * widest).max(0.0).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of `n` by `n` quads in the XZ plane, facing up: enough triangles to need many
    /// meshlets, with a shape the split has something to work with.
    fn grid(n: usize) -> MeshData {
        let mut mesh = MeshData::default();
        for z in 0..=n {
            for x in 0..=n {
                mesh.positions.push([x as f32, 0.0, z as f32]);
                mesh.normals.push([0.0, 1.0, 0.0]);
                mesh.uvs.push([x as f32 / n as f32, z as f32 / n as f32]);
            }
        }
        let row = (n + 1) as u32;
        for z in 0..n as u32 {
            for x in 0..n as u32 {
                let a = z * row + x;
                mesh.indices
                    .extend_from_slice(&[a, a + row, a + row + 1, a, a + row + 1, a + 1]);
            }
        }
        mesh
    }

    #[test]
    fn every_triangle_lands_in_exactly_one_meshlet() {
        let mesh = grid(24);
        let data = build(&mesh).expect("a grid has meshlets");
        assert_eq!(data.triangle_count(), mesh.indices.len() / 3);

        let mut seen: Vec<[u32; 3]> = data
            .meshlets
            .iter()
            .flat_map(|m| data.triangles_of(m))
            .collect();
        let mut wanted: Vec<[u32; 3]> = mesh
            .indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        assert_eq!(seen.len(), wanted.len(), "no triangle twice, none missing");
        seen.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(seen, wanted, "the same triangles, whatever the order");
    }

    /// Meshlets come out packed rather than half empty, which is what keeps their count down
    /// and, on the path that draws a fixed 124 triangles per meshlet, the vertex work with it.
    ///
    /// The bar is half, not more, because the vertex limit binds before the triangle one: 64
    /// vertices are about a hundred triangles on a smooth surface and fewer where the normals
    /// break, so a full meshlet by vertices is only ever four fifths full by triangles.
    /// Splitting alone gives about a third; the packing pass is what the rest is.
    #[test]
    fn meshlets_are_packed_rather_than_half_empty() {
        for mesh in [grid(24), MeshData::sphere(1.0, 48, 32)] {
            let data = build(&mesh).expect("meshlets");
            let fill =
                data.triangle_count() as f32 / (data.meshlets.len() * MESHLET_MAX_TRIANGLES) as f32;
            let vertices: u32 = data.meshlets.iter().map(|m| m.vertex_count).sum();
            let vertex_fill = vertices as f32 / (data.meshlets.len() * MESHLET_MAX_VERTICES) as f32;
            assert!(
                fill > 0.5 || vertex_fill > 0.9,
                "meshlets are {:.0}% full by triangles and {:.0}% by vertices, over {} of them",
                fill * 100.0,
                vertex_fill * 100.0,
                data.meshlets.len()
            );
        }
    }

    #[test]
    fn meshlets_stay_within_their_limits() {
        for mesh in [grid(24), MeshData::sphere(1.0, 48, 32), MeshData::cube(1.0)] {
            let data = build(&mesh).expect("meshlets");
            assert!(!data.meshlets.is_empty());
            for m in &data.meshlets {
                assert!(m.vertex_count as usize <= MESHLET_MAX_VERTICES, "{m:?}");
                assert!(m.triangle_count as usize <= MESHLET_MAX_TRIANGLES, "{m:?}");
                assert!(m.triangle_count > 0, "an empty meshlet is a wasted draw");
                // The runs stay inside the tables, and each starts on a word.
                assert!(m.vertex_offset + m.vertex_count <= data.vertices.len() as u32);
                assert!(m.triangle_offset.is_multiple_of(4));
                let end = m.triangle_offset + m.triangle_count * 3;
                assert!(end <= data.triangles.len() as u32);
            }
        }
    }

    #[test]
    fn bounds_contain_their_vertices_and_cones_are_valid() {
        let mesh = MeshData::sphere(2.0, 32, 24);
        let data = build(&mesh).expect("meshlets");
        for m in &data.meshlets {
            let center = Vec3::from(m.center);
            for &index in &data.vertices[m.vertex_offset as usize..][..m.vertex_count as usize] {
                let p = Vec3::from(mesh.positions[index as usize]);
                assert!(
                    p.distance(center) <= m.radius + 1e-4,
                    "vertex {p} outside the sphere of {m:?}"
                );
            }
            let axis = Vec3::from(m.cone_axis);
            assert!((axis.length() - 1.0).abs() < 1e-5, "axis is a unit vector");
            assert!((0.0..=1.0).contains(&m.cone_cutoff), "{m:?}");
            if m.cone_cutoff >= CONE_NEVER_CULLS {
                continue;
            }
            // The cone's promise: a direction that beats the cutoff sees every triangle of the
            // meshlet from behind.
            for triangle in data.triangles_of(m) {
                let [a, b, c] = triangle.map(|i| Vec3::from(mesh.positions[i as usize]));
                let normal = (b - a).cross(c - a).normalize_or_zero();
                if normal == Vec3::ZERO {
                    continue;
                }
                // The tightest direction the test would cull at: exactly on the cutoff, which
                // is where the widest normal in the cone is at a right angle to the viewer.
                let angle = m.cone_cutoff.acos();
                let perpendicular = axis.any_orthonormal_vector();
                let view = (axis * angle.cos() + perpendicular * angle.sin()).normalize();
                assert!(axis.dot(view) >= m.cone_cutoff - 1e-5, "{m:?}");
                assert!(
                    normal.dot(view) >= -1e-4,
                    "the cone culled a triangle facing the viewer: {m:?}"
                );
            }
        }
    }

    /// A cube's six faces point six ways, which is more than a hemisphere: no cone can cull it.
    #[test]
    fn a_cluster_facing_every_way_is_never_cone_culled() {
        let cube = MeshData::cube(1.0);
        let data = build(&cube).expect("meshlets");
        assert_eq!(data.meshlets.len(), 1, "12 triangles fit one meshlet");
        assert_eq!(data.meshlets[0].cone_cutoff, CONE_NEVER_CULLS);
        // A single flat face, on the other hand, is as tight as a cone gets.
        let plane = build(&MeshData::plane(1.0, 1.0)).expect("meshlets");
        assert!(
            plane.meshlets[0].cone_cutoff < 1e-6,
            "{:?}",
            plane.meshlets[0]
        );
        assert!(Vec3::from(plane.meshlets[0].cone_axis).dot(Vec3::Y) > 0.999);
    }

    #[test]
    fn the_same_mesh_always_gives_the_same_meshlets() {
        let mesh = MeshData::sphere(1.0, 64, 48);
        let once = build(&mesh).expect("meshlets");
        let again = build(&mesh.clone()).expect("meshlets");
        assert_eq!(once, again);
        // Byte for byte, which is what a cooked pack compares as.
        assert_eq!(
            bytemuck_free_bytes(&once),
            bytemuck_free_bytes(&again),
            "the tables are identical"
        );
    }

    /// The tables as bytes, without depending on a `Pod` layout the asset crate doesn't need.
    fn bytemuck_free_bytes(data: &MeshletData) -> Vec<u8> {
        let mut bytes = Vec::new();
        for m in &data.meshlets {
            bytes.extend_from_slice(&m.vertex_offset.to_le_bytes());
            bytes.extend_from_slice(&m.triangle_offset.to_le_bytes());
            bytes.extend(m.center.iter().flat_map(|f| f.to_le_bytes()));
            bytes.extend_from_slice(&m.radius.to_le_bytes());
            bytes.extend(m.cone_axis.iter().flat_map(|f| f.to_le_bytes()));
            bytes.extend_from_slice(&m.cone_cutoff.to_le_bytes());
        }
        bytes.extend(data.vertices.iter().flat_map(|v| v.to_le_bytes()));
        bytes.extend_from_slice(&data.triangles);
        bytes
    }

    #[test]
    fn meshes_with_nothing_to_cluster_have_no_meshlets() {
        assert!(build(&MeshData::default()).is_none());
        let mut skinned = MeshData::cube(1.0);
        skinned.joints = vec![[0; 4]; skinned.positions.len()];
        skinned.weights = vec![[1.0, 0.0, 0.0, 0.0]; skinned.positions.len()];
        assert!(
            build(&skinned).is_none(),
            "skinned meshes stay on the vertex path"
        );
    }

    /// A mesh of one vertex repeated has no split to make; the builder must still end.
    #[test]
    fn degenerate_meshes_do_not_spin_forever() {
        let mut mesh = MeshData::default();
        mesh.positions = vec![[0.0, 0.0, 0.0]; 600];
        mesh.normals = vec![[0.0, 1.0, 0.0]; 600];
        mesh.uvs = vec![[0.0, 0.0]; 600];
        mesh.indices = (0..600).collect();
        let data = build(&mesh).expect("meshlets");
        assert_eq!(data.triangle_count(), 200);
        assert!(
            data.meshlets
                .iter()
                .all(|m| m.cone_cutoff == CONE_NEVER_CULLS)
        );
    }
}

//! Quadric edge collapse: halving a group of clusters' triangles while its boundary stays put.
//!
//! The classic Garland–Heckbert scheme. Every vertex carries a **quadric**, the sum of the
//! squared-distance forms of the planes of the triangles around it, so
//! `error(p) = pᵀ Q p` says how far `p` has drifted from the surface the vertex used to
//! describe. Collapsing an edge merges the two quadrics, and the cost of the collapse is that
//! error at the position the merged vertex takes.
//!
//! # Locked vertices
//!
//! What this is for is one group of a cluster DAG ([`crate::dag`]), and a group has neighbours.
//! Vertices on the group's outer boundary are **locked**: they never move and they are never
//! removed, so the group's edge comes out exactly as it went in and the clusters cut from the
//! simplified group still meet their neighbours' vertex for vertex. An edge with both ends
//! locked is never collapsed at all, which is what keeps the boundary's *edges*, not only its
//! vertices.
//!
//! This is also the simplifier's main cost. A group whose boundary is most of it — a long thin
//! group, or the last few clusters of a small mesh — has little left to collapse and comes out
//! barely simpler than it went in. The DAG builder groups by shared edges for exactly this
//! reason: a compact group has a short boundary.
//!
//! # Determinism
//!
//! A priority queue of collapses would be at the mercy of how ties break. Instead each **pass**
//! scores every edge, sorts the candidates by `(cost, a, b)` — a total order, since the
//! vertices are distinct — and applies them greedily, skipping any collapse that touches a
//! vertex an earlier collapse in the same pass has already moved or whose neighbourhood it
//! changed. Passes repeat until the target is met or nothing can be collapsed. The result
//! depends on nothing but the input.
//!
//! # Seams
//!
//! Topology is built over vertices welded by exact position, so a UV seam — the same point
//! twice with different texture coordinates — is one vertex here and the surface is connected
//! across it. The simplified mesh therefore has one vertex where the seam was, carrying the
//! attributes of the first of the two. A seam in a coarse level is a little of the texture
//! pulled across it; the alternative is a crack, or a simplifier that cannot cross a seam at
//! all and leaves every seam at full density.

use std::collections::BTreeMap;

use glam::Vec3;

use crate::{Mesh, Vertex};

/// What [`simplify`] produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Simplified {
    pub mesh: Mesh,
    /// How far the simplification moved the surface, in the mesh's own units: the largest
    /// area-weighted root-mean-square distance any one collapse introduced.
    ///
    /// This is the number the DAG projects onto the screen to decide whether a cluster is fine
    /// enough, so it has to be a distance rather than the quadric's own squared, area-scaled
    /// form.
    pub error: f32,
    /// Vertices that stayed locked, as indices into [`Simplified::mesh`]. The DAG re-splits the
    /// result and needs to know which vertices are still on the group's boundary.
    pub locked: Vec<bool>,
}

/// Collapses edges of `mesh` until it has at most `target_triangles`, never moving or removing
/// a vertex `locked` marks.
///
/// `locked` is one flag per vertex of `mesh`; a shorter slice locks nothing past its end. The
/// result's vertices are compacted, so nothing it holds is unused.
pub fn simplify(mesh: &Mesh, locked: &[bool], target_triangles: usize) -> Simplified {
    let mut state = State::weld(mesh, locked);
    if state.triangles.is_empty() {
        return Simplified::default();
    }
    while state.live > target_triangles {
        if !state.pass(target_triangles) {
            break;
        }
    }
    state.finish()
}

/// The sum of the planes' squared-distance forms around a vertex, and the area they came to.
///
/// Stored as the upper triangle of the symmetric 4×4 matrix, in the order
/// `xx xy xz xw yy yz yw zz zw ww`. `weight` is the total triangle area folded in, which turns
/// the quadric's value back into a distance: `sqrt(error / weight)` is the area-weighted RMS
/// distance from the planes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Quadric {
    m: [f32; 10],
    weight: f32,
}

impl Quadric {
    /// The quadric of the plane through `point` with unit normal `normal`, scaled by `weight`
    /// (a triangle's area, so large triangles pull harder than the slivers around them).
    fn plane(normal: Vec3, point: Vec3, weight: f32) -> Self {
        let d = -normal.dot(point);
        let (a, b, c) = (normal.x, normal.y, normal.z);
        Self {
            m: [
                a * a * weight,
                a * b * weight,
                a * c * weight,
                a * d * weight,
                b * b * weight,
                b * c * weight,
                b * d * weight,
                c * c * weight,
                c * d * weight,
                d * d * weight,
            ],
            weight,
        }
    }

    fn add(&mut self, other: &Self) {
        for (into, from) in self.m.iter_mut().zip(other.m) {
            *into += from;
        }
        self.weight += other.weight;
    }

    fn sum(a: &Self, b: &Self) -> Self {
        let mut sum = *a;
        sum.add(b);
        sum
    }

    /// `vᵀ Q v` for `v = (p, 1)`: the area-weighted sum of squared distances from `p` to the
    /// planes this quadric holds. Never below zero, whatever rounding did.
    fn error(&self, p: Vec3) -> f32 {
        let [xx, xy, xz, xw, yy, yz, yw, zz, zw, ww] = self.m;
        let value = xx * p.x * p.x
            + 2.0 * xy * p.x * p.y
            + 2.0 * xz * p.x * p.z
            + 2.0 * xw * p.x
            + yy * p.y * p.y
            + 2.0 * yz * p.y * p.z
            + 2.0 * yw * p.y
            + zz * p.z * p.z
            + 2.0 * zw * p.z
            + ww;
        value.max(0.0)
    }

    /// The error at `p` as a distance: the root mean square over the area folded in.
    fn distance(&self, p: Vec3) -> f32 {
        if self.weight <= 0.0 {
            return 0.0;
        }
        (self.error(p) / self.weight).max(0.0).sqrt()
    }
}

/// The mesh mid-collapse: welded vertices, their triangles, and who has been merged into whom.
struct State {
    positions: Vec<Vec3>,
    attributes: Vec<Vertex>,
    locked: Vec<bool>,
    quadrics: Vec<Quadric>,
    /// Triangles over welded vertices; a removed one is `None`.
    triangles: Vec<Option<[u32; 3]>>,
    /// Triangles each vertex is a corner of. May name removed triangles and triangles the
    /// vertex has been collapsed out of, which every walk filters.
    incident: Vec<Vec<u32>>,
    /// Where a collapsed vertex went, or itself.
    merged: Vec<u32>,
    live: usize,
    error: f32,
}

impl State {
    /// Welds `mesh` by exact vertex position and builds the quadrics.
    ///
    /// Welding is what makes the surface connected across an attribute seam. It is by exact
    /// bits rather than by distance: a tolerance would need a spatial structure and a rule for
    /// what to do when a welds to b and b to c but a not to c, and cooked meshes that share a
    /// position share it exactly.
    fn weld(mesh: &Mesh, locked: &[bool]) -> Self {
        let mut ids: BTreeMap<[u32; 3], u32> = BTreeMap::new();
        let mut weld = vec![0u32; mesh.vertices.len()];
        let mut state = Self {
            positions: Vec::new(),
            attributes: Vec::new(),
            locked: Vec::new(),
            quadrics: Vec::new(),
            triangles: Vec::new(),
            incident: Vec::new(),
            merged: Vec::new(),
            live: 0,
            error: 0.0,
        };
        for (source, vertex) in mesh.vertices.iter().enumerate() {
            // `+ 0.0` folds -0.0 onto 0.0, which are the same point and would otherwise weld
            // apart.
            let key = vertex.position.map(|f| (f + 0.0).to_bits());
            let id = *ids.entry(key).or_insert_with(|| {
                state.positions.push(Vec3::from(vertex.position));
                state.attributes.push(*vertex);
                state.locked.push(false);
                state.quadrics.push(Quadric::default());
                state.incident.push(Vec::new());
                state.merged.push(state.positions.len() as u32 - 1);
                state.positions.len() as u32 - 1
            });
            weld[source] = id;
            // A welded vertex is locked when any of the vertices at that point is: the group's
            // boundary is a set of positions, not of attribute vertices.
            if locked.get(source).copied().unwrap_or(false) {
                state.locked[id as usize] = true;
            }
        }
        for triangle in mesh.triangles() {
            let welded = triangle.map(|i| weld[i as usize]);
            if welded[0] == welded[1] || welded[1] == welded[2] || welded[0] == welded[2] {
                continue;
            }
            let index = state.triangles.len() as u32;
            state.triangles.push(Some(welded));
            state.live += 1;
            for &corner in &welded {
                state.incident[corner as usize].push(index);
            }
            let [a, b, c] = welded.map(|i| state.positions[i as usize]);
            let cross = (b - a).cross(c - a);
            let area = cross.length() * 0.5;
            if let Some(normal) = cross.try_normalize() {
                let plane = Quadric::plane(normal, a, area);
                for &corner in &welded {
                    state.quadrics[corner as usize].add(&plane);
                }
            }
        }
        state
    }

    /// The triangles a vertex is still a corner of, in index order.
    fn triangles_of(&self, vertex: u32) -> impl Iterator<Item = (u32, [u32; 3])> + '_ {
        self.incident[vertex as usize].iter().filter_map(move |&t| {
            let corners = self.triangles[t as usize]?;
            corners.contains(&vertex).then_some((t, corners))
        })
    }

    /// One pass: scores every edge, then applies the cheapest collapses that do not disturb
    /// each other. Returns whether anything was collapsed.
    fn pass(&mut self, target: usize) -> bool {
        let mut edges: Vec<[u32; 2]> = Vec::new();
        for triangle in self.triangles.iter().flatten() {
            for pair in [[0, 1], [1, 2], [2, 0]] {
                let (a, b) = (triangle[pair[0]], triangle[pair[1]]);
                edges.push(if a < b { [a, b] } else { [b, a] });
            }
        }
        edges.sort_unstable();
        edges.dedup();

        let mut candidates: Vec<(f32, [u32; 2], Vec3)> = Vec::new();
        for edge in edges {
            if let Some((cost, position)) = self.score(edge[0], edge[1]) {
                candidates.push((cost, edge, position));
            }
        }
        // `(cost, a, b)` is a total order — the pairs are distinct — so the order the
        // collapses are tried in depends on nothing but the mesh.
        candidates.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));

        let mut touched = vec![false; self.positions.len()];
        let mut collapsed = false;
        for (_, [a, b], position) in candidates {
            if self.live <= target {
                break;
            }
            if touched[a as usize] || touched[b as usize] {
                continue;
            }
            // A collapse changes the triangles around both ends, so the whole neighbourhood is
            // out of bounds for the rest of the pass and every score stays the one that was
            // measured.
            for vertex in [a, b] {
                for (_, corners) in self.triangles_of(vertex) {
                    for corner in corners {
                        touched[corner as usize] = true;
                    }
                }
            }
            // A score is only stale if the pass moved something, which `touched` has just
            // ruled out, so it is applied without rescoring.
            if self.collapse(a, b, position) {
                collapsed = true;
            }
        }
        collapsed
    }

    /// The cost of collapsing `(a, b)` and the position the survivor takes, or `None` when the
    /// collapse is not allowed: both ends locked, the topology would change, or a triangle
    /// would turn inside out.
    fn score(&self, a: u32, b: u32) -> Option<(f32, Vec3)> {
        let (locked_a, locked_b) = (self.locked[a as usize], self.locked[b as usize]);
        if locked_a && locked_b {
            return None;
        }
        if !self.link_condition(a, b) {
            return None;
        }
        let quadric = Quadric::sum(&self.quadrics[a as usize], &self.quadrics[b as usize]);
        let (pa, pb) = (self.positions[a as usize], self.positions[b as usize]);
        // Three candidates rather than the quadric's own minimum: inverting the 3×3 is
        // ill-conditioned exactly where a mesh is flat, which is most of it, and a position
        // off the surface there is worse than one of the two vertices.
        let candidates: &[Vec3] = match (locked_a, locked_b) {
            (true, _) => &[pa],
            (_, true) => &[pb],
            _ => &[pa, pb, (pa + pb) * 0.5],
        };
        let mut best: Option<(f32, Vec3)> = None;
        for &position in candidates {
            let cost = quadric.error(position);
            if best.is_none_or(|(lowest, _)| cost < lowest) {
                best = Some((cost, position));
            }
        }
        let (cost, position) = best?;
        if self.would_flip(a, b, position) || self.would_flip(b, a, position) {
            return None;
        }
        Some((cost, position))
    }

    /// Whether collapsing `(a, b)` keeps the mesh a mesh.
    ///
    /// The link condition: the vertices adjacent to both `a` and `b` must be exactly the ones
    /// opposite the edge in the triangles that hold it. A vertex adjacent to both some other
    /// way means the edge closes a tunnel or pinches two sheets together, and collapsing it
    /// would fold the surface onto itself. The edge must also be held by one triangle (a
    /// boundary edge) or two (an interior one); anything else is already non-manifold and is
    /// left alone.
    fn link_condition(&self, a: u32, b: u32) -> bool {
        let mut opposite: Vec<u32> = Vec::new();
        for (_, corners) in self.triangles_of(a) {
            if corners.contains(&b) {
                opposite.extend(corners.iter().copied().filter(|&c| c != a && c != b));
            }
        }
        if opposite.is_empty() || opposite.len() > 2 {
            return false;
        }
        let neighbours = |vertex: u32| {
            let mut all: Vec<u32> = self
                .triangles_of(vertex)
                .flat_map(|(_, corners)| corners)
                .filter(|&c| c != vertex)
                .collect();
            all.sort_unstable();
            all.dedup();
            all
        };
        let (mut of_a, of_b) = (neighbours(a), neighbours(b));
        of_a.retain(|c| of_b.contains(c));
        opposite.sort_unstable();
        opposite.dedup();
        of_a == opposite
    }

    /// Whether moving `vertex` to `position` (with `into` about to take its place) turns any of
    /// its triangles inside out or flattens one to nothing. The triangles holding the edge
    /// itself are about to be removed, so they are skipped.
    fn would_flip(&self, vertex: u32, into: u32, position: Vec3) -> bool {
        for (_, corners) in self.triangles_of(vertex) {
            if corners.contains(&into) {
                continue;
            }
            let before = corners.map(|i| self.positions[i as usize]);
            let after = corners.map(|i| {
                if i == vertex {
                    position
                } else {
                    self.positions[i as usize]
                }
            });
            let old = (before[1] - before[0]).cross(before[2] - before[0]);
            let new = (after[1] - after[0]).cross(after[2] - after[0]);
            // A triangle that was already degenerate has no normal to keep.
            if old.length_squared() <= f32::EPSILON {
                continue;
            }
            if new.length_squared() <= f32::EPSILON || old.normalize().dot(new.normalize()) <= 0.0 {
                return true;
            }
        }
        false
    }

    /// Merges `a` into `b` at `position`. Returns whether any triangle went away, which is the
    /// only thing that makes progress.
    fn collapse(&mut self, a: u32, b: u32, position: Vec3) -> bool {
        debug_assert!(!self.locked[a as usize] || self.positions[a as usize] == position);
        debug_assert!(!self.locked[b as usize] || self.positions[b as usize] == position);
        let quadric = Quadric::sum(&self.quadrics[a as usize], &self.quadrics[b as usize]);
        self.error = self.error.max(quadric.distance(position));

        let (pa, pb) = (self.positions[a as usize], self.positions[b as usize]);
        // The attributes the survivor keeps: the vertex the position came from, or the middle
        // of the two when the position is the middle.
        let attributes = if position == pa {
            self.attributes[a as usize]
        } else if position == pb {
            self.attributes[b as usize]
        } else {
            self.attributes[a as usize].lerp(self.attributes[b as usize], 0.5)
        };

        let mut removed = 0;
        let touching: Vec<(u32, [u32; 3])> = self.triangles_of(a).collect();
        for (index, corners) in touching {
            if corners.contains(&b) {
                self.triangles[index as usize] = None;
                removed += 1;
                continue;
            }
            self.triangles[index as usize] = Some(corners.map(|c| if c == a { b } else { c }));
            self.incident[b as usize].push(index);
        }
        self.incident[a as usize].clear();
        self.positions[b as usize] = position;
        self.attributes[b as usize] = Vertex {
            position: position.to_array(),
            ..attributes
        };
        self.quadrics[b as usize] = quadric;
        self.locked[b as usize] = self.locked[a as usize] || self.locked[b as usize];
        self.merged[a as usize] = b;
        self.live -= removed;
        removed > 0
    }

    /// The simplified mesh, with its vertices compacted into the order their triangles first
    /// use them.
    fn finish(self) -> Simplified {
        let mut mesh = Mesh::default();
        let mut locked = Vec::new();
        let mut emitted = vec![u32::MAX; self.positions.len()];
        for corners in self.triangles.iter().flatten() {
            for &corner in corners {
                let at = &mut emitted[corner as usize];
                if *at == u32::MAX {
                    *at = mesh.vertices.len() as u32;
                    mesh.vertices.push(self.attributes[corner as usize]);
                    locked.push(self.locked[corner as usize]);
                }
                mesh.indices.push(*at);
            }
        }
        Simplified {
            mesh,
            error: self.error,
            locked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of `n` by `n` quads in the XZ plane, displaced by a smooth bump so the surface
    /// has curvature for the quadrics to weigh.
    fn grid(n: usize) -> Mesh {
        let mut mesh = Mesh::default();
        for z in 0..=n {
            for x in 0..=n {
                let (u, v) = (x as f32 / n as f32, z as f32 / n as f32);
                let height = (u * std::f32::consts::TAU).sin() * (v * std::f32::consts::TAU).cos();
                mesh.vertices.push(Vertex {
                    position: [x as f32, height, z as f32],
                    normal: [0.0, 1.0, 0.0],
                    uv: [u, v],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [u, v],
                });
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

    /// An icosphere-ish sphere by latitude and longitude: a closed surface, so every edge has
    /// two triangles and the boundary rules are not what limits the collapse.
    fn sphere(rings: usize, segments: usize) -> Mesh {
        let mut mesh = Mesh::default();
        for ring in 0..=rings {
            let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
            for segment in 0..segments {
                let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
                let normal = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
                mesh.vertices.push(Vertex {
                    position: normal.to_array(),
                    normal: normal.to_array(),
                    uv: [segment as f32 / segments as f32, ring as f32 / rings as f32],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [0.0, 0.0],
                });
            }
        }
        let row = segments as u32;
        for ring in 0..rings as u32 {
            for segment in 0..row {
                let next = (segment + 1) % row;
                let (a, b) = (ring * row + segment, ring * row + next);
                let (c, d) = ((ring + 1) * row + segment, (ring + 1) * row + next);
                mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
            }
        }
        mesh
    }

    /// Every index a simplified mesh holds names a vertex it holds, and no triangle is
    /// degenerate: the two things a collapse gone wrong shows up as.
    fn check_sound(result: &Simplified) {
        for triangle in result.mesh.triangles() {
            assert!(
                triangle
                    .iter()
                    .all(|&i| (i as usize) < result.mesh.vertices.len()),
                "an index points past the vertices"
            );
            assert!(
                triangle[0] != triangle[1]
                    && triangle[1] != triangle[2]
                    && triangle[0] != triangle[2],
                "a degenerate triangle survived: {triangle:?}"
            );
        }
        assert_eq!(result.locked.len(), result.mesh.vertices.len());
        assert_eq!(
            result.mesh.triangle_count(),
            result.mesh.indices.len() / 3,
            "the index count is a multiple of three"
        );
    }

    #[test]
    fn a_closed_surface_halves() {
        let mesh = sphere(24, 32);
        let target = mesh.triangle_count() / 2;
        let result = simplify(&mesh, &[], target);
        check_sound(&result);
        assert!(
            result.mesh.triangle_count() <= target,
            "{} triangles, wanted at most {target}",
            result.mesh.triangle_count()
        );
        // Halving a sphere of radius 1 moves the surface, but not far.
        assert!(result.error > 0.0 && result.error < 0.1, "{}", result.error);
    }

    #[test]
    fn locked_vertices_never_move_and_never_go_away() {
        let mesh = grid(20);
        // The whole outer ring, which is what a group's boundary looks like.
        let locked: Vec<bool> = mesh
            .vertices
            .iter()
            .map(|v| {
                let (x, z) = (v.position[0], v.position[2]);
                x == 0.0 || z == 0.0 || x == 20.0 || z == 20.0
            })
            .collect();
        let wanted: Vec<[f32; 3]> = mesh
            .vertices
            .iter()
            .zip(&locked)
            .filter(|&(_, &locked)| locked)
            .map(|(v, _)| v.position)
            .collect();
        let result = simplify(&mesh, &locked, mesh.triangle_count() / 4);
        check_sound(&result);
        let survivors: Vec<[f32; 3]> = result
            .mesh
            .vertices
            .iter()
            .map(|v| v.position)
            .filter(|p| wanted.contains(p))
            .collect();
        for position in &wanted {
            assert!(
                survivors.contains(position),
                "the boundary vertex {position:?} was collapsed away"
            );
        }
        for (vertex, &locked) in result.mesh.vertices.iter().zip(&result.locked) {
            if locked {
                assert!(
                    wanted.contains(&vertex.position),
                    "{:?} came out locked but was not on the boundary",
                    vertex.position
                );
            }
        }
    }

    /// A group's boundary *edges* have to survive, not only its vertices: a cluster meeting
    /// this one from a finer level shares those edges, and an edge collapsed along the
    /// boundary would leave a crack.
    #[test]
    fn boundary_edges_survive_whole() {
        let mesh = grid(16);
        let locked: Vec<bool> = mesh
            .vertices
            .iter()
            .map(|v| {
                let (x, z) = (v.position[0], v.position[2]);
                x == 0.0 || z == 0.0 || x == 16.0 || z == 16.0
            })
            .collect();
        // The mesh's real boundary: an edge only one triangle holds. Not "every edge between
        // two locked vertices" — collapsing the interior onto the boundary makes new edges
        // between locked vertices that were never on it.
        let boundary = |mesh: &Mesh| {
            let mut counts: std::collections::BTreeMap<[[u32; 3]; 2], u32> = Default::default();
            for triangle in mesh.triangles() {
                for pair in [[0, 1], [1, 2], [2, 0]] {
                    let mut edge = [
                        mesh.vertices[triangle[pair[0]] as usize]
                            .position
                            .map(f32::to_bits),
                        mesh.vertices[triangle[pair[1]] as usize]
                            .position
                            .map(f32::to_bits),
                    ];
                    edge.sort();
                    *counts.entry(edge).or_default() += 1;
                }
            }
            let mut edges: Vec<[[u32; 3]; 2]> = counts
                .into_iter()
                .filter(|(_, count)| *count == 1)
                .map(|(edge, _)| edge)
                .collect();
            edges.sort();
            edges
        };
        let before = boundary(&mesh);
        let result = simplify(&mesh, &locked, 8);
        let after = boundary(&result.mesh);
        assert!(!before.is_empty());
        assert_eq!(before, after, "the boundary edges changed");
    }

    #[test]
    fn the_same_mesh_always_simplifies_the_same_way() {
        let mesh = sphere(18, 24);
        let once = simplify(&mesh, &[], 200);
        let again = simplify(&mesh.clone(), &[], 200);
        assert_eq!(once, again);
    }

    /// A target it cannot reach must end, not spin: a fully locked mesh has no collapse at all.
    #[test]
    fn a_mesh_that_cannot_be_simplified_comes_back_whole() {
        let mesh = grid(6);
        let locked = vec![true; mesh.vertices.len()];
        let result = simplify(&mesh, &locked, 1);
        check_sound(&result);
        assert_eq!(result.mesh.triangle_count(), mesh.triangle_count());
        assert_eq!(result.error, 0.0, "nothing moved, so nothing was lost");
    }

    /// A seam — the same position twice with different texture coordinates — is welded for
    /// topology, so the simplifier can cross it instead of leaving a wall of full-density
    /// triangles down the middle of the mesh.
    #[test]
    fn a_uv_seam_does_not_stop_the_collapse() {
        let mut mesh = grid(12);
        // Duplicate the middle column's vertices with a different uv, and point the triangles
        // on one side at the copies: the same geometry, with a seam.
        let originals = mesh.vertices.len();
        let seam: Vec<u32> = (0..originals as u32)
            .filter(|&i| mesh.vertices[i as usize].position[0] == 6.0)
            .collect();
        let mut copy = std::collections::BTreeMap::new();
        for &index in &seam {
            let mut vertex = mesh.vertices[index as usize];
            vertex.uv[0] = 1.0 - vertex.uv[0];
            copy.insert(index, mesh.vertices.len() as u32);
            mesh.vertices.push(vertex);
        }
        for chunk in mesh.indices.chunks_mut(3) {
            let right = chunk
                .iter()
                .all(|&i| mesh.vertices[i as usize].position[0] >= 6.0);
            if right {
                for index in chunk {
                    if let Some(&replacement) = copy.get(index) {
                        *index = replacement;
                    }
                }
            }
        }
        let result = simplify(&mesh, &[], 40);
        check_sound(&result);
        assert!(
            result.mesh.triangle_count() <= 40,
            "the seam stopped the collapse at {} triangles",
            result.mesh.triangle_count()
        );
    }

    #[test]
    fn nothing_to_simplify_is_not_an_error() {
        assert_eq!(simplify(&Mesh::default(), &[], 0), Simplified::default());
        let degenerate = Mesh {
            vertices: vec![Vertex::default(); 3],
            indices: vec![0, 1, 2],
        };
        assert_eq!(simplify(&degenerate, &[], 0), Simplified::default());
    }
}

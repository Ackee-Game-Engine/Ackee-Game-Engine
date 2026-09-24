//! A simplifier that keeps skin weights and morph targets: half-edge collapse onto a vertex
//! that was already there.
//!
//! `ackee_geometry::simplify` is the engine's simplifier and is not the one to use here. It
//! works on the virtual geometry vertex — position, normal, texture coordinates, tangent — and
//! nothing else, and it is free to put the surviving vertex of a collapse at the midpoint of
//! the edge. Both are right for what it is for and wrong for a character: there is no sensible
//! midpoint of two sets of eight bone weights, and a morph target's delta at an invented vertex
//! would have to be invented too.
//!
//! So this one collapses `b` **onto** `a`: every surviving vertex is one of the originals, at
//! its original position. The kept vertices are a subset of the input's, in the input's order,
//! so every per-vertex attribute — texture coordinates, both sets of joints and weights,
//! colours, and every one of the fifty-two morph targets — carries over by index without ever
//! being interpolated. That restriction is the whole design.
//!
//! What it costs is the usual: the edge chosen is the cheapest by the Garland–Heckbert quadric
//! at one of its two ends rather than at the optimum, so a level comes out a little coarser for
//! the same triangle count than a simplifier free to move vertices would manage.
//!
//! **Seams.** Topology is built over vertices welded by position, so a texture seam is one
//! vertex here and the surface is connected across it; the neck seam and the wrap column of
//! every chart therefore simplify like the rest of the mesh instead of standing there at full
//! density. The cost is that the survivor of a welded group carries one of the group's texture
//! coordinates, so a lower level pulls a little of the texture across each seam. Vertices on a
//! mesh's **boundary** — an outfit's hem, the neck ring at the bottom of the head — are locked
//! instead, because losing those changes the silhouette.
//!
//! **Determinism.** Each pass scores every edge, sorts the candidates by `(cost, a, b)` — a
//! total order — and applies them greedily, skipping any collapse whose neighbourhood an
//! earlier collapse in the same pass has disturbed. Passes repeat until the target is met or
//! nothing can be collapsed. The result depends on the mesh and nothing else.

use std::collections::{BTreeMap, BTreeSet};

use ackee_asset::{MeshData, MorphTarget};
use glam::Vec3;

/// Collapses edges of `mesh` until it has at most `target_triangles`, keeping every attribute
/// of the vertices that survive.
pub fn simplify(mesh: &MeshData, target_triangles: usize) -> MeshData {
    let mut state = State::weld(mesh);
    while state.live > target_triangles {
        if !state.pass(target_triangles) {
            break;
        }
    }
    state.finish(mesh)
}

/// The sum of the squared-distance forms of the planes around a vertex, stored as the upper
/// triangle of the symmetric 4x4 in the order `xx xy xz xw yy yz yw zz zw ww`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Quadric {
    m: [f64; 10],
}

impl Quadric {
    fn plane(normal: Vec3, point: Vec3, weight: f32) -> Self {
        let (a, b, c) = (normal.x as f64, normal.y as f64, normal.z as f64);
        let d = -(normal.dot(point) as f64);
        let w = weight as f64;
        Self {
            m: [
                a * a * w,
                a * b * w,
                a * c * w,
                a * d * w,
                b * b * w,
                b * c * w,
                b * d * w,
                c * c * w,
                c * d * w,
                d * d * w,
            ],
        }
    }

    fn add(&mut self, other: &Self) {
        for (into, from) in self.m.iter_mut().zip(other.m) {
            *into += from;
        }
    }

    /// `vᵀ Q v` for `v = (p, 1)`, never below zero whatever rounding did.
    fn error(&self, p: Vec3) -> f64 {
        let [xx, xy, xz, xw, yy, yz, yw, zz, zw, ww] = self.m;
        let (x, y, z) = (p.x as f64, p.y as f64, p.z as f64);
        (xx * x * x
            + 2.0 * xy * x * y
            + 2.0 * xz * x * z
            + 2.0 * xw * x
            + yy * y * y
            + 2.0 * yz * y * z
            + 2.0 * yw * y
            + zz * z * z
            + 2.0 * zw * z
            + ww)
            .max(0.0)
    }
}

struct State {
    positions: Vec<Vec3>,
    /// The lowest original vertex index at each welded position: what survives into the
    /// result and whose attributes it carries.
    representative: Vec<u32>,
    locked: Vec<bool>,
    quadrics: Vec<Quadric>,
    triangles: Vec<Option<[u32; 3]>>,
    incident: Vec<Vec<u32>>,
    merged: Vec<u32>,
    live: usize,
}

impl State {
    fn weld(mesh: &MeshData) -> Self {
        let mut ids: BTreeMap<[i32; 3], u32> = BTreeMap::new();
        let mut weld = vec![0u32; mesh.positions.len()];
        let mut state = Self {
            positions: Vec::new(),
            representative: Vec::new(),
            locked: Vec::new(),
            quadrics: Vec::new(),
            triangles: Vec::new(),
            incident: Vec::new(),
            merged: Vec::new(),
            live: 0,
        };
        for (source, position) in mesh.positions.iter().enumerate() {
            let point = Vec3::from(*position);
            let id = *ids
                .entry(crate::surface::weld_key(point))
                .or_insert_with(|| {
                    state.positions.push(point);
                    state.representative.push(source as u32);
                    state.locked.push(false);
                    state.quadrics.push(Quadric::default());
                    state.incident.push(Vec::new());
                    state.merged.push(state.positions.len() as u32 - 1);
                    state.positions.len() as u32 - 1
                });
            weld[source] = id;
        }
        let mut edges: BTreeMap<[u32; 2], u32> = BTreeMap::new();
        for triangle in mesh.indices.chunks(3) {
            if triangle.len() < 3 {
                continue;
            }
            let welded = [0, 1, 2].map(|k| weld[triangle[k] as usize]);
            if welded[0] == welded[1] || welded[1] == welded[2] || welded[0] == welded[2] {
                continue;
            }
            let index = state.triangles.len() as u32;
            state.triangles.push(Some(welded));
            state.live += 1;
            for &corner in &welded {
                state.incident[corner as usize].push(index);
            }
            for pair in [[0, 1], [1, 2], [2, 0]] {
                let (a, b) = (welded[pair[0]], welded[pair[1]]);
                *edges
                    .entry(if a < b { [a, b] } else { [b, a] })
                    .or_insert(0) += 1;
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
        // An edge with one triangle is a boundary; its ends stay where they are.
        for (edge, count) in edges {
            if count == 1 {
                state.locked[edge[0] as usize] = true;
                state.locked[edge[1] as usize] = true;
            }
        }
        state
    }

    fn triangles_of(&self, vertex: u32) -> impl Iterator<Item = (u32, [u32; 3])> + '_ {
        self.incident[vertex as usize].iter().filter_map(move |&t| {
            let corners = self.triangles[t as usize]?;
            corners.contains(&vertex).then_some((t, corners))
        })
    }

    fn neighbours(&self, vertex: u32) -> BTreeSet<u32> {
        self.triangles_of(vertex)
            .flat_map(|(_, corners)| corners)
            .filter(|&corner| corner != vertex)
            .collect()
    }

    /// The link condition: the vertices adjacent to both ends are exactly the ones opposite
    /// the triangles the edge is in, or the collapse would pinch the surface.
    fn link_condition(&self, a: u32, b: u32) -> bool {
        let shared: Vec<u32> = self
            .neighbours(a)
            .intersection(&self.neighbours(b))
            .copied()
            .collect();
        let both = self
            .triangles_of(a)
            .filter(|(_, corners)| corners.contains(&b))
            .count();
        both > 0 && shared.len() == both
    }

    /// Whether moving `from` onto `to` turns any triangle inside out.
    fn folds(&self, from: u32, to: u32) -> bool {
        let target = self.positions[to as usize];
        for (_, corners) in self.triangles_of(from) {
            if corners.contains(&to) {
                continue;
            }
            let before = corners.map(|i| self.positions[i as usize]);
            let after = corners.map(|i| {
                if i == from {
                    target
                } else {
                    self.positions[i as usize]
                }
            });
            let normal = |[a, b, c]: [Vec3; 3]| (b - a).cross(c - a);
            let (was, is) = (normal(before), normal(after));
            if is.length_squared() <= 1e-24 || was.dot(is) <= 0.0 {
                return true;
            }
        }
        false
    }

    /// The cost of collapsing the edge and which end survives, or `None` if it may not be
    /// collapsed at all.
    fn score(&self, a: u32, b: u32) -> Option<(f64, u32)> {
        if self.locked[a as usize] && self.locked[b as usize] {
            return None;
        }
        if !self.link_condition(a, b) {
            return None;
        }
        let mut quadric = self.quadrics[a as usize];
        quadric.add(&self.quadrics[b as usize]);
        // The survivor is one of the two vertices, never a point between them: that is what
        // lets the weights and the shapes come through untouched.
        let mut best: Option<(f64, u32)> = None;
        for (survivor, removed) in [(a, b), (b, a)] {
            if self.locked[removed as usize] || self.folds(removed, survivor) {
                continue;
            }
            let cost = quadric.error(self.positions[survivor as usize]);
            if best.is_none_or(|(lowest, _)| cost < lowest) {
                best = Some((cost, survivor));
            }
        }
        best
    }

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

        let mut candidates: Vec<(f64, [u32; 2], u32)> = Vec::new();
        for edge in edges {
            if let Some((cost, survivor)) = self.score(edge[0], edge[1]) {
                candidates.push((cost, edge, survivor));
            }
        }
        // `(cost, a, b)` is a total order, so the order the collapses are tried in depends on
        // nothing but the mesh.
        candidates.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));

        let mut touched = vec![false; self.positions.len()];
        let mut collapsed = false;
        for (_, [a, b], survivor) in candidates {
            if self.live <= target {
                break;
            }
            if touched[a as usize] || touched[b as usize] {
                continue;
            }
            for vertex in [a, b] {
                for (_, corners) in self.triangles_of(vertex) {
                    for corner in corners {
                        touched[corner as usize] = true;
                    }
                }
            }
            let removed = if survivor == a { b } else { a };
            self.collapse(removed, survivor);
            collapsed = true;
        }
        collapsed
    }

    fn collapse(&mut self, from: u32, to: u32) {
        let affected: Vec<(u32, [u32; 3])> = self.triangles_of(from).collect();
        for (index, corners) in affected {
            let moved = corners.map(|c| if c == from { to } else { c });
            if moved[0] == moved[1] || moved[1] == moved[2] || moved[0] == moved[2] {
                self.triangles[index as usize] = None;
                self.live -= 1;
            } else {
                self.triangles[index as usize] = Some(moved);
                self.incident[to as usize].push(index);
            }
        }
        let quadric = self.quadrics[from as usize];
        self.quadrics[to as usize].add(&quadric);
        self.merged[from as usize] = to;
        self.locked[to as usize] |= self.locked[from as usize];
    }

    fn resolve(&self, vertex: u32) -> u32 {
        let mut at = vertex;
        for _ in 0..self.merged.len() {
            let next = self.merged[at as usize];
            if next == at {
                break;
            }
            at = next;
        }
        at
    }

    /// The simplified mesh, with every attribute of every surviving vertex carried over from
    /// the original by index.
    fn finish(&self, mesh: &MeshData) -> MeshData {
        let mut kept: Vec<u32> = self
            .triangles
            .iter()
            .flatten()
            .flatten()
            .map(|&corner| self.representative[self.resolve(corner) as usize])
            .collect();
        kept.sort_unstable();
        kept.dedup();
        let mut index_of: BTreeMap<u32, u32> = BTreeMap::new();
        for (new, &original) in kept.iter().enumerate() {
            index_of.insert(original, new as u32);
        }

        let pick = |source: &[[f32; 3]]| -> Vec<[f32; 3]> {
            kept.iter().map(|&i| source[i as usize]).collect()
        };
        let pick2 = |source: &[[f32; 2]]| -> Vec<[f32; 2]> {
            kept.iter().map(|&i| source[i as usize]).collect()
        };
        let mut out = MeshData {
            positions: pick(&mesh.positions),
            normals: if mesh.normals.len() == mesh.positions.len() {
                pick(&mesh.normals)
            } else {
                Vec::new()
            },
            uvs: if mesh.uvs.len() == mesh.positions.len() {
                pick2(&mesh.uvs)
            } else {
                Vec::new()
            },
            uvs1: if mesh.uvs1.len() == mesh.positions.len() {
                pick2(&mesh.uvs1)
            } else {
                Vec::new()
            },
            ..Default::default()
        };
        if mesh.joints.len() == mesh.positions.len() {
            out.joints = kept.iter().map(|&i| mesh.joints[i as usize]).collect();
            out.weights = kept.iter().map(|&i| mesh.weights[i as usize]).collect();
        }
        if mesh.has_eight_influences() {
            out.joints1 = kept.iter().map(|&i| mesh.joints1[i as usize]).collect();
            out.weights1 = kept.iter().map(|&i| mesh.weights1[i as usize]).collect();
        }
        if mesh.has_twelve_influences() {
            out.joints2 = kept.iter().map(|&i| mesh.joints2[i as usize]).collect();
            out.weights2 = kept.iter().map(|&i| mesh.weights2[i as usize]).collect();
        }
        if mesh.colors.len() == mesh.positions.len() {
            out.colors = kept.iter().map(|&i| mesh.colors[i as usize]).collect();
        }
        // A level of detail of a cape is still a cape: without the paint the solver would
        // have nothing to let go of and the lower level would hang stiff.
        if mesh.cloth.len() == mesh.positions.len() {
            out.cloth = kept.iter().map(|&i| mesh.cloth[i as usize]).collect();
        }
        for triangle in self.triangles.iter().flatten() {
            let moved = triangle
                .map(|corner| index_of[&self.representative[self.resolve(corner) as usize]]);
            if moved[0] == moved[1] || moved[1] == moved[2] || moved[0] == moved[2] {
                continue;
            }
            out.indices.extend_from_slice(&moved);
        }
        out.morph_targets = mesh
            .morph_targets
            .iter()
            .map(|target| remap(target, &index_of))
            .collect();
        crate::surface::smooth_normals(&mut out);
        crate::surface::finish(&mut out);
        out
    }
}

/// A morph target over the vertices that survived. Because a survivor is an original vertex,
/// its delta is the delta it always had.
fn remap(target: &MorphTarget, index_of: &BTreeMap<u32, u32>) -> MorphTarget {
    let mut moved = MorphTarget {
        name: target.name.clone(),
        ..Default::default()
    };
    for (slot, &vertex) in target.indices.iter().enumerate() {
        let Some(&new) = index_of.get(&vertex) else {
            continue;
        };
        moved.indices.push(new);
        moved.positions.push(target.positions[slot]);
        if let Some(normal) = target.normals.get(slot) {
            moved.normals.push(*normal);
        }
        if let Some(tangent) = target.tangents.get(slot) {
            moved.tangents.push(*tangent);
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::{BaseOptions, HumanBase};
    use crate::figure::Detail;

    fn base() -> HumanBase {
        HumanBase::generate(&BaseOptions {
            name: "test".into(),
            detail: Detail::coarse(),
        })
    }

    #[test]
    fn a_level_is_smaller_and_still_carries_every_attribute() {
        let base = base();
        let body = &base.model.primitives[base.body_primitive()].mesh;
        let target = body.indices.len() / 3 / 2;
        let level = simplify(body, target);
        assert!(
            level.indices.len() / 3 <= body.indices.len() / 3,
            "a level is no bigger than the mesh"
        );
        assert!(level.indices.len() / 3 < body.indices.len() * 4 / 3 / 3);
        assert!(level.positions.len() < body.positions.len());
        assert!(level.is_skinned());
        assert_eq!(level.weights.len(), level.positions.len());
        assert_eq!(level.uvs.len(), level.positions.len());
        assert_eq!(level.morph_targets.len(), body.morph_targets.len());
        for weights in &level.weights {
            let sum: f32 = weights.iter().sum::<f32>();
            assert!((sum - 1.0).abs() < 1e-3, "{sum}");
        }
        for index in &level.indices {
            assert!((*index as usize) < level.positions.len());
        }
    }

    #[test]
    fn a_surviving_vertex_is_one_of_the_originals_with_its_own_weights_and_deltas() {
        let base = base();
        let head = base.primitive("Head").unwrap().mesh.clone();
        let level = simplify(&head, head.indices.len() / 3 / 3);
        for (vertex, position) in level.positions.iter().enumerate() {
            let original = head
                .positions
                .iter()
                .position(|p| p == position)
                .unwrap_or_else(|| panic!("vertex {vertex} is not one of the originals"));
            assert_eq!(level.weights[vertex], head.weights[original]);
            assert_eq!(level.uvs[vertex], head.uvs[original]);
        }
        // Every shape that had something to say still says it, on fewer vertices.
        for (before, after) in head.morph_targets.iter().zip(&level.morph_targets) {
            assert_eq!(before.name, after.name);
            assert!(after.indices.len() <= before.indices.len());
            assert!(after.indices.windows(2).all(|p| p[0] < p[1]));
        }
        assert!(
            level
                .morph_targets
                .iter()
                .any(|target| !target.indices.is_empty()),
            "the shapes survived"
        );
    }

    #[test]
    fn simplifying_twice_gives_the_same_mesh() {
        let base = base();
        let mesh = &base.primitive("Body").unwrap().mesh;
        let target = mesh.indices.len() / 3 / 4;
        assert_eq!(simplify(mesh, target), simplify(mesh, target));
    }
}

//! Proxy binding: tying a point to the base body's surface so that it follows a morph.
//!
//! An outfit is modelled around the base body, a groom is rooted on the base body's scalp, and
//! an imported mesh has no skeleton of its own. All three want the same thing: for each point,
//! the few vertices of the body nearest to it and how much each one speaks for it. Once a
//! point has that, moving the body moves the point by the same weighted displacement, and the
//! body's skin weights can be copied onto it the same way.
//!
//! The search is a plain nearest-vertex search rather than a nearest-point-on-triangle one.
//! Three nearest vertices weighted by inverse distance follow a surface closely enough for
//! cloth that sits a few millimetres off it, and it has no ties to break that the vertex index
//! cannot settle, which is what makes it repeat exactly.

use ackee_asset::MeshData;
use glam::Vec3;

/// The most influences a proxy-fitted vertex carries after its proxies' skin weights are
/// merged. glTF carries eight in two sets, and the renderer skins eight.
pub const MAX_INFLUENCES: usize = 8;

/// Which vertices of the base body a point follows, and how much each one counts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProxyBinding {
    /// Three vertices of the body per bound point.
    pub vertices: Vec<[u32; 3]>,
    /// Their weights, summing to one.
    pub weights: Vec<[f32; 3]>,
}

impl ProxyBinding {
    pub fn len(&self) -> usize {
        self.vertices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty()
    }

    /// The vertices of the body that any bound point leans on at all, sorted and deduplicated.
    pub fn touched(&self) -> Vec<u32> {
        let mut touched: Vec<u32> = self
            .vertices
            .iter()
            .zip(&self.weights)
            .flat_map(|(v, w)| {
                v.iter()
                    .zip(w)
                    .filter(|&(_, &weight)| weight > 0.0)
                    .map(|(&vertex, _)| vertex)
            })
            .collect();
        touched.sort_unstable();
        touched.dedup();
        touched
    }
}

/// Binds every point to the three nearest vertices of `body`.
pub fn bind(points: &[Vec3], body: &[[f32; 3]]) -> ProxyBinding {
    let mut binding = ProxyBinding::default();
    for point in points {
        // The three nearest, ties broken on the index so the search is a function of its
        // input and nothing else.
        let mut best: [(f32, u32); 3] = [(f32::MAX, 0); 3];
        for (index, candidate) in body.iter().enumerate() {
            let distance = point.distance_squared(Vec3::from(*candidate));
            let entry = (distance, index as u32);
            if entry < best[0] {
                best = [entry, best[0], best[1]];
            } else if entry < best[1] {
                best = [best[0], entry, best[1]];
            } else if entry < best[2] {
                best[2] = entry;
            }
        }
        let mut weights = [0.0f32; 3];
        for (slot, (distance, _)) in best.iter().enumerate() {
            weights[slot] = if *distance == f32::MAX {
                0.0
            } else {
                1.0 / (distance.sqrt() + 1e-4)
            };
        }
        let total: f32 = weights.iter().sum();
        if total > 0.0 {
            weights = weights.map(|w| w / total);
        }
        binding.vertices.push([best[0].1, best[1].1, best[2].1]);
        binding.weights.push(weights);
    }
    binding
}

/// How far each bound point moves when the body moves from `from` to `to`.
pub fn displacement(binding: &ProxyBinding, from: &[[f32; 3]], to: &[[f32; 3]]) -> Vec<Vec3> {
    binding
        .vertices
        .iter()
        .zip(&binding.weights)
        .map(|(vertices, weights)| {
            let mut delta = Vec3::ZERO;
            for (&vertex, &weight) in vertices.iter().zip(weights) {
                let index = vertex as usize;
                if let (Some(before), Some(after)) = (from.get(index), to.get(index)) {
                    delta += (Vec3::from(*after) - Vec3::from(*before)) * weight;
                }
            }
            delta
        })
        .collect()
}

/// Copies the body's skin weights onto the bound points, merging each point's three proxies
/// and keeping the eight heaviest influences.
pub fn copy_skin(binding: &ProxyBinding, body: &MeshData, into: &mut MeshData) {
    into.joints.clear();
    into.weights.clear();
    into.joints1.clear();
    into.weights1.clear();
    let mut eight = false;
    let mut rows: Vec<Vec<(u16, f32)>> = Vec::with_capacity(binding.len());
    for (vertices, weights) in binding.vertices.iter().zip(&binding.weights) {
        let mut merged: Vec<(u16, f32)> = Vec::new();
        for (&vertex, &share) in vertices.iter().zip(weights) {
            let index = vertex as usize;
            let influences = body
                .joints
                .get(index)
                .into_iter()
                .flatten()
                .zip(body.weights.get(index).into_iter().flatten())
                .chain(
                    body.joints1
                        .get(index)
                        .into_iter()
                        .flatten()
                        .zip(body.weights1.get(index).into_iter().flatten()),
                );
            for (&joint, &weight) in influences {
                if weight <= 0.0 {
                    continue;
                }
                match merged.iter_mut().find(|(j, _)| *j == joint) {
                    Some(entry) => entry.1 += weight * share,
                    None => merged.push((joint, weight * share)),
                }
            }
        }
        // Heaviest first, ties on the joint index.
        merged.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        merged.truncate(MAX_INFLUENCES);
        let total: f32 = merged.iter().map(|(_, w)| w).sum();
        if total > 0.0 {
            for entry in &mut merged {
                entry.1 /= total;
            }
        }
        eight |= merged.len() > 4;
        rows.push(merged);
    }
    for merged in rows {
        let mut joints = [0u16; MAX_INFLUENCES];
        let mut weights = [0.0f32; MAX_INFLUENCES];
        for (slot, (joint, weight)) in merged.into_iter().enumerate() {
            joints[slot] = joint;
            weights[slot] = weight;
        }
        into.joints
            .push([joints[0], joints[1], joints[2], joints[3]]);
        into.weights
            .push([weights[0], weights[1], weights[2], weights[3]]);
        if eight {
            into.joints1
                .push([joints[4], joints[5], joints[6], joints[7]]);
            into.weights1
                .push([weights[4], weights[5], weights[6], weights[7]]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square() -> Vec<[f32; 3]> {
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ]
    }

    #[test]
    fn a_point_follows_the_vertices_it_was_bound_to() {
        let body = square();
        let binding = bind(&[Vec3::new(0.05, 0.05, 0.1)], &body);
        assert_eq!(binding.len(), 1);
        // The corner it sits on top of carries most of it.
        assert!(binding.weights[0][0] > binding.weights[0][1]);
        assert!((binding.weights[0].iter().sum::<f32>() - 1.0).abs() < 1e-6);

        let moved: Vec<[f32; 3]> = body.iter().map(|p| [p[0], p[1], p[2] + 2.0]).collect();
        let delta = displacement(&binding, &body, &moved);
        assert!((delta[0] - Vec3::new(0.0, 0.0, 2.0)).length() < 1e-6);
    }

    #[test]
    fn the_binding_repeats_and_names_what_it_leans_on() {
        let body = square();
        let points = vec![Vec3::new(0.9, 0.9, 0.0), Vec3::new(0.1, 0.9, 0.0)];
        let first = bind(&points, &body);
        assert_eq!(first, bind(&points, &body));
        let touched = first.touched();
        assert!(touched.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(touched.contains(&3));
    }
}

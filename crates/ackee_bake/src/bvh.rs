//! A bounding volume hierarchy over triangles, built with binned SAH, for closest-hit and
//! any-hit ray queries.
//!
//! The split itself is [`ackee_core::spatial::sah_split`], shared with the meshlet builder;
//! what is here is the traversal and the decision of when a leaf beats a split.

use ackee_core::spatial::{Bounds, sah_split};
use glam::Vec3;

/// A triangle with a material index. Front faces wind counter-clockwise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Triangle {
    pub a: Vec3,
    pub b: Vec3,
    pub c: Vec3,
    pub material: u32,
}

impl Triangle {
    /// The unit normal of the front face.
    pub fn normal(&self) -> Vec3 {
        (self.b - self.a).cross(self.c - self.a).normalize_or_zero()
    }

    /// Möller-Trumbore: the distance along the ray, if it hits within `(MIN_DISTANCE, max)`.
    pub fn intersect(&self, origin: Vec3, direction: Vec3, max_distance: f32) -> Option<f32> {
        let e1 = self.b - self.a;
        let e2 = self.c - self.a;
        let p = direction.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            return None;
        }
        let inverse = 1.0 / det;
        let s = origin - self.a;
        let u = s.dot(p) * inverse;
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = s.cross(e1);
        let v = direction.dot(q) * inverse;
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let t = e2.dot(q) * inverse;
        (t > MIN_DISTANCE && t < max_distance).then_some(t)
    }
}

/// Hits closer than this are ignored (self-intersection).
pub const MIN_DISTANCE: f32 = 1e-4;

/// The closest hit of a ray.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub distance: f32,
    /// Index into [`Bvh::triangles`].
    pub triangle: usize,
}

/// A box with the ray slab test the traversal needs on top of [`Bounds`].
#[derive(Debug, Clone, Copy)]
struct Aabb(Bounds);

impl Aabb {
    const EMPTY: Self = Self(Bounds::EMPTY);

    fn grow(&mut self, point: Vec3) {
        self.0.grow(point);
    }

    fn grow_triangle(&mut self, t: &Triangle) {
        self.grow(t.a);
        self.grow(t.b);
        self.grow(t.c);
    }

    fn area(&self) -> f32 {
        self.0.area()
    }

    /// The entry distance of a ray (given its inverse direction), if it crosses the box before
    /// `max_distance`.
    fn entry(&self, origin: Vec3, inverse: Vec3, max_distance: f32) -> Option<f32> {
        let t1 = (self.0.min - origin) * inverse;
        let t2 = (self.0.max - origin) * inverse;
        let near = t1.min(t2).max_element().max(0.0);
        let far = t1.max(t2).min_element().min(max_distance);
        (near <= far).then_some(near)
    }
}

#[derive(Debug, Clone, Copy)]
struct Node {
    bounds: Aabb,
    /// Leaves: the first triangle. Interior nodes: the second child (the first follows the
    /// node).
    start: u32,
    /// Triangles in a leaf; 0 for interior nodes.
    count: u32,
}

/// Triangles in a hierarchy of boxes.
#[derive(Debug, Clone)]
pub struct Bvh {
    triangles: Vec<Triangle>,
    nodes: Vec<Node>,
}

const LEAF_SIZE: usize = 4;

impl Bvh {
    /// Builds the hierarchy. Triangles are reordered.
    pub fn new(mut triangles: Vec<Triangle>) -> Self {
        let mut nodes = Vec::with_capacity(triangles.len().max(1) * 2);
        if !triangles.is_empty() {
            let count = triangles.len();
            build(&mut triangles, 0, count, 0, &mut nodes);
        }
        Self { triangles, nodes }
    }

    pub fn triangles(&self) -> &[Triangle] {
        &self.triangles
    }

    /// The nodes as the GPU bake uploads them, eight words each: the box's minimum and the
    /// node's `start`, then its maximum and `count` (floats as their bits).
    pub(crate) fn gpu_nodes(&self) -> Vec<u32> {
        self.nodes
            .iter()
            .flat_map(|node| {
                let (min, max) = (node.bounds.0.min, node.bounds.0.max);
                [
                    min.x.to_bits(),
                    min.y.to_bits(),
                    min.z.to_bits(),
                    node.start,
                    max.x.to_bits(),
                    max.y.to_bits(),
                    max.z.to_bits(),
                    node.count,
                ]
            })
            .collect()
    }

    /// The closest triangle a ray hits before `max_distance`.
    pub fn intersect(&self, origin: Vec3, direction: Vec3, max_distance: f32) -> Option<Hit> {
        let mut closest: Option<Hit> = None;
        self.traverse(origin, direction, max_distance, |start, count, limit| {
            for (offset, triangle) in self.triangles[start..start + count].iter().enumerate() {
                let i = start + offset;
                if let Some(t) = triangle.intersect(origin, direction, *limit) {
                    *limit = t;
                    closest = Some(Hit {
                        distance: t,
                        triangle: i,
                    });
                }
            }
            false
        });
        closest
    }

    /// The closest triangle a ray hits before `max_distance` that `accept` takes (given the
    /// triangle's index into [`Self::triangles`] and the distance): a cut-out texel's
    /// triangle is passed over and the ray goes on behind it.
    pub fn intersect_where(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        mut accept: impl FnMut(usize, f32) -> bool,
    ) -> Option<Hit> {
        let mut closest: Option<Hit> = None;
        self.traverse(origin, direction, max_distance, |start, count, limit| {
            for (offset, triangle) in self.triangles[start..start + count].iter().enumerate() {
                let i = start + offset;
                if let Some(t) = triangle.intersect(origin, direction, *limit)
                    && accept(i, t)
                {
                    *limit = t;
                    closest = Some(Hit {
                        distance: t,
                        triangle: i,
                    });
                }
            }
            false
        });
        closest
    }

    /// Whether any triangle blocks the ray before `max_distance`.
    pub fn occluded(&self, origin: Vec3, direction: Vec3, max_distance: f32) -> bool {
        let mut blocked = false;
        self.traverse(origin, direction, max_distance, |start, count, _| {
            blocked = self.triangles[start..start + count]
                .iter()
                .any(|t| t.intersect(origin, direction, max_distance).is_some());
            blocked
        });
        blocked
    }

    /// Visits the leaves a ray crosses, nearer children first. `leaf(start, count, limit)` may
    /// shorten the limit and returns true to stop.
    fn traverse(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        mut leaf: impl FnMut(usize, usize, &mut f32) -> bool,
    ) {
        if self.nodes.is_empty() {
            return;
        }
        // Nudge zero components so the slab test never computes 0 * infinity.
        let tiny = Vec3::splat(1e-20).copysign(direction);
        let inverse = Vec3::select(direction.abs().cmplt(tiny.abs()), tiny, direction).recip();
        let mut limit = max_distance;
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let node = &self.nodes[stack[top] as usize];
            if node.bounds.entry(origin, inverse, limit).is_none() {
                continue;
            }
            if node.count > 0 {
                if leaf(node.start as usize, node.count as usize, &mut limit) {
                    return;
                }
                continue;
            }
            let first = stack[top] + 1;
            let second = node.start;
            let near_first = |index: u32| {
                self.nodes[index as usize]
                    .bounds
                    .entry(origin, inverse, limit)
            };
            // Push the farther child first, so the nearer one is visited first.
            let (a, b) = match (near_first(first), near_first(second)) {
                (Some(ta), Some(tb)) if tb < ta => (second, first),
                _ => (first, second),
            };
            stack[top] = b;
            stack[top + 1] = a;
            top += 2;
        }
    }
}

/// Deeper nodes become leaves, so traversal stacks stay within [`MAX_DEPTH`] + 1 entries.
const MAX_DEPTH: usize = 48;

fn build(
    triangles: &mut [Triangle],
    start: usize,
    end: usize,
    depth: usize,
    nodes: &mut Vec<Node>,
) -> usize {
    let index = nodes.len();
    let mut bounds = Aabb::EMPTY;
    for t in &triangles[start..end] {
        bounds.grow_triangle(t);
    }
    nodes.push(Node {
        bounds,
        start: start as u32,
        count: (end - start) as u32,
    });
    let count = end - start;
    if count <= LEAF_SIZE || depth >= MAX_DEPTH {
        return index;
    }

    // Binned surface area heuristic, shared with the meshlet builder. A leaf that costs less
    // than the best split is kept as a leaf.
    let Some(split) = sah_split(&mut triangles[start..end], triangle_bounds) else {
        return index;
    };
    if split.cost >= bounds.area() * count as f32 {
        return index;
    }
    let middle = start + split.middle;

    nodes[index].count = 0;
    build(triangles, start, middle, depth + 1, nodes);
    let second = build(triangles, middle, end, depth + 1, nodes);
    nodes[index].start = second as u32;
    index
}

fn triangle_bounds(t: &Triangle) -> Bounds {
    Bounds::from_points([t.a, t.b, t.c])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_triangles(count: usize) -> Vec<Triangle> {
        let mut state = 12345u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
        };
        (0..count)
            .map(|i| {
                let center = Vec3::new(next(), next(), next()) * 10.0;
                Triangle {
                    a: center + Vec3::new(next(), next(), next()),
                    b: center + Vec3::new(next(), next(), next()),
                    c: center + Vec3::new(next(), next(), next()),
                    material: i as u32,
                }
            })
            .collect()
    }

    #[test]
    fn queries_match_brute_force() {
        let triangles = random_triangles(500);
        let bvh = Bvh::new(triangles.clone());
        let rays = random_triangles(400);
        for ray in &rays {
            let origin = ray.a * 1.5;
            let direction = (ray.b - ray.a).normalize_or(Vec3::X);
            let brute = triangles
                .iter()
                .filter_map(|t| {
                    t.intersect(origin, direction, 100.0)
                        .map(|d| (d, t.material))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let hit = bvh
                .intersect(origin, direction, 100.0)
                .map(|h| (h.distance, bvh.triangles()[h.triangle].material));
            assert_eq!(hit, brute);
            assert_eq!(bvh.occluded(origin, direction, 100.0), brute.is_some());
            if let Some((distance, _)) = brute {
                assert!(!bvh.occluded(origin, direction, distance * 0.999));
            }
        }
    }

    #[test]
    fn empty_and_single_triangle_hierarchies() {
        let empty = Bvh::new(Vec::new());
        assert!(empty.intersect(Vec3::ZERO, Vec3::X, 10.0).is_none());
        let one = Bvh::new(vec![Triangle {
            a: Vec3::new(1.0, -1.0, -1.0),
            b: Vec3::new(1.0, 1.0, -1.0),
            c: Vec3::new(1.0, 0.0, 1.0),
            material: 7,
        }]);
        let hit = one.intersect(Vec3::ZERO, Vec3::X, 10.0).unwrap();
        assert!((hit.distance - 1.0).abs() < 1e-6);
        assert!(one.intersect(Vec3::ZERO, Vec3::NEG_X, 10.0).is_none());
    }
}

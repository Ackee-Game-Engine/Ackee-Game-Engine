//! A bounding volume hierarchy over triangles, built with binned SAH, for closest-hit and
//! any-hit ray queries.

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

    fn centroid(&self) -> Vec3 {
        (self.a + self.b + self.c) / 3.0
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

#[derive(Debug, Clone, Copy)]
struct Aabb {
    min: Vec3,
    max: Vec3,
}

impl Aabb {
    const EMPTY: Self = Self {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };

    fn grow(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    fn grow_triangle(&mut self, t: &Triangle) {
        self.grow(t.a);
        self.grow(t.b);
        self.grow(t.c);
    }

    fn merge(&mut self, other: &Aabb) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }

    fn area(&self) -> f32 {
        let d = (self.max - self.min).max(Vec3::ZERO);
        2.0 * (d.x * d.y + d.y * d.z + d.z * d.x)
    }

    /// The entry distance of a ray (given its inverse direction), if it crosses the box before
    /// `max_distance`.
    fn entry(&self, origin: Vec3, inverse: Vec3, max_distance: f32) -> Option<f32> {
        let t1 = (self.min - origin) * inverse;
        let t2 = (self.max - origin) * inverse;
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
const BINS: usize = 12;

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

    /// The closest triangle a ray hits before `max_distance`.
    pub fn intersect(&self, origin: Vec3, direction: Vec3, max_distance: f32) -> Option<Hit> {
        let mut closest: Option<Hit> = None;
        self.traverse(origin, direction, max_distance, |start, count, limit| {
            for i in start..start + count {
                if let Some(t) = self.triangles[i].intersect(origin, direction, *limit) {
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
    let slice = &triangles[start..end];
    let mut bounds = Aabb::EMPTY;
    let mut centroids = Aabb::EMPTY;
    for t in slice {
        bounds.grow_triangle(t);
        centroids.grow(t.centroid());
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

    // Binned surface area heuristic over the widest centroid axis.
    let extent = centroids.max - centroids.min;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    if extent[axis] <= 1e-9 {
        return index;
    }
    let bin_of = |t: &Triangle| {
        let f = (t.centroid()[axis] - centroids.min[axis]) / extent[axis];
        ((f * BINS as f32) as usize).min(BINS - 1)
    };
    let mut bins = [(Aabb::EMPTY, 0usize); BINS];
    for t in slice {
        let bin = &mut bins[bin_of(t)];
        bin.0.grow_triangle(t);
        bin.1 += 1;
    }
    let mut best = (f32::INFINITY, 0);
    for split in 1..BINS {
        let (mut left, mut right) = (Aabb::EMPTY, Aabb::EMPTY);
        let (mut left_count, mut right_count) = (0, 0);
        for (box_, n) in &bins[..split] {
            if *n > 0 {
                left.merge(box_);
                left_count += n;
            }
        }
        for (box_, n) in &bins[split..] {
            if *n > 0 {
                right.merge(box_);
                right_count += n;
            }
        }
        if left_count == 0 || right_count == 0 {
            continue;
        }
        let cost = left.area() * left_count as f32 + right.area() * right_count as f32;
        if cost < best.0 {
            best = (cost, split);
        }
    }
    if best.1 == 0 || best.0 >= bounds.area() * count as f32 {
        return index;
    }

    // Partition: triangles in bins below the split first, in a stable order.
    let slice = &mut triangles[start..end];
    let mut left: Vec<Triangle> = Vec::with_capacity(count);
    let mut right: Vec<Triangle> = Vec::with_capacity(count);
    for t in slice.iter() {
        if bin_of(t) < best.1 {
            left.push(*t);
        } else {
            right.push(*t);
        }
    }
    let middle = start + left.len();
    slice[..left.len()].copy_from_slice(&left);
    slice[left.len()..].copy_from_slice(&right);

    nodes[index].count = 0;
    build(triangles, start, middle, depth + 1, nodes);
    let second = build(triangles, middle, end, depth + 1, nodes);
    nodes[index].start = second as u32;
    index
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

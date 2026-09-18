//! Bounds and the binned surface-area-heuristic split two builders share.
//!
//! [`ackee_bake`](../../ackee_bake/index.html) builds a bounding volume hierarchy over a
//! scene's triangles and [`ackee_asset::meshlets`](../../ackee_asset/meshlets/index.html)
//! splits a mesh into meshlets. Both do the same thing at each step: take a slice of items,
//! decide where to cut it in two so the halves are small and far apart, and reorder the slice
//! so the cut is a single index. Only what they do with the answer differs — the hierarchy
//! stops when a leaf is cheaper than a split, the meshlet builder keeps going until a group
//! fits the vertex and triangle limits — so the split itself lives here.
//!
//! [`sah_split`] is deterministic: the same items in the same order always give the same
//! split, on any thread count, which is what makes a cooked mesh byte-identical across runs.

use glam::Vec3;

/// An axis-aligned box. Empty until something is grown into it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Default for Bounds {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Bounds {
    /// A box nothing is inside: growing a point into it gives that point.
    pub const EMPTY: Self = Self {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };

    /// The box around some points, [`Bounds::EMPTY`] when there are none.
    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Self {
        points.into_iter().fold(Self::EMPTY, |mut bounds, point| {
            bounds.grow(point);
            bounds
        })
    }

    /// Whether nothing has been grown into it.
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }

    pub fn grow(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    pub fn merge(&mut self, other: &Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }

    /// The box's size, zero on every axis when it is empty.
    pub fn extent(&self) -> Vec3 {
        (self.max - self.min).max(Vec3::ZERO)
    }

    /// The middle of the box; the origin when it is empty.
    pub fn center(&self) -> Vec3 {
        if self.is_empty() {
            Vec3::ZERO
        } else {
            (self.min + self.max) * 0.5
        }
    }

    /// The surface area, which is what the heuristic weighs a split's halves by.
    pub fn area(&self) -> f32 {
        let d = self.extent();
        2.0 * (d.x * d.y + d.y * d.z + d.z * d.x)
    }

    /// The axis the box is widest along: 0 for x, 1 for y, 2 for z.
    pub fn widest_axis(&self) -> usize {
        let d = self.extent();
        if d.x >= d.y && d.x >= d.z {
            0
        } else if d.y >= d.z {
            1
        } else {
            2
        }
    }

    /// A sphere that contains the box: its center and the distance to a corner.
    pub fn bounding_sphere(&self) -> (Vec3, f32) {
        if self.is_empty() {
            return (Vec3::ZERO, 0.0);
        }
        (self.center(), self.extent().length() * 0.5)
    }
}

/// Bins the heuristic tries a split at. Twelve is the usual number: enough that the split is
/// close to the best one a full sweep would find, few enough to stay a single pass.
pub const SPLIT_BINS: usize = 12;

/// Where a slice was cut in two, and what it cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Split {
    /// Items before this index went left, the rest right. Always in `1..items.len()`.
    pub middle: usize,
    /// `left.area() * left.len() + right.area() * right.len()`: the surface area heuristic,
    /// without the constants that don't change which split wins. Compare it with
    /// `bounds.area() * items.len()` to decide whether splitting is worth it at all.
    pub cost: f32,
}

/// Splits `items` in two along the widest axis of their centroids, reordering them so the
/// split is the one index [`Split::middle`] names.
///
/// Returns `None` when no split separates the items: fewer than two of them, or every centroid
/// at the same place on the widest axis, which is what a fan of degenerate triangles looks
/// like. A caller that must split anyway (the meshlet builder, which has a hard limit to get
/// under) falls back to cutting the slice in half.
///
/// The partition is stable within each side, so items that were next to each other stay next
/// to each other, and the result depends on nothing but the items and their order.
pub fn sah_split<T: Copy>(items: &mut [T], bounds_of: impl Fn(&T) -> Bounds) -> Option<Split> {
    if items.len() < 2 {
        return None;
    }
    let mut centroids = Bounds::EMPTY;
    let boxes: Vec<Bounds> = items.iter().map(&bounds_of).collect();
    for b in &boxes {
        centroids.grow(b.center());
    }
    let extent = centroids.extent();
    let axis = centroids.widest_axis();
    if extent[axis] <= 1e-9 {
        return None;
    }
    let bin_of = |b: &Bounds| {
        let f = (b.center()[axis] - centroids.min[axis]) / extent[axis];
        ((f * SPLIT_BINS as f32) as usize).min(SPLIT_BINS - 1)
    };
    let mut bins = [(Bounds::EMPTY, 0usize); SPLIT_BINS];
    for b in &boxes {
        let bin = &mut bins[bin_of(b)];
        bin.0.merge(b);
        bin.1 += 1;
    }
    // Sweep from both ends so each candidate split is one merge rather than a full scan.
    let mut suffix = [(Bounds::EMPTY, 0usize); SPLIT_BINS];
    let mut running = (Bounds::EMPTY, 0usize);
    for bin in (1..SPLIT_BINS).rev() {
        running.0.merge(&bins[bin].0);
        running.1 += bins[bin].1;
        suffix[bin] = running;
    }
    let mut best: Option<(f32, usize)> = None;
    let mut prefix = (Bounds::EMPTY, 0usize);
    for split in 1..SPLIT_BINS {
        prefix.0.merge(&bins[split - 1].0);
        prefix.1 += bins[split - 1].1;
        let (right, right_count) = suffix[split];
        if prefix.1 == 0 || right_count == 0 {
            continue;
        }
        let cost = prefix.0.area() * prefix.1 as f32 + right.area() * right_count as f32;
        if best.is_none_or(|(lowest, _)| cost < lowest) {
            best = Some((cost, split));
        }
    }
    let (cost, bin) = best?;

    // Partition in place, keeping each side in the order it was in.
    let mut left: Vec<T> = Vec::with_capacity(items.len());
    let mut right: Vec<T> = Vec::with_capacity(items.len());
    for (item, b) in items.iter().zip(&boxes) {
        if bin_of(b) < bin {
            left.push(*item);
        } else {
            right.push(*item);
        }
    }
    let middle = left.len();
    items[..middle].copy_from_slice(&left);
    items[middle..].copy_from_slice(&right);
    Some(Split { middle, cost })
}

/// Cuts `items` into groups that each satisfy `fits`, then merges neighbouring groups back
/// together while the result still fits.
///
/// This is what a cluster builder does with [`sah_split`]: recurse until a group is small
/// enough, which is how both the meshlet builder
/// ([`ackee_asset::meshlets`](../../ackee_asset/meshlets/index.html)) and the virtual geometry
/// DAG ([`ackee_geometry::dag`](../../ackee_geometry/dag/index.html)) cut a triangle list into
/// clusters. Splitting alone leaves most groups about half full — halving a group of 130 gives
/// two of 65 — so the merge pass is what brings the count down to near the floor the limits
/// allow. The groups arrive in the order the split produced them, which is spatial, so
/// neighbours in the list are neighbours in space.
///
/// `fits` must be true of any single item, or a group that cannot be cut further would be
/// dropped. Deterministic, like [`sah_split`]: same items, same order, same groups.
pub fn partition<T: Copy>(
    items: &mut [T],
    bounds_of: impl Fn(&T) -> Bounds,
    fits: impl Fn(&[T]) -> bool,
) -> Vec<Vec<T>> {
    let mut groups = Vec::new();
    split_until(items, &bounds_of, &fits, &mut groups);
    let mut packed: Vec<Vec<T>> = Vec::with_capacity(groups.len());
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

/// Cuts `items` until each group fits, appending the groups in order.
///
/// A group that cannot be cut by the heuristic — every centroid at the same place, which is
/// what a fan of degenerate triangles looks like — is cut in half by index instead, so the
/// recursion always ends.
fn split_until<T: Copy>(
    items: &mut [T],
    bounds_of: &impl Fn(&T) -> Bounds,
    fits: &impl Fn(&[T]) -> bool,
    out: &mut Vec<Vec<T>>,
) {
    if items.is_empty() {
        return;
    }
    if fits(items) {
        out.push(items.to_vec());
        return;
    }
    let middle = sah_split(items, bounds_of)
        .map(|split| split.middle)
        .unwrap_or(items.len() / 2)
        .clamp(1, items.len() - 1);
    let (left, right) = items.split_at_mut(middle);
    split_until(left, bounds_of, fits, out);
    split_until(right, bounds_of, fits, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(p: Vec3) -> Bounds {
        Bounds { min: p, max: p }
    }

    #[test]
    fn bounds_grow_merge_and_measure() {
        let empty = Bounds::EMPTY;
        assert!(empty.is_empty());
        assert_eq!(empty.extent(), Vec3::ZERO);
        assert_eq!(empty.center(), Vec3::ZERO);
        assert_eq!(empty.area(), 0.0);
        assert_eq!(empty.bounding_sphere(), (Vec3::ZERO, 0.0));

        let box_ = Bounds::from_points([Vec3::new(-1.0, 0.0, 2.0), Vec3::new(3.0, 1.0, -2.0)]);
        assert_eq!(box_.min, Vec3::new(-1.0, 0.0, -2.0));
        assert_eq!(box_.max, Vec3::new(3.0, 1.0, 2.0));
        assert_eq!(box_.extent(), Vec3::new(4.0, 1.0, 4.0));
        assert_eq!(box_.center(), Vec3::new(1.0, 0.5, 0.0));
        // 2 * (4 + 4 + 16)
        assert_eq!(box_.area(), 48.0);
        // x and z are equally wide; the first of them wins.
        assert_eq!(box_.widest_axis(), 0);
        assert_eq!(Bounds::from_points([]), Bounds::EMPTY);

        let (center, radius) = box_.bounding_sphere();
        assert_eq!(center, box_.center());
        for corner in [box_.min, box_.max] {
            assert!(corner.distance(center) <= radius + 1e-6);
        }

        let mut merged = box_;
        merged.merge(&point(Vec3::new(0.0, 9.0, 0.0)));
        assert_eq!(merged.max.y, 9.0);
    }

    #[test]
    fn a_split_separates_two_clusters_and_keeps_their_order() {
        // Two clumps far apart on x, interleaved in the input.
        let mut items: Vec<Vec3> = (0..8)
            .flat_map(|i| {
                let f = i as f32 * 0.01;
                [Vec3::new(f, f, f), Vec3::new(100.0 + f, f, f)]
            })
            .collect();
        let split = sah_split(&mut items, |p| point(*p)).expect("two clusters split");
        assert_eq!(split.middle, 8);
        assert!(items[..8].iter().all(|p| p.x < 1.0));
        assert!(items[8..].iter().all(|p| p.x > 99.0));
        // Within a side the input order survives.
        assert!(items[..8].windows(2).all(|w| w[0].x < w[1].x));
        assert!(items[8..].windows(2).all(|w| w[0].x < w[1].x));
        // Two tight clumps cost far less than one box over everything.
        let whole = Bounds::from_points(items.iter().copied());
        assert!(split.cost < whole.area() * items.len() as f32);
    }

    #[test]
    fn nothing_splits_when_there_is_nothing_to_separate() {
        assert!(sah_split(&mut [Vec3::ZERO], |p| point(*p)).is_none());
        assert!(sah_split::<Vec3>(&mut [], |p| point(*p)).is_none());
        // Every centroid in the same place: no axis to cut along.
        let mut same = vec![Vec3::new(2.0, 3.0, 4.0); 16];
        assert!(sah_split(&mut same, |p| point(*p)).is_none());
    }

    #[test]
    fn the_split_is_the_same_every_time() {
        let items: Vec<Vec3> = (0..97)
            .map(|i| {
                let f = i as f32;
                Vec3::new((f * 1.7).sin() * 10.0, (f * 0.3).cos() * 4.0, f * 0.11)
            })
            .collect();
        let run = || {
            let mut copy = items.clone();
            let split = sah_split(&mut copy, |p| point(*p)).expect("a split");
            (split, copy)
        };
        assert_eq!(run(), run());
    }
}

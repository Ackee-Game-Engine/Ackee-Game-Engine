//! The debug shapes graphs draw (Phase 36d): boxes, circles, spheres, capsules and arrows, made
//! of `debug_line` calls as the SDKs make them.
//!
//! This is the SDKs' arithmetic, step for step (`sdk/rust/ackee/src/debug.rs`, and
//! `ackee::Component::debug_box` and the rest in the C++ SDK): the same 24-point circle table,
//! the rotation written out by hand, the same perpendiculars. So a shape a graph draws is the
//! same lines, to the bit, as the one a Rust or C++ component draws with the same arguments;
//! no ABI call is needed for it.

/// A point or direction.
pub(crate) type V3 = [f32; 3];

/// Points on a unit circle, every 15 degrees: `(cos, sin)`.
const CIRCLE: [(f32, f32); 24] = [
    (1.0, 0.0),
    (0.9659258, 0.25881904),
    (0.8660254, 0.5),
    (0.70710677, 0.70710677),
    (0.5, 0.8660254),
    (0.25881904, 0.9659258),
    (0.0, 1.0),
    (-0.25881904, 0.9659258),
    (-0.5, 0.8660254),
    (-0.70710677, 0.70710677),
    (-0.8660254, 0.5),
    (-0.9659258, 0.25881904),
    (-1.0, 0.0),
    (-0.9659258, -0.25881904),
    (-0.8660254, -0.5),
    (-0.70710677, -0.70710677),
    (-0.5, -0.8660254),
    (-0.25881904, -0.9659258),
    (0.0, -1.0),
    (0.25881904, -0.9659258),
    (0.5, -0.8660254),
    (0.70710677, -0.70710677),
    (0.8660254, -0.5),
    (0.9659258, -0.25881904),
];

const X: V3 = [1.0, 0.0, 0.0];
const Y: V3 = [0.0, 1.0, 0.0];
const Z: V3 = [0.0, 0.0, 1.0];

/// `a + b * s`, one operation at a time.
fn add_scaled(a: V3, b: V3, s: f32) -> V3 {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `v` rotated by `q` (x, y, z, w), written out: `v + 2w(q × v) + 2 q × (q × v)`.
fn rotate(q: [f32; 4], v: V3) -> V3 {
    let axis = [q[0], q[1], q[2]];
    let t = cross(axis, v);
    let t = [t[0] * 2.0, t[1] * 2.0, t[2] * 2.0];
    let u = cross(axis, t);
    [
        v[0] + q[3] * t[0] + u[0],
        v[1] + q[3] * t[1] + u[1],
        v[2] + q[3] * t[2] + u[2],
    ]
}

/// `v` scaled to length 1, or `None` for a vector too short to have a direction.
fn normalized(v: V3) -> Option<V3> {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (length > 1e-6).then(|| [v[0] / length, v[1] / length, v[2] / length])
}

/// Two unit vectors at right angles to `dir` (a unit vector) and to each other.
fn perpendiculars(dir: V3) -> (V3, V3) {
    let helper = if dir[0].abs() < 0.9 { X } else { Y };
    let u = normalized(cross(dir, helper)).unwrap_or(Z);
    let v = cross(dir, u);
    (u, v)
}

/// A box's twelve edges, around `center`, `half_extents` from it along its own axes, turned by
/// `rotation`.
pub(crate) fn boxed(center: V3, half_extents: V3, rotation: [f32; 4]) -> Vec<(V3, V3)> {
    let corner = |i: usize| {
        let local = [
            if i & 1 == 0 {
                -half_extents[0]
            } else {
                half_extents[0]
            },
            if i & 2 == 0 {
                -half_extents[1]
            } else {
                half_extents[1]
            },
            if i & 4 == 0 {
                -half_extents[2]
            } else {
                half_extents[2]
            },
        ];
        let turned = rotate(rotation, local);
        [
            center[0] + turned[0],
            center[1] + turned[1],
            center[2] + turned[2],
        ]
    };
    let corners: [V3; 8] = std::array::from_fn(corner);
    let mut lines = Vec::with_capacity(12);
    // Corners that differ in one bit share an edge.
    for i in 0..8 {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                lines.push((corners[i], corners[i | bit]));
            }
        }
    }
    lines
}

/// A circle of 24 segments around `center` in the plane of the unit vectors `u` and `v`.
pub(crate) fn circle(center: V3, u: V3, v: V3, radius: f32) -> Vec<(V3, V3)> {
    let point = |k: usize| {
        let (c, s) = CIRCLE[k % CIRCLE.len()];
        add_scaled(add_scaled(center, u, c * radius), v, s * radius)
    };
    (0..CIRCLE.len())
        .map(|k| (point(k), point(k + 1)))
        .collect()
}

/// A sphere: three circles around `center`, one in each of the world's planes.
pub(crate) fn sphere(center: V3, radius: f32) -> Vec<(V3, V3)> {
    let mut lines = circle(center, X, Y, radius);
    lines.extend(circle(center, Y, Z, radius));
    lines.extend(circle(center, Z, X, radius));
    lines
}

/// A capsule from `a` to `b` (the centres of its two ends) of `radius`: a circle at each end,
/// four lines along its sides, and the half circles that round its ends.
pub(crate) fn capsule(a: V3, b: V3, radius: f32) -> Vec<(V3, V3)> {
    let axis = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let Some(dir) = normalized(axis) else {
        return sphere(a, radius);
    };
    let (u, v) = perpendiculars(dir);
    let mut lines = circle(a, u, v, radius);
    lines.extend(circle(b, u, v, radius));
    for side in [u, v] {
        for sign in [1.0f32, -1.0] {
            let offset = sign * radius;
            lines.push((add_scaled(a, side, offset), add_scaled(b, side, offset)));
        }
    }
    // The rounded ends: half circles away from the middle, in both planes.
    for (end, out) in [(b, 1.0f32), (a, -1.0f32)] {
        for side in [u, v] {
            let point = |k: usize| {
                let (c, s) = CIRCLE[k];
                add_scaled(add_scaled(end, side, c * radius), dir, out * s * radius)
            };
            for k in 0..12 {
                lines.push((point(k), point(k + 1)));
            }
        }
    }
    lines
}

/// An arrow from `from` to `to`: the line and a head of four strokes, a fifth of its length.
pub(crate) fn arrow(from: V3, to: V3) -> Vec<(V3, V3)> {
    let mut lines = vec![(from, to)];
    let shaft = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let Some(dir) = normalized(shaft) else {
        return lines;
    };
    let length = (shaft[0] * shaft[0] + shaft[1] * shaft[1] + shaft[2] * shaft[2]).sqrt();
    let head = length * 0.2;
    let (u, v) = perpendiculars(dir);
    let base = add_scaled(to, dir, -head);
    let spread = head * 0.5;
    for side in [u, v] {
        for sign in [1.0f32, -1.0] {
            let tip = add_scaled(base, side, sign * spread);
            lines.push((to, tip));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shapes_have_the_sdks_line_counts() {
        let q = [0.0, 0.38268343, 0.0, 0.9238795];
        assert_eq!(boxed([1.0, 0.5, -1.0], [0.5, 0.25, 1.5], q).len(), 12);
        assert_eq!(circle([0.0; 3], X, Y, 1.0).len(), 24);
        assert_eq!(sphere([0.0; 3], 1.0).len(), 72);
        assert_eq!(capsule([0.0; 3], [0.0, 2.0, 0.0], 0.5).len(), 48 + 4 + 48);
        assert_eq!(capsule([0.0; 3], [0.0; 3], 0.5).len(), 72, "a sphere");
        assert_eq!(arrow([0.0; 3], [1.0, 0.0, 0.0]).len(), 5);
        assert_eq!(
            arrow([0.0; 3], [0.0; 3]).len(),
            1,
            "no head without a length"
        );
    }

    #[test]
    fn a_turned_box_keeps_its_edges() {
        let q = [0.0, 0.38268343, 0.0, 0.9238795];
        for (a, b) in boxed([0.0; 3], [0.5, 0.25, 1.5], q) {
            let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            assert!(
                [1.0f32, 0.5, 3.0].iter().any(|l| (length - l).abs() < 1e-5),
                "{length}"
            );
        }
    }
}

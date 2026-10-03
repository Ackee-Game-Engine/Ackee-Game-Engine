//! Debug lines from gameplay (ABI 1.22): a line this frame only, and the boxes, spheres,
//! capsules and arrows built from it.
//!
//! The shapes are built here, in the SDK, out of [`Context::debug_line`] calls, with the same
//! arithmetic as the C++ SDK's (`ackee::Component::debug_box` and the rest): a circle is the
//! same 24 points from a table in both, and a rotation is written out by hand rather than left
//! to a maths library, so a shape drawn from Rust and from C++ is the same lines to the bit.
//!
//! Lines go to the renderer with the physics debug lines at the end of the frame. A packaged
//! game whose settings say `[debug] lines = false` drops them; on an engine older than 1.22
//! nothing is drawn.

use ackee_script_api::*;
use glam::{Quat, Vec3};

use crate::{Color, Context};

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

/// `a + b * s`, one operation at a time.
fn add_scaled(a: Vec3, b: Vec3, s: f32) -> Vec3 {
    Vec3::new(a.x + b.x * s, a.y + b.y * s, a.z + b.z * s)
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    )
}

/// `v` rotated by `q`, written out: `v + 2w(q × v) + 2 q × (q × v)`.
fn rotate(q: Quat, v: Vec3) -> Vec3 {
    let axis = Vec3::new(q.x, q.y, q.z);
    let t = cross(axis, v);
    let t = Vec3::new(t.x * 2.0, t.y * 2.0, t.z * 2.0);
    let u = cross(axis, t);
    Vec3::new(
        v.x + q.w * t.x + u.x,
        v.y + q.w * t.y + u.y,
        v.z + q.w * t.z + u.z,
    )
}

/// `v` scaled to length 1, or `None` for a vector too short to have a direction.
fn normalized(v: Vec3) -> Option<Vec3> {
    let length = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    (length > 1e-6).then(|| Vec3::new(v.x / length, v.y / length, v.z / length))
}

/// Two unit vectors at right angles to `dir` (a unit vector) and to each other.
fn perpendiculars(dir: Vec3) -> (Vec3, Vec3) {
    let helper = if dir.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let u = normalized(cross(dir, helper)).unwrap_or(Vec3::Z);
    let v = cross(dir, u);
    (u, v)
}

impl Context<'_> {
    /// Whether the engine draws debug lines from gameplay (ABI 1.22).
    pub fn has_debug_lines(&self) -> bool {
        self.api().abi_minor >= ACKEE_DEBUG_LINE_MINOR
    }

    /// Draws a line in world space this frame only, in linear RGBA: hidden behind the scene, or
    /// drawn over it with `on_top`.
    pub fn debug_line(&mut self, from: Vec3, to: Vec3, color: Color, on_top: bool) {
        if !self.has_debug_lines() {
            return;
        }
        let from = AckeeVec3 {
            x: from.x,
            y: from.y,
            z: from.z,
        };
        let to = AckeeVec3 {
            x: to.x,
            y: to.y,
            z: to.z,
        };
        let color = AckeeColor {
            r: color.r,
            g: color.g,
            b: color.b,
            a: color.a,
        };
        // SAFETY: the three values are readable.
        unsafe { (self.api().debug_line)(self.raw.host, &from, &to, &color, on_top) };
    }

    /// A box: its twelve edges, around `center`, `half_extents` from it along its own axes,
    /// turned by `rotation`.
    pub fn debug_box(
        &mut self,
        center: Vec3,
        half_extents: Vec3,
        rotation: Quat,
        color: Color,
        on_top: bool,
    ) {
        let corner = |i: usize| {
            let local = Vec3::new(
                if i & 1 == 0 {
                    -half_extents.x
                } else {
                    half_extents.x
                },
                if i & 2 == 0 {
                    -half_extents.y
                } else {
                    half_extents.y
                },
                if i & 4 == 0 {
                    -half_extents.z
                } else {
                    half_extents.z
                },
            );
            let turned = rotate(rotation, local);
            Vec3::new(
                center.x + turned.x,
                center.y + turned.y,
                center.z + turned.z,
            )
        };
        let corners: [Vec3; 8] = std::array::from_fn(corner);
        // Corners that differ in one bit share an edge.
        for i in 0..8 {
            for bit in [1, 2, 4] {
                if i & bit == 0 {
                    self.debug_line(corners[i], corners[i | bit], color, on_top);
                }
            }
        }
    }

    /// A circle of 24 segments around `center` in the plane of the unit vectors `u` and `v`.
    pub fn debug_circle(
        &mut self,
        center: Vec3,
        u: Vec3,
        v: Vec3,
        radius: f32,
        color: Color,
        on_top: bool,
    ) {
        let point = |k: usize| {
            let (c, s) = CIRCLE[k % CIRCLE.len()];
            add_scaled(add_scaled(center, u, c * radius), v, s * radius)
        };
        for k in 0..CIRCLE.len() {
            self.debug_line(point(k), point(k + 1), color, on_top);
        }
    }

    /// A sphere: three circles around `center`, one in each of the world's planes.
    pub fn debug_sphere(&mut self, center: Vec3, radius: f32, color: Color, on_top: bool) {
        self.debug_circle(center, Vec3::X, Vec3::Y, radius, color, on_top);
        self.debug_circle(center, Vec3::Y, Vec3::Z, radius, color, on_top);
        self.debug_circle(center, Vec3::Z, Vec3::X, radius, color, on_top);
    }

    /// A capsule from `a` to `b` (the centres of its two ends) of `radius`: a circle at each
    /// end, four lines along its sides, and the half circles that round its ends.
    pub fn debug_capsule(&mut self, a: Vec3, b: Vec3, radius: f32, color: Color, on_top: bool) {
        let axis = Vec3::new(b.x - a.x, b.y - a.y, b.z - a.z);
        let Some(dir) = normalized(axis) else {
            self.debug_sphere(a, radius, color, on_top);
            return;
        };
        let (u, v) = perpendiculars(dir);
        self.debug_circle(a, u, v, radius, color, on_top);
        self.debug_circle(b, u, v, radius, color, on_top);
        for side in [u, v] {
            for sign in [1.0f32, -1.0] {
                let offset = sign * radius;
                self.debug_line(
                    add_scaled(a, side, offset),
                    add_scaled(b, side, offset),
                    color,
                    on_top,
                );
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
                    self.debug_line(point(k), point(k + 1), color, on_top);
                }
            }
        }
    }

    /// An arrow from `from` to `to`: the line and a head of four strokes, a fifth of its
    /// length.
    pub fn debug_arrow(&mut self, from: Vec3, to: Vec3, color: Color, on_top: bool) {
        self.debug_line(from, to, color, on_top);
        let shaft = Vec3::new(to.x - from.x, to.y - from.y, to.z - from.z);
        let Some(dir) = normalized(shaft) else {
            return;
        };
        let length = (shaft.x * shaft.x + shaft.y * shaft.y + shaft.z * shaft.z).sqrt();
        let head = length * 0.2;
        let (u, v) = perpendiculars(dir);
        let base = add_scaled(to, dir, -head);
        let spread = head * 0.5;
        for side in [u, v] {
            for sign in [1.0f32, -1.0] {
                let tip = add_scaled(base, side, sign * spread);
                self.debug_line(to, tip, color, on_top);
            }
        }
    }
}

//! Blockout shapes (Phase 78a): parametric boxes, stairs, ramps, arches and cylinders, with
//! boolean subtraction for doorways and windows, turned into one triangle mesh with a normal
//! per face and box-projected UVs.
//!
//! **Deterministic.** The same shape and cuts give the same bytes on every run and every
//! machine, which a test pins by hash. The solid is built in `f64` from the four exactly
//! rounded operations and the square root ([`crate::exact`]), the subtraction is the classic
//! BSP-tree method (Laidlaw, Trumbore and Hughes; as `csg.js` writes it) run sequentially
//! over polygon lists whose order is fixed by the input, and the output's vertices are
//! quantized to 1/65,536 m and welded through an ordered map, so nothing depends on an
//! address, a thread or a hash seed.
//!
//! Every shape stands on its origin, centred over it, unless its [`Origin`] says otherwise:
//! `size` is width (X), height (Y) and depth (Z). Stairs and ramps rise towards -Z, the way
//! a camera looks by default. Cut faces are projected like the rest, so a doorway's reveal
//! gets the same texel density as the wall.
//!
//! What it is not: a modelling kernel. Polygons are split where the cut plane crosses them
//! and left that way (T-junctions included), which is right for blocking out a level and
//! wrong for final art; Blender is where that goes.

use std::collections::BTreeMap;

use glam::{DVec2, DVec3};

use crate::exact::{Fnv, sin_cos_degrees};

/// The smallest size a shape may have along any axis, in metres.
pub const MIN_SIZE: f64 = 0.01;
/// The most steps a staircase, or segments an arch or a cylinder, may have.
pub const MAX_SEGMENTS: u32 = 256;
/// Output positions are rounded to this many steps per metre (a power of two, so the
/// rounding is exact): 15 µm, far finer than a blockout and coarse enough to weld the
/// rounding noise of the cuts.
pub const QUANTUM: f64 = 65_536.0;

/// How far from a plane a point may be and still count as on it, in metres.
const EPSILON: f64 = 1e-6;

/// A parametric solid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// A box of `size`.
    Box { size: [f64; 3] },
    /// A solid flight of `steps` equal steps filling `size`, rising towards -Z.
    Stairs { size: [f64; 3], steps: u32 },
    /// A wedge filling `size`, rising towards -Z.
    Ramp { size: [f64; 3] },
    /// A wall of `size` with a round-topped opening through it along Z: straight sides
    /// `spring` high, then a half circle of `radius` (the opening is `2 * radius` wide) in
    /// `segments` pieces.
    Arch {
        size: [f64; 3],
        radius: f64,
        spring: f64,
        segments: u32,
    },
    /// An upright prism of `segments` sides around Y.
    Cylinder {
        radius: f64,
        height: f64,
        segments: u32,
    },
}

/// Where a shape's origin is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Origin {
    /// The middle of its base: it stands on the point it is placed at.
    #[default]
    Bottom,
    /// The middle of its bounds.
    Center,
    /// The corner of its bounds with the least X, Y and Z, which puts a grid-sized shape's
    /// edges on the grid.
    Corner,
}

/// A shape taken away from another, placed in the other's space: its own origin at `offset`,
/// turned `yaw` degrees about Y.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    pub shape: Shape,
    pub origin: Origin,
    pub offset: [f64; 3],
    pub yaw: f64,
}

/// What a blockout is built into: a triangle list with a normal per face and box-projected
/// UVs, counter-clockwise front faces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriangleMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl TriangleMesh {
    /// FNV-1a over every array, in order: what the determinism tests pin.
    pub fn hash(&self) -> u64 {
        let mut fnv = Fnv::default();
        for p in &self.positions {
            fnv.write_f32s(p);
        }
        for n in &self.normals {
            fnv.write_f32s(n);
        }
        for uv in &self.uvs {
            fnv.write_f32s(uv);
        }
        fnv.write_u32s(&self.indices);
        fnv.finish()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// The smallest box holding every position, or `None` for an empty mesh.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let first = *self.positions.first()?;
        let (mut min, mut max) = (first, first);
        for p in &self.positions {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        Some((min, max))
    }

    /// The enclosed volume (positive for a closed mesh facing out), by the divergence
    /// theorem: a check that a cut took away what it should.
    pub fn volume(&self) -> f64 {
        let p = |i: u32| DVec3::from(self.positions[i as usize].map(f64::from));
        self.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| p(t[0]).dot(p(t[1]).cross(p(t[2]))) / 6.0)
            .sum()
    }
}

impl Shape {
    /// Width, height and depth.
    pub fn size(&self) -> [f64; 3] {
        match *self {
            Self::Box { size }
            | Self::Stairs { size, .. }
            | Self::Ramp { size }
            | Self::Arch { size, .. } => size,
            Self::Cylinder { radius, height, .. } => [2.0 * radius, height, 2.0 * radius],
        }
    }

    /// Whether the parameters make a solid, and if not, why.
    pub fn validate(&self) -> Result<(), String> {
        let size = self.size();
        if size.iter().any(|s| !s.is_finite() || *s < MIN_SIZE) {
            return Err(format!(
                "every size must be at least {MIN_SIZE} m (got {:?})",
                size
            ));
        }
        let segments = |n: u32, least: u32, what: &str| match (least..=MAX_SEGMENTS).contains(&n) {
            true => Ok(()),
            false => Err(format!(
                "{what} must be between {least} and {MAX_SEGMENTS} (got {n})"
            )),
        };
        match *self {
            Self::Box { .. } | Self::Ramp { .. } => Ok(()),
            Self::Stairs { steps, .. } => segments(steps, 1, "steps"),
            Self::Cylinder { segments: n, .. } => segments(n, 3, "segments"),
            Self::Arch {
                size,
                radius,
                spring,
                segments: n,
            } => {
                segments(n, 2, "segments")?;
                if !(radius >= MIN_SIZE && radius * 2.0 <= size[0] - 2.0 * MIN_SIZE) {
                    return Err(format!(
                        "the opening ({} m) must be narrower than the wall ({} m)",
                        radius * 2.0,
                        size[0]
                    ));
                }
                if !(spring >= 0.0 && spring + radius <= size[1] - MIN_SIZE) {
                    return Err(format!(
                        "the opening ({} m) must be lower than the wall ({} m)",
                        spring + radius,
                        size[1]
                    ));
                }
                Ok(())
            }
        }
    }

    /// The solid's boundary as convex polygons facing out, origin at the middle of its base.
    fn polygons(&self) -> Vec<Polygon> {
        let [w, h, d] = self.size();
        // Profiles are drawn in (u, v) and pushed along w; each basis is right-handed, so a
        // counter-clockwise profile faces out.
        let front = Basis {
            u: DVec3::X,
            v: DVec3::Y,
            w: DVec3::Z,
        };
        // Across the width, with u running towards -Z: the profile of a stair or a ramp.
        let side = Basis {
            u: DVec3::NEG_Z,
            v: DVec3::Y,
            w: DVec3::X,
        };
        let plan = Basis {
            u: DVec3::X,
            v: DVec3::NEG_Z,
            w: DVec3::Y,
        };
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
            vec![
                DVec2::new(x0, y0),
                DVec2::new(x1, y0),
                DVec2::new(x1, y1),
                DVec2::new(x0, y1),
            ]
        };
        match *self {
            Self::Box { .. } => {
                let outline = rect(-w / 2.0, 0.0, w / 2.0, h);
                prism(
                    &outline,
                    std::slice::from_ref(&outline),
                    -d / 2.0,
                    d / 2.0,
                    &front,
                )
            }
            Self::Ramp { .. } => {
                // u from -d/2 (the low edge, +Z) to d/2 (the high edge, -Z).
                let outline = vec![
                    DVec2::new(-d / 2.0, 0.0),
                    DVec2::new(d / 2.0, 0.0),
                    DVec2::new(d / 2.0, h),
                ];
                prism(
                    &outline,
                    std::slice::from_ref(&outline),
                    -w / 2.0,
                    w / 2.0,
                    &side,
                )
            }
            Self::Stairs { steps, .. } => {
                let n = steps as usize;
                let run = d / steps as f64;
                let rise = h / steps as f64;
                let u = |i: usize| -d / 2.0 + run * i as f64;
                let mut outline = vec![
                    DVec2::new(u(0), 0.0),
                    DVec2::new(d / 2.0, 0.0),
                    DVec2::new(d / 2.0, h),
                ];
                for i in (1..n).rev() {
                    outline.push(DVec2::new(u(i), rise * (i + 1) as f64));
                    outline.push(DVec2::new(u(i), rise * i as f64));
                }
                outline.push(DVec2::new(u(0), rise));
                let pieces: Vec<Vec<DVec2>> = (0..n)
                    .map(|i| {
                        let x1 = if i + 1 == n { d / 2.0 } else { u(i + 1) };
                        rect(u(i), 0.0, x1, rise * (i + 1) as f64)
                    })
                    .collect();
                prism(&outline, &pieces, -w / 2.0, w / 2.0, &side)
            }
            Self::Arch {
                radius,
                spring,
                segments,
                ..
            } => {
                let arc = |i: u32| {
                    // From the left (180°) over the top to the right (0°).
                    let (s, c) = sin_cos_degrees(180.0 - 180.0 * i as f64 / segments as f64);
                    DVec2::new(radius * c, spring + radius * s)
                };
                let mut outline = vec![
                    DVec2::new(-w / 2.0, 0.0),
                    DVec2::new(-radius, 0.0),
                    DVec2::new(-radius, spring),
                ];
                outline.extend((1..segments).map(arc));
                outline.extend([
                    DVec2::new(radius, spring),
                    DVec2::new(radius, 0.0),
                    DVec2::new(w / 2.0, 0.0),
                    DVec2::new(w / 2.0, h),
                    DVec2::new(-w / 2.0, h),
                ]);
                // Convex pieces: the two piers, and a strip over each piece of the arc.
                let mut pieces = vec![
                    rect(-w / 2.0, 0.0, -radius, h),
                    rect(radius, 0.0, w / 2.0, h),
                ];
                for i in 0..segments {
                    let (p0, p1) = (arc(i), arc(i + 1));
                    // The ends of the arc are the piers' corners exactly.
                    let p0 = if i == 0 {
                        DVec2::new(-radius, spring)
                    } else {
                        p0
                    };
                    let p1 = if i + 1 == segments {
                        DVec2::new(radius, spring)
                    } else {
                        p1
                    };
                    pieces.push(vec![p0, p1, DVec2::new(p1.x, h), DVec2::new(p0.x, h)]);
                }
                prism(&outline, &pieces, -d / 2.0, d / 2.0, &front)
            }
            Self::Cylinder {
                radius,
                height,
                segments,
            } => {
                let outline: Vec<DVec2> = (0..segments)
                    .map(|i| {
                        let (s, c) = sin_cos_degrees(360.0 * i as f64 / segments as f64);
                        DVec2::new(radius * c, radius * s)
                    })
                    .collect();
                prism(&outline, std::slice::from_ref(&outline), 0.0, height, &plan)
            }
        }
    }
}

impl Origin {
    /// What is added to a shape built standing on its origin to move the origin here.
    fn shift(self, shape: &Shape) -> DVec3 {
        let [w, h, d] = shape.size();
        match self {
            Self::Bottom => DVec3::ZERO,
            Self::Center => DVec3::new(0.0, -h / 2.0, 0.0),
            Self::Corner => DVec3::new(w / 2.0, 0.0, d / 2.0),
        }
    }
}

/// Builds `shape` with its origin at `origin`, takes `cuts` away from it in order, and
/// returns the triangles with UVs of `uv_scale` repeats per metre.
pub fn build(
    shape: &Shape,
    origin: Origin,
    cuts: &[Cut],
    uv_scale: f64,
) -> Result<TriangleMesh, String> {
    shape.validate()?;
    if !(uv_scale.is_finite() && uv_scale > 0.0) {
        return Err(format!("the UV scale must be above zero (got {uv_scale})"));
    }
    let mut solid = placed(shape, origin, DVec3::ZERO, 0.0);
    for (index, cut) in cuts.iter().enumerate() {
        cut.shape
            .validate()
            .map_err(|e| format!("cut {}: {e}", index + 1))?;
        let cutter = placed(&cut.shape, cut.origin, DVec3::from(cut.offset), cut.yaw);
        solid = subtract(solid, cutter);
    }
    Ok(triangulate(&solid, uv_scale))
}

/// A shape's polygons with its origin moved, turned and placed.
fn placed(shape: &Shape, origin: Origin, offset: DVec3, yaw: f64) -> Vec<Polygon> {
    let shift = origin.shift(shape);
    let (s, c) = sin_cos_degrees(yaw);
    // A turn about Y: x' = x cos + z sin, z' = -x sin + z cos.
    let turn = |p: DVec3| DVec3::new(p.x * c + p.z * s, p.y, -p.x * s + p.z * c);
    shape
        .polygons()
        .into_iter()
        .filter_map(|polygon| {
            Polygon::new(
                polygon
                    .vertices
                    .iter()
                    .map(|&p| turn(p + shift) + offset)
                    .collect(),
            )
        })
        .collect()
}

// ----- Prisms --------------------------------------------------------------------------------

/// Where a profile's (u, v) and its depth w point. Right-handed.
struct Basis {
    u: DVec3,
    v: DVec3,
    w: DVec3,
}

impl Basis {
    fn point(&self, p: DVec2, w: f64) -> DVec3 {
        self.u * p.x + self.v * p.y + self.w * w
    }
}

/// A counter-clockwise `outline` pushed from `w0` to `w1`: its caps made of the convex
/// `pieces` that tile it, and a quad for each edge of the outline.
fn prism(
    outline: &[DVec2],
    pieces: &[Vec<DVec2>],
    w0: f64,
    w1: f64,
    basis: &Basis,
) -> Vec<Polygon> {
    let mut polygons = Vec::new();
    for piece in pieces {
        polygons.extend(Polygon::new(
            piece.iter().map(|&p| basis.point(p, w1)).collect(),
        ));
        polygons.extend(Polygon::new(
            piece.iter().rev().map(|&p| basis.point(p, w0)).collect(),
        ));
    }
    for (i, &a) in outline.iter().enumerate() {
        let b = outline[(i + 1) % outline.len()];
        polygons.extend(Polygon::new(vec![
            basis.point(a, w0),
            basis.point(b, w0),
            basis.point(b, w1),
            basis.point(a, w1),
        ]));
    }
    polygons
}

// ----- Boolean subtraction -------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
struct Plane {
    normal: DVec3,
    w: f64,
}

impl Plane {
    fn flip(&mut self) {
        self.normal = -self.normal;
        self.w = -self.w;
    }
}

/// A convex, planar polygon, counter-clockwise around its plane's normal.
#[derive(Debug, Clone, PartialEq)]
struct Polygon {
    vertices: Vec<DVec3>,
    plane: Plane,
}

impl Polygon {
    /// The polygon of `vertices`, its plane by Newell's method (which every vertex has a say
    /// in), or `None` when they enclose no area.
    fn new(vertices: Vec<DVec3>) -> Option<Self> {
        if vertices.len() < 3 {
            return None;
        }
        let mut normal = DVec3::ZERO;
        for (i, a) in vertices.iter().enumerate() {
            let b = vertices[(i + 1) % vertices.len()];
            normal += DVec3::new(
                (a.y - b.y) * (a.z + b.z),
                (a.z - b.z) * (a.x + b.x),
                (a.x - b.x) * (a.y + b.y),
            );
        }
        let length = normal.length();
        if length < 1e-12 {
            return None;
        }
        let normal = normal / length;
        let centre = vertices.iter().copied().sum::<DVec3>() / vertices.len() as f64;
        Some(Self {
            plane: Plane {
                normal,
                w: normal.dot(centre),
            },
            vertices,
        })
    }

    fn flip(&mut self) {
        self.vertices.reverse();
        self.plane.flip();
    }
}

const COPLANAR: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;
const SPANNING: u8 = 3;

/// Sorts `polygon` against `plane` into the four lists, splitting it where it spans.
fn split(
    plane: &Plane,
    polygon: Polygon,
    coplanar_front: &mut Vec<Polygon>,
    coplanar_back: &mut Vec<Polygon>,
    front: &mut Vec<Polygon>,
    back: &mut Vec<Polygon>,
) {
    let mut kind = COPLANAR;
    let kinds: Vec<u8> = polygon
        .vertices
        .iter()
        .map(|v| {
            let t = plane.normal.dot(*v) - plane.w;
            let k = if t < -EPSILON {
                BACK
            } else if t > EPSILON {
                FRONT
            } else {
                COPLANAR
            };
            kind |= k;
            k
        })
        .collect();
    match kind {
        COPLANAR => match plane.normal.dot(polygon.plane.normal) > 0.0 {
            true => coplanar_front.push(polygon),
            false => coplanar_back.push(polygon),
        },
        FRONT => front.push(polygon),
        BACK => back.push(polygon),
        _ => {
            let n = polygon.vertices.len();
            let mut f = Vec::with_capacity(n + 1);
            let mut b = Vec::with_capacity(n + 1);
            for i in 0..n {
                let j = (i + 1) % n;
                let (ki, kj) = (kinds[i], kinds[j]);
                let (vi, vj) = (polygon.vertices[i], polygon.vertices[j]);
                if ki != BACK {
                    f.push(vi);
                }
                if ki != FRONT {
                    b.push(vi);
                }
                if (ki | kj) == SPANNING {
                    let t = (plane.w - plane.normal.dot(vi)) / plane.normal.dot(vj - vi);
                    let v = vi + (vj - vi) * t;
                    f.push(v);
                    b.push(v);
                }
            }
            // The pieces keep the polygon's plane: recomputing it from rounded corners would
            // tilt a thin sliver.
            if f.len() >= 3 {
                front.push(Polygon {
                    vertices: f,
                    plane: polygon.plane,
                });
            }
            if b.len() >= 3 {
                back.push(Polygon {
                    vertices: b,
                    plane: polygon.plane,
                });
            }
        }
    }
}

/// A node of a BSP tree of polygons.
#[derive(Debug, Default)]
struct Node {
    plane: Option<Plane>,
    front: Option<Box<Node>>,
    back: Option<Box<Node>>,
    polygons: Vec<Polygon>,
}

impl Node {
    fn new(polygons: Vec<Polygon>) -> Self {
        let mut node = Self::default();
        node.build(polygons);
        node
    }

    fn build(&mut self, polygons: Vec<Polygon>) {
        let Some(first) = polygons.first() else {
            return;
        };
        let plane = *self.plane.get_or_insert(first.plane);
        let mut front = Vec::new();
        let mut back = Vec::new();
        let mut coplanar = std::mem::take(&mut self.polygons);
        let mut coplanar_back = Vec::new();
        for polygon in polygons {
            split(
                &plane,
                polygon,
                &mut coplanar,
                &mut coplanar_back,
                &mut front,
                &mut back,
            );
        }
        coplanar.append(&mut coplanar_back);
        self.polygons = coplanar;
        if !front.is_empty() {
            self.front.get_or_insert_with(Default::default).build(front);
        }
        if !back.is_empty() {
            self.back.get_or_insert_with(Default::default).build(back);
        }
    }

    /// Solid becomes space and space solid.
    fn invert(&mut self) {
        for polygon in &mut self.polygons {
            polygon.flip();
        }
        if let Some(plane) = &mut self.plane {
            plane.flip();
        }
        if let Some(front) = &mut self.front {
            front.invert();
        }
        if let Some(back) = &mut self.back {
            back.invert();
        }
        std::mem::swap(&mut self.front, &mut self.back);
    }

    /// What of `polygons` lies outside this tree's solid.
    fn clip_polygons(&self, polygons: Vec<Polygon>) -> Vec<Polygon> {
        let Some(plane) = &self.plane else {
            return polygons;
        };
        let mut front = Vec::new();
        let mut back = Vec::new();
        let mut coplanar_back = Vec::new();
        for polygon in polygons {
            // Coplanar polygons go with the side their own normal faces.
            let mut coplanar_front = Vec::new();
            split(
                plane,
                polygon,
                &mut coplanar_front,
                &mut coplanar_back,
                &mut front,
                &mut back,
            );
            front.append(&mut coplanar_front);
            back.append(&mut coplanar_back);
        }
        let mut front = match &self.front {
            Some(node) => node.clip_polygons(front),
            None => front,
        };
        let back = match &self.back {
            Some(node) => node.clip_polygons(back),
            None => Vec::new(),
        };
        front.extend(back);
        front
    }

    /// Takes away the parts of this tree's polygons inside `other`'s solid.
    fn clip_to(&mut self, other: &Node) {
        self.polygons = other.clip_polygons(std::mem::take(&mut self.polygons));
        if let Some(front) = &mut self.front {
            front.clip_to(other);
        }
        if let Some(back) = &mut self.back {
            back.clip_to(other);
        }
    }

    fn all_polygons(&self, out: &mut Vec<Polygon>) {
        out.extend(self.polygons.iter().cloned());
        if let Some(front) = &self.front {
            front.all_polygons(out);
        }
        if let Some(back) = &self.back {
            back.all_polygons(out);
        }
    }
}

/// `a` with `b` taken away.
fn subtract(a: Vec<Polygon>, b: Vec<Polygon>) -> Vec<Polygon> {
    let mut a = Node::new(a);
    let mut b = Node::new(b);
    a.invert();
    a.clip_to(&b);
    b.clip_to(&a);
    b.invert();
    b.clip_to(&a);
    b.invert();
    let mut rest = Vec::new();
    b.all_polygons(&mut rest);
    a.build(rest);
    a.invert();
    let mut out = Vec::new();
    a.all_polygons(&mut out);
    out
}

// ----- Output --------------------------------------------------------------------------------

/// `x` rounded to [`QUANTUM`] steps, with no negative zero.
fn quantize(x: f64) -> f32 {
    ((x * QUANTUM).round() / QUANTUM + 0.0) as f32
}

/// The UV of a point on a face: projected along the axis the face's normal is nearest,
/// oriented so that the texture stands upright on walls.
fn box_uv(p: DVec3, n: DVec3, scale: f64) -> [f32; 2] {
    let a = n.abs();
    let (u, v) = if a.x >= a.y && a.x >= a.z {
        (if n.x > 0.0 { -p.z } else { p.z }, -p.y)
    } else if a.y >= a.z {
        (p.x, if n.y > 0.0 { p.z } else { -p.z })
    } else {
        (if n.z > 0.0 { p.x } else { -p.x }, -p.y)
    };
    [quantize(u * scale), quantize(v * scale)]
}

/// A position's place on the [`QUANTUM`] grid: what welds two corners that the cuts computed
/// a rounding apart.
fn grid(p: DVec3) -> [i64; 3] {
    [p.x, p.y, p.z].map(|x| (x * QUANTUM).round() as i64)
}

fn from_grid(k: [i64; 3]) -> DVec3 {
    DVec3::new(k[0] as f64, k[1] as f64, k[2] as f64) / QUANTUM
}

/// Every corner that lies inside the edge from `a` to `b` (not at its ends), in order along
/// it.
fn on_edge(a: [i64; 3], b: [i64; 3], corners: &[[i64; 3]]) -> Vec<[i64; 3]> {
    let (pa, pb) = (from_grid(a), from_grid(b));
    let edge = pb - pa;
    let length2 = edge.length_squared();
    if length2 == 0.0 {
        return Vec::new();
    }
    let lo = [0, 1, 2].map(|k| a[k].min(b[k]) - 1);
    let hi = [0, 1, 2].map(|k| a[k].max(b[k]) + 1);
    let tolerance = 1.5 / QUANTUM;
    let mut found: Vec<(f64, [i64; 3])> = corners
        .iter()
        .filter(|c| **c != a && **c != b && (0..3).all(|k| lo[k] <= c[k] && c[k] <= hi[k]))
        .filter_map(|&c| {
            let p = from_grid(c);
            let t = (p - pa).dot(edge) / length2;
            let off = (pa + edge * t - p).length();
            (t > 0.0 && t < 1.0 && off <= tolerance).then_some((t, c))
        })
        .collect();
    found.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
    found.into_iter().map(|(_, c)| c).collect()
}

/// Triangles from the polygons. A corner of one polygon that lies on another's edge (a
/// T-junction: where a cut split one face and not its neighbour, or where a cap is tiled by
/// pieces of different heights) is put into that edge too, so that the triangles of the two
/// meet edge to edge and the mesh is closed, with no crack to sparkle through. A polygon that
/// took such corners is fanned from its centre, which is inside it however many of its
/// corners are in line.
fn triangulate(polygons: &[Polygon], uv_scale: f64) -> TriangleMesh {
    let rings: Vec<Vec<[i64; 3]>> = polygons
        .iter()
        .map(|polygon| {
            let mut ring: Vec<[i64; 3]> = polygon.vertices.iter().map(|&p| grid(p)).collect();
            ring.dedup();
            while ring.len() > 1 && ring.first() == ring.last() {
                ring.pop();
            }
            ring
        })
        .collect();
    let corners: Vec<[i64; 3]> = rings
        .iter()
        .flatten()
        .copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut mesh = TriangleMesh::default();
    let mut welded: BTreeMap<[u32; 8], u32> = BTreeMap::new();
    for (polygon, ring) in polygons.iter().zip(&rings) {
        if ring.len() < 3 {
            continue;
        }
        let normal = polygon.plane.normal;
        let n = [
            (normal.x as f32) + 0.0,
            (normal.y as f32) + 0.0,
            (normal.z as f32) + 0.0,
        ];
        let mut vertex = |p: DVec3| -> u32 {
            let position = [quantize(p.x), quantize(p.y), quantize(p.z)];
            let uv = box_uv(p, normal, uv_scale);
            let key = [
                position[0].to_bits(),
                position[1].to_bits(),
                position[2].to_bits(),
                n[0].to_bits(),
                n[1].to_bits(),
                n[2].to_bits(),
                uv[0].to_bits(),
                uv[1].to_bits(),
            ];
            *welded.entry(key).or_insert_with(|| {
                mesh.positions.push(position);
                mesh.normals.push(n);
                mesh.uvs.push(uv);
                (mesh.positions.len() - 1) as u32
            })
        };
        let mut full = Vec::with_capacity(ring.len());
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            full.push(a);
            full.extend(on_edge(a, b, &corners));
        }
        let fanned_from_centre = full.len() > ring.len();
        let points: Vec<DVec3> = full.iter().map(|&k| from_grid(k)).collect();
        let ids: Vec<u32> = points.iter().map(|&p| vertex(p)).collect();
        let mut triangles = Vec::new();
        if fanned_from_centre {
            let centre = points.iter().copied().sum::<DVec3>() / points.len() as f64;
            let c = vertex(centre);
            for i in 0..ids.len() {
                triangles.push([c, ids[i], ids[(i + 1) % ids.len()]]);
            }
        } else {
            for i in 1..ids.len() - 1 {
                triangles.push([ids[0], ids[i], ids[i + 1]]);
            }
        }
        for [a, b, c] in triangles {
            if a == b || b == c || a == c {
                continue;
            }
            let p = |k: u32| DVec3::from(mesh.positions[k as usize].map(f64::from));
            if (p(b) - p(a)).cross(p(c) - p(a)).length_squared() < 1e-18 {
                continue;
            }
            mesh.indices.extend([a, b, c]);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall() -> Shape {
        Shape::Box {
            size: [4.0, 3.0, 0.25],
        }
    }

    fn doorway() -> Cut {
        Cut {
            shape: Shape::Box {
                size: [1.0, 2.1, 1.0],
            },
            origin: Origin::Bottom,
            offset: [0.0, 0.0, 0.0],
            yaw: 0.0,
        }
    }

    fn all_shapes() -> Vec<Shape> {
        vec![
            Shape::Box {
                size: [2.0, 1.0, 3.0],
            },
            Shape::Stairs {
                size: [1.5, 2.0, 3.0],
                steps: 10,
            },
            Shape::Ramp {
                size: [2.0, 1.0, 4.0],
            },
            Shape::Arch {
                size: [4.0, 3.5, 0.5],
                radius: 1.0,
                spring: 1.5,
                segments: 12,
            },
            Shape::Cylinder {
                radius: 0.5,
                height: 3.0,
                segments: 16,
            },
        ]
    }

    fn assert_closed(mesh: &TriangleMesh) {
        // Every edge of a closed mesh is met once in each direction, counting positions
        // rather than vertices (faces have their own normals).
        let mut edges: BTreeMap<([u32; 3], [u32; 3]), i32> = BTreeMap::new();
        let key = |i: u32| mesh.positions[i as usize].map(f32::to_bits);
        for t in mesh.indices.as_chunks::<3>().0.iter() {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (a, b) = (key(a), key(b));
                if a < b {
                    *edges.entry((a, b)).or_default() += 1;
                } else {
                    *edges.entry((b, a)).or_default() -= 1;
                }
            }
        }
        assert!(edges.values().all(|&v| v == 0), "an edge is unpaired");
    }

    #[test]
    fn every_shape_is_closed_and_has_its_volume() {
        for shape in all_shapes() {
            let mesh = build(&shape, Origin::Bottom, &[], 1.0).unwrap();
            assert_closed(&mesh);
            let [w, h, d] = shape.size();
            let expected = match shape {
                Shape::Box { .. } => w * h * d,
                Shape::Stairs { steps, .. } => {
                    w * d * h * (steps as f64 + 1.0) / (2.0 * steps as f64)
                }
                Shape::Ramp { .. } => w * h * d / 2.0,
                Shape::Arch {
                    radius,
                    spring,
                    segments,
                    ..
                } => {
                    // The opening's half circle is a polygon of `segments` pieces.
                    let half = 0.5
                        * segments as f64
                        * radius
                        * radius
                        * (std::f64::consts::PI / segments as f64).sin();
                    (w * h - (2.0 * radius * spring + half)) * d
                }
                Shape::Cylinder {
                    radius,
                    height,
                    segments,
                } => {
                    0.5 * segments as f64
                        * radius
                        * radius
                        * (2.0 * std::f64::consts::PI / segments as f64).sin()
                        * height
                }
            };
            let volume = mesh.volume();
            assert!(
                (volume - expected).abs() < 1e-3,
                "{shape:?}: {volume} vs {expected}"
            );
        }
    }

    #[test]
    fn a_doorway_takes_away_its_volume() {
        let mesh = build(&wall(), Origin::Bottom, &[doorway()], 1.0).unwrap();
        assert_closed(&mesh);
        let expected = 4.0 * 3.0 * 0.25 - 1.0 * 2.1 * 0.25;
        assert!((mesh.volume() - expected).abs() < 1e-4, "{}", mesh.volume());
        let (min, max) = mesh.bounds().unwrap();
        assert_eq!(min, [-2.0, 0.0, -0.125]);
        assert_eq!(max, [2.0, 3.0, 0.125]);
    }

    #[test]
    fn a_cut_that_misses_takes_nothing_away() {
        let alone = build(&wall(), Origin::Bottom, &[], 1.0).unwrap();
        let missed = build(
            &wall(),
            Origin::Bottom,
            &[Cut {
                offset: [10.0, 0.0, 0.0],
                ..doorway()
            }],
            1.0,
        )
        .unwrap();
        // The cutter's planes may still split the wall's faces; the solid is the same.
        assert!((alone.volume() - missed.volume()).abs() < 1e-9);
        assert_eq!(alone.bounds(), missed.bounds());
        assert_closed(&missed);
    }

    #[test]
    fn origins_move_the_shape() {
        let shape = Shape::Box {
            size: [2.0, 1.0, 4.0],
        };
        let bounds = |origin| build(&shape, origin, &[], 1.0).unwrap().bounds().unwrap();
        assert_eq!(bounds(Origin::Bottom), ([-1.0, 0.0, -2.0], [1.0, 1.0, 2.0]));
        assert_eq!(
            bounds(Origin::Center),
            ([-1.0, -0.5, -2.0], [1.0, 0.5, 2.0])
        );
        assert_eq!(bounds(Origin::Corner), ([0.0, 0.0, 0.0], [2.0, 1.0, 4.0]));
    }

    #[test]
    fn faces_face_out_and_uvs_follow_metres() {
        let mesh = build(
            &Shape::Box {
                size: [2.0, 2.0, 2.0],
            },
            Origin::Center,
            &[],
            0.5,
        )
        .unwrap();
        for t in mesh.indices.as_chunks::<3>().0.iter() {
            let p = |i: u32| glam::Vec3::from(mesh.positions[i as usize]);
            let n = glam::Vec3::from(mesh.normals[t[0] as usize]);
            let face = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).normalize();
            assert!(face.dot(n) > 0.999);
            // The centre is the origin, so a face's points are on its outside.
            assert!(p(t[0]).dot(n) > 0.0);
        }
        let us: Vec<f32> = mesh.uvs.iter().map(|uv| uv[0]).collect();
        assert!(us.iter().all(|u| u.abs() <= 0.5));
    }

    #[test]
    fn a_turned_cut_goes_through_a_turned_wall() {
        // A wall along Z and a doorway turned a quarter to meet it: the same hole.
        let wall = Shape::Box {
            size: [0.25, 3.0, 4.0],
        };
        let door = Cut {
            yaw: 90.0,
            ..doorway()
        };
        let mesh = build(&wall, Origin::Bottom, &[door], 1.0).unwrap();
        let expected = 4.0 * 3.0 * 0.25 - 1.0 * 2.1 * 0.25;
        assert!((mesh.volume() - expected).abs() < 1e-4, "{}", mesh.volume());
    }

    #[test]
    fn bad_parameters_are_refused() {
        let bad = [
            Shape::Box {
                size: [0.0, 1.0, 1.0],
            },
            Shape::Stairs {
                size: [1.0; 3],
                steps: 0,
            },
            Shape::Cylinder {
                radius: 1.0,
                height: 1.0,
                segments: 2,
            },
            Shape::Arch {
                size: [2.0, 2.0, 0.5],
                radius: 1.0,
                spring: 0.5,
                segments: 8,
            },
            Shape::Arch {
                size: [4.0, 2.0, 0.5],
                radius: 1.0,
                spring: 1.5,
                segments: 8,
            },
        ];
        for shape in bad {
            assert!(
                build(&shape, Origin::Bottom, &[], 1.0).is_err(),
                "{shape:?}"
            );
        }
        assert!(build(&wall(), Origin::Bottom, &[], 0.0).is_err());
    }

    /// The same blockout gives the same bytes in every run and on every machine. The hashes
    /// are pinned: a change to them is a change to every blockout mesh in every project, and
    /// has to be made on purpose (and the meshes in the samples rebuilt).
    #[test]
    fn blockouts_are_byte_identical() {
        let mut hashes = Vec::new();
        for shape in all_shapes() {
            let a = build(&shape, Origin::Bottom, &[], 1.0).unwrap();
            let b = build(&shape, Origin::Bottom, &[], 1.0).unwrap();
            assert_eq!(a, b);
            hashes.push(a.hash());
        }
        let cut = build(
            &wall(),
            Origin::Corner,
            &[
                Cut {
                    offset: [1.0, 0.0, 0.0],
                    ..doorway()
                },
                Cut {
                    shape: Shape::Cylinder {
                        radius: 0.4,
                        height: 1.0,
                        segments: 12,
                    },
                    origin: Origin::Center,
                    offset: [3.0, 1.8, 0.125],
                    yaw: 0.0,
                },
            ],
            0.5,
        )
        .unwrap();
        hashes.push(cut.hash());
        let pinned: [u64; 6] = PINNED;
        assert_eq!(hashes, pinned, "{hashes:#018x?}");
    }

    const PINNED: [u64; 6] = [
        0x0f2c_1225_86ff_cb65,
        0xf768_8c4e_e7e3_f976,
        0x54f5_3977_7e93_5d42,
        0xe5e5_ea76_876d_c871,
        0x5c0c_e3e0_d6fb_6825,
        0x99bc_7a19_aa54_19b4,
    ];
}

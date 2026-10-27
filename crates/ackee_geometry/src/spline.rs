//! Splines (Phase 78b): a curve through points for roads, fences, cables and paths, a mesh
//! bent along it, and instances placed on it.
//!
//! The curve is a chain of cubic Béziers through the points. Each point has one handle, the
//! direction the curve leaves it in (it arrives from the opposite one, so the curve is smooth
//! through every point); a point without one gets the Catmull–Rom handle, a sixth of the way
//! from its previous neighbour to its next. Distances along the curve come from a table of
//! chords, [`SAMPLES`] per segment, which [`Spline::at_distance`] searches and interpolates.
//!
//! Frames are upright: forward is the curve's direction, right is forward × world up, and up
//! completes them, each turned about forward by the points' roll (interpolated along each
//! segment). A curve that runs straight up or down has no upright frame and falls back to
//! world Z for its right.
//!
//! Like [`crate::blockout`], everything is in `f64` from exactly rounded operations and runs
//! in a fixed order, so a spline replays to the same mesh and the same placements anywhere.

use glam::{DMat3, DQuat, DVec3};

use crate::blockout::TriangleMesh;
use crate::exact::{Sequence, sin_cos_degrees};

/// Chords per segment in the distance table.
pub const SAMPLES: usize = 64;
/// The most copies of a mesh bent along one spline, and instances placed on it.
pub const MAX_COPIES: usize = 10_000;

/// A point of a spline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplinePoint {
    pub position: DVec3,
    /// The handle the curve leaves the point along, relative to it; `None` for the automatic
    /// (Catmull–Rom) one.
    pub handle: Option<DVec3>,
    /// Degrees the frame is turned about the curve here.
    pub roll: f64,
}

impl SplinePoint {
    pub fn at(position: DVec3) -> Self {
        Self {
            position,
            handle: None,
            roll: 0.0,
        }
    }
}

/// Where along a spline, and which way is which there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub position: DVec3,
    pub forward: DVec3,
    pub right: DVec3,
    pub up: DVec3,
}

impl Frame {
    /// The turn that takes an object's axes (-Z forward, Y up, X right) to the frame's.
    pub fn rotation(&self) -> DQuat {
        DQuat::from_mat3(&DMat3::from_cols(self.right, self.up, -self.forward)).normalize()
    }
}

/// A spline: its points, whether it closes into a loop, and its distance table.
#[derive(Debug, Clone)]
pub struct Spline {
    points: Vec<SplinePoint>,
    closed: bool,
    /// Per segment, the distance from the start of the spline to each of its samples
    /// (`SAMPLES + 1` of them, the first being where the segment starts).
    table: Vec<[f64; SAMPLES + 1]>,
}

impl Spline {
    /// A spline through `points` (at least two).
    pub fn new(points: Vec<SplinePoint>, closed: bool) -> Result<Self, String> {
        if points.len() < 2 {
            return Err(format!(
                "a spline needs at least two points (it has {})",
                points.len()
            ));
        }
        if points
            .iter()
            .any(|p| !p.position.is_finite() || p.handle.is_some_and(|h| !h.is_finite()))
        {
            return Err("a spline point is not a finite position".into());
        }
        let mut spline = Self {
            points,
            closed,
            table: Vec::new(),
        };
        let mut start = 0.0;
        for segment in 0..spline.segments() {
            let mut row = [0.0; SAMPLES + 1];
            row[0] = start;
            let mut previous = spline.point(segment, 0.0);
            for (k, slot) in row.iter_mut().enumerate().skip(1) {
                let p = spline.point(segment, k as f64 / SAMPLES as f64);
                start += (p - previous).length();
                *slot = start;
                previous = p;
            }
            spline.table.push(row);
        }
        Ok(spline)
    }

    pub fn points(&self) -> &[SplinePoint] {
        &self.points
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn segments(&self) -> usize {
        match self.closed {
            true => self.points.len(),
            false => self.points.len() - 1,
        }
    }

    /// The length of the whole spline, in its own units.
    pub fn length(&self) -> f64 {
        self.table.last().map_or(0.0, |row| row[SAMPLES])
    }

    /// Point `i`'s outgoing handle: its own, or the automatic one.
    pub fn handle(&self, i: usize) -> DVec3 {
        let n = self.points.len();
        if let Some(handle) = self.points[i].handle {
            return handle;
        }
        let at = |k: usize| self.points[k].position;
        let (previous, next) = match (self.closed, i) {
            (true, _) => (at((i + n - 1) % n), at((i + 1) % n)),
            (false, 0) => (at(0), at(1)),
            (false, i) if i + 1 == n => (at(i - 1), at(i)),
            (false, i) => (at(i - 1), at(i + 1)),
        };
        // An end point's tangent is the chord to its neighbour; the Bézier handle is a third
        // of the tangent, which for an inner point's (next - previous) / 2 is a sixth.
        match !self.closed && (i == 0 || i + 1 == n) {
            true => (next - previous) / 3.0,
            false => (next - previous) / 6.0,
        }
    }

    /// The four control points of a segment.
    fn controls(&self, segment: usize) -> [DVec3; 4] {
        let a = segment;
        let b = (segment + 1) % self.points.len();
        let pa = self.points[a].position;
        let pb = self.points[b].position;
        [pa, pa + self.handle(a), pb - self.handle(b), pb]
    }

    /// The point `t` (0 to 1) of the way along a segment.
    pub fn point(&self, segment: usize, t: f64) -> DVec3 {
        let [p0, p1, p2, p3] = self.controls(segment);
        let s = 1.0 - t;
        p0 * (s * s * s) + p1 * (3.0 * s * s * t) + p2 * (3.0 * s * t * t) + p3 * (t * t * t)
    }

    /// The curve's derivative `t` of the way along a segment.
    pub fn derivative(&self, segment: usize, t: f64) -> DVec3 {
        let [p0, p1, p2, p3] = self.controls(segment);
        let s = 1.0 - t;
        (p1 - p0) * (3.0 * s * s) + (p2 - p1) * (6.0 * s * t) + (p3 - p2) * (3.0 * t * t)
    }

    /// Which segment, and how far along it, is `distance` from the start (clamped to the
    /// spline, or wrapped round a closed one).
    pub fn locate(&self, distance: f64) -> (usize, f64) {
        let length = self.length();
        let distance = match self.closed && length > 0.0 {
            true => distance.rem_euclid(length),
            false => distance.clamp(0.0, length),
        };
        // The first segment whose end is at or past the distance.
        let segment = self
            .table
            .partition_point(|row| row[SAMPLES] < distance)
            .min(self.table.len() - 1);
        let row = &self.table[segment];
        let k = row.partition_point(|&d| d < distance).clamp(1, SAMPLES);
        let (d0, d1) = (row[k - 1], row[k]);
        let within = match d1 > d0 {
            true => ((distance - d0) / (d1 - d0)).clamp(0.0, 1.0),
            false => 0.0,
        };
        (segment, ((k - 1) as f64 + within) / SAMPLES as f64)
    }

    /// The frame `t` of the way along a segment.
    pub fn frame(&self, segment: usize, t: f64) -> Frame {
        let position = self.point(segment, t);
        let mut forward = self.derivative(segment, t);
        if forward.length_squared() < 1e-18 {
            // A handle of zero length stalls the curve at its end: look a little further in.
            let nudge = if t < 0.5 { t + 1e-3 } else { t - 1e-3 };
            forward = self.point(segment, nudge.max(t)) - self.point(segment, nudge.min(t));
            if forward.length_squared() < 1e-18 {
                let [p0, .., p3] = self.controls(segment);
                forward = p3 - p0;
            }
        }
        let forward = forward.normalize_or(DVec3::NEG_Z);
        let mut right = forward.cross(DVec3::Y);
        if right.length_squared() < 1e-12 {
            right = DVec3::Z.cross(forward);
        }
        let right = right.normalize();
        let up = right.cross(forward);
        let a = self.points[segment].roll;
        let b = self.points[(segment + 1) % self.points.len()].roll;
        let roll = a + (b - a) * t;
        let (s, c) = sin_cos_degrees(roll);
        Frame {
            position,
            forward,
            right: right * c + up * s,
            up: up * c - right * s,
        }
    }

    /// The frame `distance` from the start.
    pub fn at_distance(&self, distance: f64) -> Frame {
        let (segment, t) = self.locate(distance);
        self.frame(segment, t)
    }

    /// Points along the curve for drawing it: `per_segment` chords a segment.
    pub fn polyline(&self, per_segment: usize) -> Vec<DVec3> {
        let per_segment = per_segment.max(1);
        let mut out = vec![self.point(0, 0.0)];
        for segment in 0..self.segments() {
            for k in 1..=per_segment {
                out.push(self.point(segment, k as f64 / per_segment as f64));
            }
        }
        out
    }

    /// The point of the curve nearest `p` (by the distance table's samples, then refined
    /// along the nearest chord), as a distance from the start.
    pub fn nearest_distance(&self, p: DVec3) -> f64 {
        let mut best = (f64::INFINITY, 0.0);
        for (segment, row) in self.table.iter().enumerate() {
            for k in 0..SAMPLES {
                let a = self.point(segment, k as f64 / SAMPLES as f64);
                let b = self.point(segment, (k + 1) as f64 / SAMPLES as f64);
                let ab = b - a;
                let t = match ab.length_squared() > 0.0 {
                    true => ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0),
                    false => 0.0,
                };
                let d = (a + ab * t - p).length_squared();
                if d < best.0 {
                    best = (d, row[k] + (row[k + 1] - row[k]) * t);
                }
            }
        }
        best.1
    }
}

/// Which axis of a mesh runs along the spline when it is bent along it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
    NegX,
    NegY,
    /// The default, the way models look.
    #[default]
    NegZ,
}

impl Axis {
    fn vector(self) -> DVec3 {
        match self {
            Self::X => DVec3::X,
            Self::Y => DVec3::Y,
            Self::Z => DVec3::Z,
            Self::NegX => DVec3::NEG_X,
            Self::NegY => DVec3::NEG_Y,
            Self::NegZ => DVec3::NEG_Z,
        }
    }
}

/// How a mesh is bent along a spline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Deform {
    /// The mesh's axis that runs along the spline. Its up is Y (Z when it runs along Y).
    pub forward: Axis,
    /// The mesh is repeated end to end along the spline as many times as fits best, and
    /// each copy stretched a little to fill it exactly; `false` stretches one copy over the
    /// whole spline.
    pub repeat: bool,
}

impl Default for Deform {
    fn default() -> Self {
        Self {
            forward: Axis::NegZ,
            repeat: true,
        }
    }
}

/// The mesh's own (right, up, forward) axes for a forward axis: a right-handed set, the same
/// way (right, up, forward) are in a frame, so the bend never turns the mesh inside out.
fn mesh_axes(forward: Axis) -> (DVec3, DVec3, DVec3) {
    let f = forward.vector();
    let u = match forward {
        Axis::Y | Axis::NegY => DVec3::Z,
        _ => DVec3::Y,
    };
    (f.cross(u), u, f)
}

/// The mesh's extent along its forward axis.
fn extent(mesh: &TriangleMesh, forward: Axis) -> (f64, f64) {
    let (_, _, f) = mesh_axes(forward);
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for p in &mesh.positions {
        let a = DVec3::from(p.map(f64::from)).dot(f);
        lo = lo.min(a);
        hi = hi.max(a);
    }
    (lo, hi)
}

/// How many copies of a mesh `length` long fit a spline, and the stretch that makes them
/// fill it.
pub fn copies(spline: &Spline, length: f64, repeat: bool) -> Result<(usize, f64), String> {
    if length.is_nan() || length <= 1e-6 {
        return Err("the mesh has no length along its forward axis".into());
    }
    let total = spline.length();
    let count = match repeat {
        true => ((total / length).round() as usize).max(1),
        false => 1,
    };
    if count > MAX_COPIES {
        return Err(format!(
            "the spline would take {count} copies of the mesh (at most {MAX_COPIES})"
        ));
    }
    Ok((count, total / (count as f64 * length)))
}

/// `mesh` bent along `spline`, in the spline's space. Positions are bent by the frames at
/// their distances; normals are carried by the same frames (exact where the spline is
/// straight and unstretched, and close everywhere a road or a fence bends).
pub fn deform(mesh: &TriangleMesh, spline: &Spline, how: Deform) -> Result<TriangleMesh, String> {
    let (lo, hi) = extent(mesh, how.forward);
    let length = hi - lo;
    let (count, stretch) = copies(spline, length, how.repeat)?;
    let (r, u, f) = mesh_axes(how.forward);
    let mut out = TriangleMesh::default();
    for copy in 0..count {
        let base = out.positions.len() as u32;
        for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
            let p = DVec3::from(p.map(f64::from));
            let n = DVec3::from(n.map(f64::from));
            let distance = (copy as f64 * length + (p.dot(f) - lo)) * stretch;
            let frame = spline.at_distance(distance);
            let position = frame.position + frame.right * p.dot(r) + frame.up * p.dot(u);
            let normal = (frame.right * n.dot(r) + frame.up * n.dot(u) + frame.forward * n.dot(f))
                .normalize_or(frame.up);
            out.positions
                .push([position.x as f32, position.y as f32, position.z as f32]);
            out.normals
                .push([normal.x as f32, normal.y as f32, normal.z as f32]);
        }
        out.uvs.extend_from_slice(&mesh.uvs);
        out.indices.extend(mesh.indices.iter().map(|i| base + i));
    }
    Ok(out)
}

/// How instances are placed along a spline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placing {
    /// Metres between instances.
    pub spacing: f64,
    /// Metres from the start to the first, and kept clear before the end.
    pub start: f64,
    pub end: f64,
    /// Where each instance sits relative to its frame: right, up and forward.
    pub offset: [f64; 3],
    /// Turn each instance with the spline; otherwise they keep the spline's own axes.
    pub align: bool,
    /// Each instance is turned about its up by a random amount up to this many degrees
    /// either way...
    pub yaw_jitter: f64,
    /// ...and scaled by a random factor in this range.
    pub scale: [f64; 2],
    pub seed: u64,
}

impl Default for Placing {
    fn default() -> Self {
        Self {
            spacing: 2.0,
            start: 0.0,
            end: 0.0,
            offset: [0.0; 3],
            align: true,
            yaw_jitter: 0.0,
            scale: [1.0, 1.0],
            seed: 0,
        }
    }
}

/// An instance's place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub position: DVec3,
    pub rotation: DQuat,
    pub scale: f64,
    /// How far along the spline it stands.
    pub distance: f64,
}

/// Where the instances go, in the spline's space and in order along it.
pub fn place(spline: &Spline, how: &Placing) -> Result<Vec<Placement>, String> {
    if !(how.spacing.is_finite() && how.spacing >= 0.01) {
        return Err(format!(
            "the spacing must be at least 0.01 m (got {})",
            how.spacing
        ));
    }
    let total = spline.length();
    let last = total - how.end.max(0.0);
    let mut random = Sequence::new(how.seed);
    let mut out = Vec::new();
    let mut i = 0usize;
    loop {
        let distance = how.start.max(0.0) + how.spacing * i as f64;
        // A closed spline's end is its start, which already has one.
        if distance > last + 1e-9 || (spline.is_closed() && distance >= total - 1e-9 && i > 0) {
            break;
        }
        if out.len() == MAX_COPIES {
            return Err(format!(
                "the spline would take more than {MAX_COPIES} instances"
            ));
        }
        let frame = spline.at_distance(distance);
        let [right, up, forward] = how.offset;
        let position =
            frame.position + frame.right * right + frame.up * up + frame.forward * forward;
        let base = match how.align {
            true => frame.rotation(),
            false => DQuat::IDENTITY,
        };
        // Two draws per instance whatever is jittered, so changing one range does not move
        // the other's numbers.
        let yaw = random.range(-how.yaw_jitter, how.yaw_jitter);
        let scale = random.range(how.scale[0], how.scale[1]);
        let (s, c) = sin_cos_degrees(yaw / 2.0);
        let turn = DQuat::from_xyzw(0.0, s, 0.0, c);
        out.push(Placement {
            position,
            rotation: (base * turn).normalize(),
            scale,
            distance,
        });
        i += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blockout::{Origin, Shape, build};

    fn road() -> Spline {
        Spline::new(
            vec![
                SplinePoint::at(DVec3::new(0.0, 0.0, 0.0)),
                SplinePoint::at(DVec3::new(0.0, 0.0, -10.0)),
                SplinePoint {
                    handle: Some(DVec3::new(4.0, 0.0, 0.0)),
                    ..SplinePoint::at(DVec3::new(8.0, 1.0, -16.0))
                },
                SplinePoint {
                    roll: 20.0,
                    ..SplinePoint::at(DVec3::new(16.0, 0.0, -14.0))
                },
            ],
            false,
        )
        .unwrap()
    }

    /// The reference the tests hold the bend to: the curve walked in a million tiny steps,
    /// with none of the table, the search or the interpolation the real one uses.
    struct Reference {
        /// (distance, segment, t), a million steps.
        walk: Vec<(f64, usize, f64)>,
    }

    impl Reference {
        fn new(spline: &Spline) -> Self {
            let steps = 1_000_000 / spline.segments();
            let mut walk = vec![(0.0, 0, 0.0)];
            let mut d = 0.0;
            for segment in 0..spline.segments() {
                let mut previous = spline.point(segment, 0.0);
                for k in 1..=steps {
                    let t = k as f64 / steps as f64;
                    let p = spline.point(segment, t);
                    d += (p - previous).length();
                    previous = p;
                    walk.push((d, segment, t));
                }
            }
            Self { walk }
        }

        fn at(&self, distance: f64) -> (usize, f64) {
            let i = self.walk.partition_point(|w| w.0 < distance);
            let w = self.walk[i.min(self.walk.len() - 1)];
            (w.1, w.2)
        }
    }

    #[test]
    fn the_table_measures_the_curve() {
        let spline = road();
        let reference = Reference::new(&spline);
        let total = reference.walk.last().unwrap().0;
        assert!(
            (spline.length() - total).abs() < 1e-3,
            "{} vs {total}",
            spline.length()
        );
        // Straight segments measure exactly.
        let line = Spline::new(
            vec![
                SplinePoint::at(DVec3::ZERO),
                SplinePoint::at(DVec3::new(3.0, 0.0, 4.0)),
            ],
            false,
        )
        .unwrap();
        assert!((line.length() - 5.0).abs() < 1e-12);
    }

    #[test]
    fn a_bent_mesh_matches_the_reference() {
        let spline = road();
        let reference = Reference::new(&spline);
        let plank = build(
            &Shape::Box {
                size: [3.0, 0.2, 2.0],
            },
            Origin::Bottom,
            &[],
            1.0,
        )
        .unwrap();
        let how = Deform::default();
        let bent = deform(&plank, &spline, how).unwrap();
        let (count, stretch) = copies(&spline, 2.0, true).unwrap();
        assert_eq!(bent.positions.len(), plank.positions.len() * count);
        let mut worst: f64 = 0.0;
        for copy in 0..count {
            for (i, p) in plank.positions.iter().enumerate() {
                let p = DVec3::from(p.map(f64::from));
                // -Z runs along the spline: z = 1 is the start of a copy, z = -1 its end.
                let distance = (copy as f64 * 2.0 + (1.0 - p.z)) * stretch;
                let (segment, t) = reference.at(distance);
                let at = spline.point(segment, t);
                let forward = spline.derivative(segment, t).normalize();
                let right = forward.cross(DVec3::Y).normalize();
                let up = right.cross(forward);
                let roll = spline.points()[segment].roll
                    + (spline.points()[(segment + 1) % 4].roll - spline.points()[segment].roll) * t;
                let (s, c) = (roll.to_radians().sin(), roll.to_radians().cos());
                let (right, up) = (right * c + up * s, up * c - right * s);
                let expected = at + right * p.x + up * p.y;
                let got =
                    DVec3::from(bent.positions[copy * plank.positions.len() + i].map(f64::from));
                worst = worst.max((got - expected).length());
            }
        }
        // A millimetre, over a 30 m road.
        assert!(worst < 1e-3, "the bend is {worst} m from the reference");
    }

    #[test]
    fn a_straight_spline_bends_nothing() {
        let line = Spline::new(
            vec![
                SplinePoint::at(DVec3::new(0.0, 0.0, 1.0)),
                SplinePoint::at(DVec3::new(0.0, 0.0, -1.0)),
            ],
            false,
        )
        .unwrap();
        let plank = build(
            &Shape::Box {
                size: [1.0, 1.0, 2.0],
            },
            Origin::Bottom,
            &[],
            1.0,
        )
        .unwrap();
        let bent = deform(&plank, &line, Deform::default()).unwrap();
        for (a, b) in plank.positions.iter().zip(&bent.positions) {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 1e-5, "{a:?} vs {b:?}");
            }
        }
        for (a, b) in plank.normals.iter().zip(&bent.normals) {
            for k in 0..3 {
                assert!((a[k] - b[k]).abs() < 1e-5, "{a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn instances_are_spaced_and_replay() {
        let spline = road();
        let how = Placing {
            spacing: 2.5,
            start: 1.0,
            yaw_jitter: 30.0,
            scale: [0.8, 1.2],
            seed: 42,
            ..Default::default()
        };
        let a = place(&spline, &how).unwrap();
        let b = place(&spline, &how).unwrap();
        assert_eq!(a, b);
        let expected = ((spline.length() - 1.0) / 2.5).floor() as usize + 1;
        assert_eq!(a.len(), expected);
        for (i, p) in a.iter().enumerate() {
            assert!((p.distance - (1.0 + 2.5 * i as f64)).abs() < 1e-12);
            assert!((0.8..1.2).contains(&p.scale));
            let on = spline.at_distance(p.distance).position;
            assert!((p.position - on).length() < 1e-9);
        }
        let other = place(&spline, &Placing { seed: 43, ..how }).unwrap();
        assert_ne!(a, other);
    }

    #[test]
    fn a_closed_loop_wraps() {
        let ring = Spline::new(
            vec![
                SplinePoint::at(DVec3::new(5.0, 0.0, 0.0)),
                SplinePoint::at(DVec3::new(0.0, 0.0, -5.0)),
                SplinePoint::at(DVec3::new(-5.0, 0.0, 0.0)),
                SplinePoint::at(DVec3::new(0.0, 0.0, 5.0)),
            ],
            true,
        )
        .unwrap();
        assert_eq!(ring.segments(), 4);
        let length = ring.length();
        let start = ring.at_distance(0.0).position;
        assert!((ring.at_distance(length).position - start).length() < 1e-9);
        assert!(
            (ring.at_distance(length + 1.0).position - ring.at_distance(1.0).position).length()
                < 1e-9
        );
        let posts = place(
            &ring,
            &Placing {
                spacing: length / 8.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(posts.len(), 8);
    }

    #[test]
    fn frames_are_upright_and_turn_objects_to_face_along() {
        let spline = road();
        for i in 0..50 {
            let f = spline.at_distance(spline.length() * i as f64 / 49.0);
            assert!((f.forward.length() - 1.0).abs() < 1e-9);
            assert!(f.forward.dot(f.right).abs() < 1e-9);
            assert!(f.up.dot(f.forward).abs() < 1e-9);
            assert!((f.right.cross(f.up) - (-f.forward)).length() < 1e-9);
            let q = f.rotation();
            assert!((q * DVec3::NEG_Z - f.forward).length() < 1e-9);
            assert!((q * DVec3::Y - f.up).length() < 1e-9);
        }
    }

    #[test]
    fn nearest_distance_finds_the_point() {
        let spline = road();
        for d in [0.0, 3.0, 12.5, 20.0, spline.length()] {
            let p = spline.at_distance(d).position;
            assert!((spline.nearest_distance(p) - d).abs() < 1e-3, "{d}");
        }
    }

    #[test]
    fn bad_splines_are_refused() {
        assert!(Spline::new(vec![SplinePoint::at(DVec3::ZERO)], false).is_err());
        assert!(
            Spline::new(
                vec![
                    SplinePoint::at(DVec3::ZERO),
                    SplinePoint::at(DVec3::new(f64::NAN, 0.0, 0.0))
                ],
                false
            )
            .is_err()
        );
        let spline = road();
        let tiny = Placing {
            spacing: 0.0,
            ..Default::default()
        };
        assert!(place(&spline, &tiny).is_err());
    }
}

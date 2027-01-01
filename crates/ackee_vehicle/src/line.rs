//! The quickest way along a route: a line that bends as little and as evenly as its edges allow,
//! and how fast it can be driven at each place.
//!
//! The line is found as K1999 finds one (R. Coulom, 2002): each point is moved across the route
//! until the bend there is between those of its neighbours, over ever shorter stretches. The
//! speeds are then what the grip holds in each bend, less where there is no room to speed up from
//! the last or to brake for the next.

use ackee_core::math::{DVec2, Vec3};

/// A place on the middle of a route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoutePoint {
    pub position: Vec3,
    /// Metres to its edges.
    pub left: f32,
    pub right: f32,
    /// How far its right side is turned up, radians.
    pub bank: f32,
}

/// What is to drive it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    /// The share of its weight a vehicle holds across, and how much more for each square metre a
    /// second squared of speed.
    pub grip: f32,
    pub grip_by_speed: f32,
    /// Metres a second squared it speeds up by from rest, and brakes by.
    pub accelerate: f32,
    pub brake: f32,
    /// Metres a second.
    pub top: f32,
    /// Metres from the edges it keeps: half its width and a little.
    pub margin: f32,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            grip: 1.0,
            grip_by_speed: 0.0,
            accelerate: 6.0,
            brake: 9.0,
            top: 70.0,
            margin: 1.2,
        }
    }
}

/// A place on a line.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Place {
    pub position: Vec3,
    /// The way it goes, level or up a hill.
    pub heading: Vec3,
    /// One over the radius it bends with, below 0 to the left.
    pub bend: f32,
    /// Metres a second, and metres a second squared it speeds up by there, below 0 where it brakes.
    pub speed: f32,
    pub gains: f32,
    /// Metres to the route's edges.
    pub left: f32,
    pub right: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub closed: bool,
    pub places: Vec<Place>,
    /// Metres along it to each place, and at last its whole length.
    pub along: Vec<f32>,
}

/// The most places on a line, and the metres between them unless the route is too long for that.
const MOST: usize = 4096;
const SPACING: f32 = 3.0;
const GRAVITY: f32 = 9.81;

struct Cut {
    /// In plan: the route's left edge and its right, as far as the vehicle goes.
    left: DVec2,
    right: DVec2,
    /// From 0 at the left edge to 1 at the right.
    share: f64,
    at: DVec2,
}

impl Cut {
    fn put(&mut self, share: f64) {
        self.share = share.clamp(0.0, 1.0);
        self.at = self.left.lerp(self.right, self.share);
    }
}

/// One over the radius of the circle through three points, below 0 turning left.
fn bend(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    let (ab, bc, ca) = (b - a, c - b, a - c);
    let sizes = ab.length() * bc.length() * ca.length();
    // X is to the right of -Z, so this is above 0 to the right.
    if sizes > 1e-9 {
        2.0 * ab.perp_dot(bc) / sizes
    } else {
        0.0
    }
}

impl Line {
    /// The quickest line along a route of two points or more; `None` for less.
    pub fn along(route: &[RoutePoint], closed: bool, pace: &Pace) -> Option<Self> {
        let middle = spread(route, closed)?;
        let n = middle.len();
        let at = |i: isize| -> usize {
            match closed {
                true => i.rem_euclid(n as isize) as usize,
                false => i.clamp(0, n as isize - 1) as usize,
            }
        };
        let flat = |p: Vec3| DVec2::new(f64::from(p.x), f64::from(p.z));
        let mut cuts: Vec<Cut> = (0..n as isize)
            .map(|i| {
                let point = &middle[at(i)];
                let way = flat(middle[at(i + 1)].position) - flat(middle[at(i - 1)].position);
                let way = way.normalize_or(DVec2::new(0.0, -1.0));
                // To the right of the way, seen from above.
                let side = DVec2::new(-way.y, way.x);
                let room = |v: f32| f64::from((v - pace.margin).max(0.0));
                let here = flat(point.position);
                let (left, right) = (
                    here - side * room(point.left),
                    here + side * room(point.right),
                );
                let whole = room(point.left) + room(point.right);
                let share = if whole > 0.0 {
                    room(point.left) / whole
                } else {
                    0.5
                };
                Cut {
                    left,
                    right,
                    share,
                    at: here,
                }
            })
            .collect();
        smooth(&mut cuts, closed);
        let mut places: Vec<Place> = (0..n)
            .map(|i| {
                let (cut, point) = (&cuts[i], &middle[i]);
                let shift = (cut.at - flat(point.position)).as_vec2();
                let width = (cut.right - cut.left).length() as f32;
                let (left, right) = (
                    width * cut.share as f32 + pace.margin.min(point.left),
                    width * (1.0 - cut.share as f32) + pace.margin.min(point.right),
                );
                // A banked road is higher to one side.
                let out = left - point.left;
                Place {
                    position: point.position
                        + Vec3::new(shift.x, out * libm::tanf(point.bank), shift.y),
                    left,
                    right,
                    ..Place::default()
                }
            })
            .collect();
        let positions: Vec<Vec3> = places.iter().map(|p| p.position).collect();
        for (i, place) in places.iter_mut().enumerate() {
            let i = i as isize;
            let (a, b) = (positions[at(i - 1)], positions[at(i + 1)]);
            place.heading = (b - a).normalize_or(Vec3::NEG_Z);
            place.bend = bend(flat(a), flat(place.position), flat(b)) as f32;
        }
        let mut along = vec![0.0f32];
        for i in 1..n + usize::from(closed) {
            let step = (positions[i % n] - positions[i - 1]).length();
            along.push(along[i - 1] + step);
        }
        let mut line = Self {
            closed,
            places,
            along,
        };
        let banks: Vec<f32> = middle.iter().map(|p| p.bank).collect();
        line.set_speeds(&banks, pace);
        Some(line)
    }

    fn set_speeds(&mut self, banks: &[f32], pace: &Pace) {
        let n = self.places.len();
        let top = pace.top.max(1.0);
        // What a vehicle holds across at a speed, metres a second squared.
        let holds = |v: f32| (pace.grip + pace.grip_by_speed * v * v).max(0.05) * GRAVITY;
        for (place, bank) in self.places.iter_mut().zip(banks) {
            let bend = place.bend.abs().max(1e-5);
            // Turned up on the outside, the road holds some of it.
            let helps = -libm::tanf(*bank) * place.bend.signum() * GRAVITY;
            let mut speed = top;
            for _ in 0..12 {
                speed = ((holds(speed) + helps).max(0.5) / bend).sqrt().min(top);
            }
            place.speed = speed;
        }
        let steps: Vec<f32> = self.along.windows(2).map(|w| w[1] - w[0]).collect();
        // What is left of the grip to speed up or brake with in a bend.
        let left = |place: &Place| {
            let across = place.speed * place.speed * place.bend.abs() / holds(place.speed);
            (1.0 - across * across).max(0.0).sqrt()
        };
        let laps = if self.closed { 2 * n } else { n };
        for i in 1..laps {
            let (a, b) = ((i - 1) % n, i % n);
            let from = self.places[a];
            let eager = pace.accelerate * (1.0 - from.speed / top).max(0.0) * left(&from);
            let most = (from.speed * from.speed + 2.0 * eager * steps[a]).sqrt();
            self.places[b].speed = self.places[b].speed.min(most);
        }
        for i in (1..laps).rev() {
            let (a, b) = ((i - 1) % n, i % n);
            let to = self.places[b];
            let slows = pace.brake * left(&to).max(0.2);
            let most = (to.speed * to.speed + 2.0 * slows * steps[a]).sqrt();
            self.places[a].speed = self.places[a].speed.min(most);
        }
        for (i, step) in steps.iter().enumerate() {
            let (v, next) = (self.places[i].speed, self.places[(i + 1) % n].speed);
            self.places[i].gains = (next * next - v * v) / (2.0 * step.max(0.01));
        }
    }

    pub fn length(&self) -> f32 {
        self.along.last().copied().unwrap_or(0.0)
    }

    /// A distance brought onto the line: round a closed one, held at the ends of an open one.
    pub fn wrap(&self, distance: f32) -> f32 {
        match self.closed && self.length() > 0.0 {
            true => distance.rem_euclid(self.length()),
            false => distance.clamp(0.0, self.length()),
        }
    }

    /// Metres from one place on it to another, the short way round a closed one.
    pub fn apart(&self, from: f32, to: f32) -> f32 {
        let length = self.length();
        match self.closed && length > 0.0 {
            true => (to - from + 0.5 * length).rem_euclid(length) - 0.5 * length,
            false => to - from,
        }
    }

    /// The place so many metres along it.
    pub fn at(&self, distance: f32) -> Place {
        let n = self.places.len();
        if n < 2 {
            return self.places.first().copied().unwrap_or_default();
        }
        let distance = self.wrap(distance);
        let i = (self.along.partition_point(|&d| d <= distance)).clamp(1, self.along.len() - 1) - 1;
        let step = (self.along[i + 1] - self.along[i]).max(1e-4);
        let t = ((distance - self.along[i]) / step).clamp(0.0, 1.0);
        let (a, b) = (self.places[i], self.places[(i + 1) % n]);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Place {
            position: a.position.lerp(b.position, t),
            heading: a.heading.lerp(b.heading, t).normalize_or(a.heading),
            bend: mix(a.bend, b.bend),
            speed: mix(a.speed, b.speed),
            gains: a.gains,
            left: mix(a.left, b.left),
            right: mix(a.right, b.right),
        }
    }

    /// How far along it a point is, and how far to its right. With a `near` distance, only the
    /// stretch about it is looked at, so that one that crosses itself is not mistaken.
    pub fn nearest(&self, point: Vec3, near: Option<f32>) -> (f32, f32) {
        let n = self.places.len();
        if n < 2 {
            return (0.0, 0.0);
        }
        let mut best = (f32::INFINITY, 0.0, 0.0);
        for i in 0..self.along.len() - 1 {
            let (d0, d1) = (self.along[i], self.along[i + 1]);
            if near.is_some_and(|near| self.apart(near, d0).abs() > 60.0) {
                continue;
            }
            let (a, b) = (self.places[i].position, self.places[(i + 1) % n].position);
            let way = b - a;
            let t = ((point - a).dot(way) / way.length_squared().max(1e-6)).clamp(0.0, 1.0);
            let off = point - (a + way * t);
            let far = off.length_squared();
            if far < best.0 {
                let right = way.cross(Vec3::Y).normalize_or_zero();
                best = (far, d0 + (d1 - d0) * t, off.dot(right));
            }
        }
        (best.1, best.2)
    }

    /// The world moved by `-delta`.
    pub fn shift_origin(&mut self, delta: Vec3) {
        for place in &mut self.places {
            place.position -= delta;
        }
    }
}

/// The route in even steps.
fn spread(route: &[RoutePoint], closed: bool) -> Option<Vec<RoutePoint>> {
    let mut points: Vec<RoutePoint> = Vec::with_capacity(route.len() + 1);
    for p in route {
        let sound = p.position.is_finite() && p.left >= 0.0 && p.right >= 0.0;
        if !sound || !p.bank.is_finite() {
            return None;
        }
        if points
            .last()
            .is_none_or(|l| l.position.distance(p.position) > 0.01)
        {
            points.push(*p);
        }
    }
    let first = *points.first()?;
    let round = closed && points.len() > 2;
    if round && points[points.len() - 1].position.distance(first.position) > 0.01 {
        points.push(first);
    }
    if points.len() < 2 {
        return None;
    }
    let step = |w: &[RoutePoint]| w[0].position.distance(w[1].position);
    let length: f32 = points.windows(2).map(step).sum();
    let parts = ((length / SPACING).ceil() as usize).clamp(8, MOST);
    let spacing = length / parts as f32;
    let (mut out, mut i, mut before) = (Vec::with_capacity(parts + 1), 0, 0.0);
    for k in 0..parts + usize::from(!round) {
        let wanted = k as f32 * spacing;
        while i + 2 < points.len() && before + step(&points[i..i + 2]) < wanted {
            before += step(&points[i..i + 2]);
            i += 1;
        }
        let (a, b) = (points[i], points[i + 1]);
        let t = ((wanted - before) / a.position.distance(b.position)).clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * t;
        out.push(RoutePoint {
            position: a.position.lerp(b.position, t),
            left: mix(a.left, b.left),
            right: mix(a.right, b.right),
            bank: mix(a.bank, b.bank),
        });
    }
    Some(out)
}

/// Moves the cuts' points until the line through them bends evenly.
fn smooth(cuts: &mut [Cut], closed: bool) {
    let n = cuts.len();
    let mut step = 1;
    while step * 2 <= n / 8 && step < 64 {
        step *= 2;
    }
    while step > 0 {
        for _ in 0..(60.0 * (step as f64).sqrt()) as u32 {
            even(cuts, closed, step);
        }
        fill(cuts, closed, step);
        step /= 2;
    }
}

/// The places a stride apart, the last one of an open line among them.
fn stride(n: usize, step: usize, closed: bool) -> Vec<usize> {
    let mut out: Vec<usize> = (0..n).step_by(step).collect();
    if closed {
        // The last stride is not to be a sliver.
        if out.len() > 4 && n - out[out.len() - 1] < step {
            out.pop();
        }
    } else if out[out.len() - 1] != n - 1 {
        out.push(n - 1);
    }
    out
}

fn even(cuts: &mut [Cut], closed: bool, step: usize) {
    let on = stride(cuts.len(), step, closed);
    let m = on.len() as isize;
    if m < 4 {
        return;
    }
    let pick = |k: isize| -> usize {
        match closed {
            true => on[k.rem_euclid(m) as usize],
            false => on[k.clamp(0, m - 1) as usize],
        }
    };
    // An open line begins and ends in the middle.
    let range = if closed { 0..m } else { 1..m - 1 };
    for k in range {
        let p = |o: isize| cuts[pick(k + o)].at;
        let (before, here, after) = (p(-1), p(0), p(1));
        let (b0, b1) = (bend(p(-2), before, here), bend(here, after, p(2)));
        let (l0, l1) = (here.distance(before), here.distance(after));
        let target = (l1 * b0 + l0 * b1) / (l0 + l1).max(1e-9);
        let cut = &mut cuts[pick(k)];
        // Straight between its neighbours first, and from there to the bend that is wanted.
        let (way, across) = (after - before, cut.right - cut.left);
        let under = way.perp_dot(across);
        if under.abs() < 1e-9 {
            continue;
        }
        let straight = way.perp_dot(before - cut.left) / under;
        let straight = straight.clamp(-0.2, 1.2);
        const TRY: f64 = 1e-4;
        let moved = cut.left.lerp(cut.right, straight + TRY);
        let gives = bend(before, moved, after);
        let share = match gives.abs() > 1e-9 {
            true => straight + TRY / gives * target,
            false => straight,
        };
        cut.put(share);
    }
}

/// Puts the cuts between those a stride apart on a curve through them.
fn fill(cuts: &mut [Cut], closed: bool, step: usize) {
    if step < 2 {
        return;
    }
    let n = cuts.len();
    let on = stride(n, step, closed);
    let spans = if closed { on.len() } else { on.len() - 1 };
    for k in 0..spans {
        let (a, b) = (on[k], on[(k + 1) % on.len()]);
        let count = (b + n - a) % n;
        for i in 1..count {
            let t = i as f64 / count as f64;
            let share = cuts[a].share + (cuts[b].share - cuts[a].share) * t;
            cuts[(a + i) % n].put(share);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(radius: f32, straight: f32) -> Vec<RoutePoint> {
        // Two straights and two half circles, driven clockwise seen from above.
        let mut out = Vec::new();
        let mut add = |x: f32, z: f32| {
            out.push(RoutePoint {
                position: Vec3::new(x, 0.0, z),
                left: 6.0,
                right: 6.0,
                bank: 0.0,
            });
        };
        for (side, end) in [(-1.0, -1.0), (1.0, 1.0)] {
            add(side * radius, -end * straight * 0.5);
            for i in 0..=24 {
                let a = std::f32::consts::PI * i as f32 / 24.0;
                add(
                    side * radius * a.cos(),
                    end * (straight * 0.5 + radius * a.sin()),
                );
            }
        }
        out
    }

    #[test]
    fn it_cuts_the_bends_and_stays_on_the_road() {
        let route = ring(40.0, 200.0);
        let pace = Pace::default();
        let line = Line::along(&route, true, &pace).expect("a route");
        let middle = Line::along(
            &route,
            true,
            &Pace {
                margin: 6.0,
                ..pace
            },
        )
        .expect("the middle of it");
        let tightest = |l: &Line| l.places.iter().map(|p| p.bend.abs()).fold(0.0, f32::max);
        assert!(tightest(&line) < tightest(&middle) * 0.9);
        for p in &line.places {
            assert!(p.left > 1.1 && p.right > 1.1, "{p:?}");
            assert!((p.left + p.right - 12.0).abs() < 0.1);
        }
        let time = |l: &Line| -> f32 {
            (l.along.windows(2).zip(&l.places))
                .map(|(d, p)| (d[1] - d[0]) / p.speed)
                .sum()
        };
        assert!(time(&line) < time(&middle) * 0.95);
        // Clockwise is to the right.
        assert!(line.places.iter().map(|p| p.bend).sum::<f32>() > 0.0);
    }

    #[test]
    fn it_brakes_before_a_bend_and_never_harder_than_it_can() {
        let pace = Pace::default();
        let line = Line::along(&ring(25.0, 400.0), true, &pace).expect("a route");
        let fastest = line.places.iter().map(|p| p.speed).fold(0.0, f32::max);
        let slowest = line.places.iter().map(|p| p.speed).fold(f32::MAX, f32::min);
        assert!(fastest > 35.0 && slowest < 20.0, "{fastest} {slowest}");
        for p in &line.places {
            assert!(p.gains >= -pace.brake * 1.01 && p.gains <= pace.accelerate * 1.01);
            assert!(p.speed * p.speed * p.bend.abs() <= GRAVITY * 1.01);
        }
    }

    #[test]
    fn a_place_is_found_again() {
        let line = Line::along(&ring(40.0, 200.0), true, &Pace::default()).expect("a route");
        for d in [1.0, 100.0, 333.0, line.length() - 1.0] {
            let place = line.at(d);
            let right = place.heading.cross(Vec3::Y);
            let (along, off) = line.nearest(place.position + right * 2.0, Some(d + 20.0));
            assert!(line.apart(along, d).abs() < 0.3, "{along} {d}");
            assert!((off - 2.0).abs() < 0.1, "{off}");
        }
        assert!((line.apart(line.length() - 5.0, 5.0) - 10.0).abs() < 0.01);
    }

    #[test]
    fn a_bank_is_taken_faster() {
        let flat = ring(40.0, 100.0);
        let banked: Vec<RoutePoint> = (flat.iter())
            .map(|p| RoutePoint { bank: -0.3, ..*p })
            .collect();
        let slowest = |route: &[RoutePoint]| {
            let line = Line::along(route, true, &Pace::default()).expect("a route");
            line.places.iter().map(|p| p.speed).fold(f32::MAX, f32::min)
        };
        assert!(slowest(&banked) > slowest(&flat) * 1.1);
    }

    #[test]
    fn what_is_no_route_has_no_line() {
        let point = |x: f32| RoutePoint {
            position: Vec3::new(x, 0.0, 0.0),
            left: 3.0,
            right: 3.0,
            bank: 0.0,
        };
        assert!(Line::along(&[point(0.0)], false, &Pace::default()).is_none());
        assert!(Line::along(&[point(0.0), point(f32::NAN)], false, &Pace::default()).is_none());
        let open = Line::along(&[point(0.0), point(100.0)], false, &Pace::default());
        assert!((open.expect("straight").length() - 100.0).abs() < 0.1);
    }
}

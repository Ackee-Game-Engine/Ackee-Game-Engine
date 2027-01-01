//! ABI 1.64 engine functions (ADR 0165): where a player's pointer would put something down, smooth
//! curves through the points they click, and places under a brush. None of them changes the world:
//! a game shows what they answer, and builds it when the player says so.

use ackee_abi_core::{OptOut, SliceOut};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{LayerMask, Physics, RayHit};
use ackee_scene::Transform;
use ackee_scene::building::SnapPointDesc;
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::*;
use ackee_terrain::Terrain;

use crate::api::{HostState, to_abi_transform};
use crate::api_gameplay::{abi_vec3, vec3_of};
use crate::{from_abi_entity, to_abi_entity};

/// The most snap points an entity has, places a curve has and places a brush has.
const MAX_SNAP_POINTS: usize = 64;
const MAX_CURVE: usize = 65_536;
const MAX_BRUSH: usize = 4096;
/// How far a ray goes that says nothing of it.
const FAR: f32 = 1000.0;
/// What an object may sink into or touch without being in its way, in metres.
const TOUCH: f32 = 0.02;

/// The places on an entity that others snap to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SnapPoints(pub Vec<SnapPointDesc>);

impl Component for SnapPoints {}

/// Gives an entity its snap points, or takes them where there are none. Whether they are points.
pub fn set_snap_points(world: &mut World, entity: Entity, points: &[SnapPointDesc]) -> bool {
    let sound = points.iter().all(|point| {
        Vec3::from_array(point.position).is_finite()
            && (Vec3::from_array(point.direction).try_normalize()).is_some()
            && point.kinds != 0
    });
    if !world.is_alive(entity) || points.len() > MAX_SNAP_POINTS || !sound {
        return false;
    }
    if points.is_empty() {
        world.remove::<SnapPoints>(entity);
        return true;
    }
    world.insert(entity, SnapPoints(points.to_vec())).is_ok()
}

pub(crate) fn snap_points_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    points: &[AckeeSnapPoint],
) -> bool {
    let points: Vec<SnapPointDesc> = (points.iter())
        .map(|point| SnapPointDesc {
            position: vec3_of(point.position).to_array(),
            direction: vec3_of(point.direction).to_array(),
            kinds: point.kinds,
        })
        .collect();
    set_snap_points(world, from_abi_entity(entity), &points)
}

/// The turn that stands something up along `up` with its forward (-Z) as near `forward` as that
/// lets it.
fn facing(up: Vec3, forward: Vec3) -> Quat {
    let side = forward.cross(up).try_normalize();
    // Forward along up: any side will do, and the same one each time.
    let side = side.unwrap_or_else(|| up.any_orthonormal_vector());
    Quat::from_mat3(&ackee_core::math::Mat3::from_cols(side, up, side.cross(up))).normalize()
}

/// `value` on the nearest line of a grid; itself where the grid has none.
fn on_grid(value: f32, size: f32, origin: f32) -> f32 {
    match size > 0.0 {
        true => ((value - origin) / size).round() * size + origin,
        false => value,
    }
}

/// The snap point nearest `to` within reach: whose, which, where and the way out of it.
fn nearest_point(
    world: &World,
    to: Vec3,
    rules: &AckeePlaceRules,
) -> Option<(Entity, u32, Vec3, Vec3)> {
    if rules.snap_radius <= 0.0 {
        return None;
    }
    let kinds = match rules.snap_kinds {
        0 => u32::MAX,
        kinds => kinds,
    };
    let exclude = from_abi_entity(rules.exclude);
    let mut best: Option<(f32, u64, u32, Vec3, Vec3)> = None;
    for (entity, points) in world.query_ref::<(Entity, &SnapPoints)>() {
        if entity == exclude {
            continue;
        }
        let Some(at) = world_transform(world, entity) else {
            continue;
        };
        for (index, point) in points.0.iter().enumerate() {
            if point.kinds & kinds == 0 {
                continue;
            }
            let place =
                at.translation + at.rotation * (at.scale * Vec3::from_array(point.position));
            let far = place.distance_squared(to);
            let key = (far, entity.to_bits(), index as u32);
            let nearer = best.is_none_or(|(f, e, i, ..)| {
                (far.total_cmp(&f))
                    .then((key.1, key.2).cmp(&(e, i)))
                    .is_lt()
            });
            if far <= rules.snap_radius * rules.snap_radius && nearer {
                let out = at.rotation * Vec3::from_array(point.direction).normalize_or_zero();
                best = Some((far, key.1, key.2, place, out));
            }
        }
    }
    best.map(|(_, entity, index, place, out)| (Entity::from_bits(entity), index, place, out))
}

pub(crate) fn place_cast(
    _: &mut HostState,
    world: &mut World,
    origin: AckeeVec3,
    direction: AckeeVec3,
    rules: AckeePlaceRules,
    out: OptOut<'_, AckeePlacement>,
) -> bool {
    match place(world, vec3_of(origin), vec3_of(direction), &rules) {
        Some(placement) => {
            out.set(placement);
            true
        }
        None => false,
    }
}

fn place(
    world: &World,
    origin: Vec3,
    direction: Vec3,
    rules: &AckeePlaceRules,
) -> Option<AckeePlacement> {
    let numbers = [
        rules.max_distance,
        rules.yaw,
        rules.yaw_step,
        rules.offset,
        rules.max_slope,
        rules.snap_radius,
    ];
    let (grid, half) = (vec3_of(rules.grid), vec3_of(rules.half_extents));
    let crossing = vec3_of(rules.grid_origin);
    if !(numbers.iter().all(|v| v.is_finite()) && origin.is_finite())
        || !(grid.is_finite() && half.is_finite() && crossing.is_finite())
    {
        return None;
    }
    let physics = world.resource::<Physics>()?;
    let mask = LayerMask(match rules.layers {
        0 => u32::MAX,
        layers => layers,
    });
    let exclude = (rules.exclude.generation != 0).then(|| from_abi_entity(rules.exclude));
    let cast = |from: Vec3, way: Vec3, far: f32| -> Option<RayHit> {
        physics.raycast_layers(from, way, far, exclude, mask)
    };
    let reach = if rules.max_distance > 0.0 {
        rules.max_distance
    } else {
        FAR
    };
    let mut hit = cast(origin, direction, reach)?;
    let mut flags = 0;
    let (at, rotation, snapped) = match nearest_point(world, hit.point, rules) {
        Some((entity, index, place, way)) => {
            flags |= ACKEE_PLACED_ON_POINT;
            // Level points keep it upright; one that looks up or down stands it along itself.
            let level = Vec3::new(way.x, 0.0, way.z);
            let turned = match level.length_squared() > 1e-6 {
                true => facing(Vec3::Y, way),
                false => facing(way, Vec3::NEG_Z),
            };
            (place, turned, Some((entity, index)))
        }
        None => {
            let point = Vec3::new(
                on_grid(hit.point.x, grid.x, crossing.x),
                on_grid(hit.point.y, grid.y, crossing.y),
                on_grid(hit.point.z, grid.z, crossing.z),
            );
            if grid.max_element() > 0.0 {
                flags |= ACKEE_PLACED_ON_GRID;
            }
            let mut point = point;
            // Moved along the ground, it stands on the ground that is there.
            if grid.y <= 0.0 && hit.normal.y > 0.5 && point != hit.point {
                let rise = point.distance(hit.point) * 2.0 + 0.5;
                let over = point + Vec3::Y * rise;
                if let Some(under) = cast(over, Vec3::NEG_Y, rise * 2.0) {
                    hit = under;
                    point.y = hit.point.y;
                }
            }
            let yaw = match rules.yaw_step > 0.0 {
                true => (rules.yaw / rules.yaw_step).round() * rules.yaw_step,
                false => rules.yaw,
            };
            let turn = Quat::from_rotation_y(yaw);
            let up = match rules.flags & ACKEE_PLACE_ALIGN {
                0 => Vec3::Y,
                _ => hit.normal,
            };
            let rotation = match up == Vec3::Y {
                true => turn,
                // Turned about the surface's own up.
                false => facing(
                    up,
                    Quat::from_rotation_arc(Vec3::Y, up) * (turn * Vec3::NEG_Z),
                ),
            };
            (point + up * rules.offset, rotation, None)
        }
    };
    let slope = libm::acosf(hit.normal.y.clamp(-1.0, 1.0));
    if rules.max_slope > 0.0 && slope > rules.max_slope && snapped.is_none() {
        flags |= ACKEE_PLACED_TOO_STEEP;
    }
    if !crate::api_ground::may_edit(world, at.x, at.z) {
        flags |= ACKEE_PLACED_OUT_OF_BOUNDS;
    }
    if half.min_element() > 0.0 {
        let half = (half - Vec3::splat(TOUCH)).max(Vec3::splat(0.001));
        let middle = at + rotation * Vec3::Y * (half.y + TOUCH * 2.0);
        // What it stands on and what it is joined to are not in its way, nor is the ground.
        let blocked = (physics
            .overlap_box(middle, half, rotation, LayerMask::ALL)
            .into_iter())
        .any(|found| {
            Some(found) != exclude
                && found != hit.entity
                && snapped.is_none_or(|(entity, _)| entity != found)
                && world.get::<Terrain>(found).is_none()
                && !physics.is_sensor(found)
        });
        if blocked {
            flags |= ACKEE_PLACED_BLOCKED;
        }
    }
    Some(AckeePlacement {
        transform: to_abi_transform(&Transform {
            translation: at,
            rotation,
            scale: Vec3::ONE,
        }),
        normal: abi_vec3(hit.normal),
        slope,
        surface: to_abi_entity(hit.entity),
        snapped: snapped.map_or(AckeeEntity::default(), |(entity, _)| to_abi_entity(entity)),
        snap_index: snapped.map_or(0, |(_, index)| index),
        flags,
    })
}

pub(crate) fn curve_sample(
    _: &mut HostState,
    _: &mut World,
    points: &[AckeeVec3],
    spacing: f32,
    closed: bool,
    out: SliceOut<'_, AckeeVec3>,
) -> u32 {
    let points: Vec<Vec3> = points.iter().map(|p| vec3_of(*p)).collect();
    let places = curve(&points, spacing, closed);
    out.fill(places.iter().map(|place| abi_vec3(*place)));
    places.len() as u32
}

/// A centripetal Catmull-Rom curve through `points`, which neither loops nor overshoots where they
/// are uneven, as places the same distance apart along it: the whole number of them that comes
/// nearest `spacing`. A closed one does not say its first place again.
fn curve(points: &[Vec3], spacing: f32, closed: bool) -> Vec<Vec3> {
    if !(spacing.is_finite() && spacing > 0.0 && points.iter().all(|p| p.is_finite())) {
        return Vec::new();
    }
    let mut knots: Vec<Vec3> = Vec::with_capacity(points.len());
    for point in points {
        if knots
            .last()
            .is_none_or(|last| last.distance_squared(*point) > 1e-6)
        {
            knots.push(*point);
        }
    }
    if closed && knots.len() > 1 && knots[0].distance_squared(knots[knots.len() - 1]) <= 1e-6 {
        knots.pop();
    }
    let n = knots.len();
    let closed = closed && n > 2;
    if !(2..=MAX_CURVE).contains(&n) {
        return Vec::new();
    }
    // Past the ends of an open curve, its ends mirrored.
    let knot = |i: isize| match closed {
        true => knots[i.rem_euclid(n as isize) as usize],
        false if i < 0 => knots[0] * 2.0 - knots[1],
        false if i as usize >= n => knots[n - 1] * 2.0 - knots[n - 2],
        false => knots[i as usize],
    };
    let spans = if closed { n } else { n - 1 };
    // Finely enough to measure, whatever the spacing is.
    let mut line = vec![knots[0]];
    let fine = (MAX_CURVE / spans).clamp(1, 32);
    for span in 0..spans as isize {
        let p = [span - 1, span, span + 1, span + 2].map(knot);
        let root = |a: Vec3, b: Vec3| a.distance(b).sqrt().max(1e-4);
        let t1 = root(p[0], p[1]);
        let t2 = t1 + root(p[1], p[2]);
        let t3 = t2 + root(p[2], p[3]);
        for step in 1..=fine {
            let t = t1 + (t2 - t1) * step as f32 / fine as f32;
            let mix = |a: Vec3, b: Vec3, ta: f32, tb: f32| a.lerp(b, (t - ta) / (tb - ta));
            let (a, b, c) = (
                mix(p[0], p[1], 0.0, t1),
                mix(p[1], p[2], t1, t2),
                mix(p[2], p[3], t2, t3),
            );
            line.push(mix(mix(a, b, 0.0, t2), mix(b, c, t1, t3), t1, t2));
        }
    }
    let length: f32 = line.windows(2).map(|w| w[0].distance(w[1])).sum();
    let parts = (length / spacing)
        .round()
        .clamp(1.0, (MAX_CURVE - 1) as f32) as usize;
    let apart = length / parts as f32;
    let mut places = Vec::with_capacity(parts + 1);
    let (mut behind, mut at) = (0.0f32, 0);
    for part in 0..parts {
        let goal = part as f32 * apart;
        while at + 2 < line.len() && behind + line[at].distance(line[at + 1]) < goal {
            behind += line[at].distance(line[at + 1]);
            at += 1;
        }
        let along = line[at].distance(line[at + 1]);
        let share = if along > 0.0 {
            (goal - behind) / along
        } else {
            0.0
        };
        places.push(line[at].lerp(line[at + 1], share.clamp(0.0, 1.0)));
    }
    if !closed {
        places.push(knots[n - 1]);
    }
    places
}

#[expect(clippy::too_many_arguments, reason = "the ABI call's own parameters")]
pub(crate) fn surface_brush(
    _: &mut HostState,
    world: &mut World,
    center: AckeeVec3,
    normal: AckeeVec3,
    radius: f32,
    spacing: f32,
    seed: u32,
    layers: u32,
    out: SliceOut<'_, AckeeRayHit>,
) -> u32 {
    let (center, normal) = (vec3_of(center), vec3_of(normal).try_normalize());
    let (Some(normal), Some(physics)) = (normal, world.resource::<Physics>()) else {
        return 0;
    };
    let mask = LayerMask(if layers == 0 { u32::MAX } else { layers });
    let side = normal.any_orthonormal_vector();
    let other = normal.cross(side);
    let hits: Vec<AckeeRayHit> = (under_brush(center.is_finite(), radius, spacing, seed).iter())
        .filter_map(|&(x, y)| {
            let from = center + side * x + other * y + normal * radius;
            let hit = physics.raycast_layers(from, -normal, radius * 2.0, None, mask)?;
            Some(AckeeRayHit {
                entity: to_abi_entity(hit.entity),
                distance: hit.distance,
                point: abi_vec3(hit.point),
                normal: abi_vec3(hit.normal),
            })
        })
        .collect();
    out.fill(hits.iter().copied());
    hits.len() as u32
}

/// Places in a round brush: a grid with each place moved about in its own cell, so they are spread
/// unevenly and never on top of each other.
fn under_brush(sound: bool, radius: f32, spacing: f32, seed: u32) -> Vec<(f32, f32)> {
    let sound = sound && radius.is_finite() && spacing.is_finite();
    if !sound || radius <= 0.0 || spacing <= 0.0 {
        return Vec::new();
    }
    // A finer one than the most places allow is as fine as they do.
    let spacing = spacing.max(radius * (std::f32::consts::PI / MAX_BRUSH as f32).sqrt() * 1.02);
    let cells = (radius / spacing).ceil() as i32;
    let mut places = Vec::new();
    for j in -cells..=cells {
        for i in -cells..=cells {
            let jitter = |salt: u32| {
                // A splitmix step over the cell and the seed.
                let mut h = u64::from(i as u32) << 32 | u64::from(j as u32);
                h = h.wrapping_add(
                    (u64::from(seed) << 2 | u64::from(salt)).wrapping_mul(0x9E37_79B9_7F4A_7C15),
                );
                h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                ((h ^ (h >> 31)) >> 40) as f32 / (1u32 << 24) as f32 - 0.5
            };
            let x = (i as f32 + jitter(0) * 0.8) * spacing;
            let y = (j as f32 + jitter(1) * 0.8) * spacing;
            if x * x + y * y <= radius * radius && places.len() < MAX_BRUSH {
                places.push((x, y));
            }
        }
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_goes_through_its_points_evenly() {
        let points = [
            Vec3::ZERO,
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(10.0, 2.0, 30.0),
            Vec3::new(40.0, 2.0, 30.0),
        ];
        let places = curve(&points, 1.0, false);
        assert_eq!(
            (places[0], places[places.len() - 1]),
            (points[0], points[3])
        );
        for point in points {
            let near = places
                .iter()
                .map(|p| p.distance(point))
                .fold(f32::MAX, f32::min);
            assert!(near < 0.6, "{point} is {near} m from it");
        }
        for pair in places.windows(2) {
            let apart = pair[0].distance(pair[1]);
            assert!((0.9..1.1).contains(&apart), "{apart}");
        }
        // Two points make a straight line, and a closed curve comes back without repeating itself.
        let straight = curve(&points[..2], 2.5, false);
        assert_eq!(straight.len(), 5);
        assert!((straight[2] - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-3);
        let round = curve(&points, 1.0, true);
        let gap = round[0].distance(round[round.len() - 1]);
        assert!((0.5..1.5).contains(&gap), "{gap}");
        for bad in [curve(&points[..1], 1.0, false), curve(&points, 0.0, false)] {
            assert!(bad.is_empty());
        }
        assert!(curve(&[Vec3::ZERO, Vec3::NAN], 1.0, false).is_empty());
        assert!(curve(&[Vec3::ZERO, Vec3::X * 1e6], 0.001, false).len() <= MAX_CURVE);
    }

    #[test]
    fn a_brush_spreads_its_places() {
        let places = under_brush(true, 5.0, 1.0, 7);
        assert!((60..=95).contains(&places.len()), "{}", places.len());
        assert_eq!(places, under_brush(true, 5.0, 1.0, 7));
        assert_ne!(places, under_brush(true, 5.0, 1.0, 8));
        for (i, a) in places.iter().enumerate() {
            for b in &places[..i] {
                let apart = ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
                assert!(apart > 0.15, "{apart}");
            }
        }
        assert!(under_brush(true, 100.0, 0.001, 0).len() <= MAX_BRUSH);
        assert!(under_brush(true, -1.0, 1.0, 0).is_empty());
    }

    #[test]
    fn something_stands_up_along_a_surface() {
        for (up, forward) in [
            (Vec3::Y, Vec3::X),
            (Vec3::X, Vec3::NEG_Z),
            (Vec3::new(0.6, 0.8, 0.0), Vec3::NEG_Z),
            (Vec3::Y, Vec3::Y),
        ] {
            let turn = facing(up, forward);
            assert!((turn * Vec3::Y - up).length() < 1e-5, "{up} {forward}");
            if up != forward {
                assert!((turn * Vec3::NEG_Z).dot(forward) > 0.7, "{up} {forward}");
            }
        }
        assert_eq!(facing(Vec3::Y, Vec3::NEG_Z), Quat::IDENTITY);
        assert_eq!((on_grid(7.4, 5.0, 1.0), on_grid(7.4, 0.0, 1.0)), (6.0, 7.4));
    }
}

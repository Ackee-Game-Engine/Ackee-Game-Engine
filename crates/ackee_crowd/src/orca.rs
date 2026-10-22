//! Optimal reciprocal collision avoidance (van den Berg, Guy, Lin and Manocha), as RVO2
//! describes it: each neighbour adds a half-plane of permitted velocities, and three small
//! linear programs find the permitted velocity nearest the preferred one, or the one that breaks
//! the half-planes least when none is permitted.

use glam::Vec2;

use crate::{Agent, Band, CrowdSettings};

const EPSILON: f32 = 1e-5;

/// A directed line; the permitted velocities are to its left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Line {
    pub point: Vec2,
    pub direction: Vec2,
}

fn det(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

/// The velocity an agent takes this step, avoiding `near`, as close to `preferred` as it can.
pub(crate) fn choose(
    agent: &Agent,
    near: &[Agent],
    preferred: Vec2,
    settings: &CrowdSettings,
    dt: f32,
) -> Vec2 {
    let tau = settings.time_horizon.max(1e-3);
    let inv_tau = 1.0 / tau;
    let mut lines = Vec::with_capacity(near.len());
    for other in near {
        let relative_position = other.position - agent.position;
        let relative_velocity = agent.velocity - other.velocity;
        let distance_sq = relative_position.length_squared();
        let combined = agent.radius + other.radius;
        let combined_sq = combined * combined;
        let direction;
        let u;
        if distance_sq > combined_sq {
            // Not touching: the cut-off circle or one of the cone's legs.
            let w = relative_velocity - relative_position * inv_tau;
            let w_length_sq = w.length_squared();
            let dot = w.dot(relative_position);
            if dot < 0.0 && dot * dot > combined_sq * w_length_sq {
                let w_length = w_length_sq.sqrt();
                let unit_w = w / w_length;
                direction = Vec2::new(unit_w.y, -unit_w.x);
                u = unit_w * (combined * inv_tau - w_length);
            } else {
                let leg = (distance_sq - combined_sq).sqrt();
                direction = if det(relative_position, w) > 0.0 {
                    Vec2::new(
                        relative_position.x * leg - relative_position.y * combined,
                        relative_position.x * combined + relative_position.y * leg,
                    ) / distance_sq
                } else {
                    -Vec2::new(
                        relative_position.x * leg + relative_position.y * combined,
                        -relative_position.x * combined + relative_position.y * leg,
                    ) / distance_sq
                };
                u = direction * relative_velocity.dot(direction) - relative_velocity;
            }
        } else {
            // Already touching: get apart within this step.
            let inv_dt = 1.0 / dt.max(1e-4);
            let w = relative_velocity - relative_position * inv_dt;
            let w_length = w.length();
            let unit_w = if w_length > EPSILON {
                w / w_length
            } else {
                Vec2::X
            };
            direction = Vec2::new(unit_w.y, -unit_w.x);
            u = unit_w * (combined * inv_dt - w_length);
        }
        // Reciprocal: each of two agents steering by ORCA takes half the way out. A neighbour
        // in the mid or far band only pushes away from its neighbours and does not take its
        // half, so this agent takes all of it.
        let share = if other.band == Band::Near { 0.5 } else { 1.0 };
        lines.push(Line {
            point: agent.velocity + u * share,
            direction,
        });
    }
    let max_speed = settings.max_speed;
    let preferred = keep_to_the_side(agent, near, preferred);
    let mut result = Vec2::ZERO;
    let failed = linear_program_2(&lines, max_speed, preferred, false, &mut result);
    if failed < lines.len() {
        linear_program_3(&lines, failed, max_speed, &mut result);
    }
    result
}

/// The cosine and sine of the turn [`keep_to_the_side`] gives a preferred velocity, 20 degrees,
/// as constants so no trigonometry runs in the step.
const SIDE_COS: f32 = 0.939_692_6;
const SIDE_SIN: f32 = 0.342_020_14;

/// Reciprocal avoidance is symmetric, so an agent meeting a dense stream head on can find no
/// way through and be carried backwards with it. Whenever a neighbour ahead is walking to a
/// goal the other way, the preferred velocity turns a little to one side, as people keep to
/// one side, and the streams pass in lanes. Which way a neighbour is going is read from its
/// goal, not its velocity: in a crush, agents pushed back by the ones ahead are not oncoming,
/// and agents sharing a goal never turn.
fn keep_to_the_side(agent: &Agent, near: &[Agent], preferred: Vec2) -> Vec2 {
    let oncoming = near.iter().any(|other| {
        (other.goal - other.position).dot(preferred) < 0.0
            && (other.position - agent.position).dot(preferred) > 0.0
    });
    if !oncoming {
        return preferred;
    }
    Vec2::new(
        preferred.x * SIDE_COS + preferred.y * SIDE_SIN,
        -preferred.x * SIDE_SIN + preferred.y * SIDE_COS,
    )
}

/// The best velocity on line `line` within the speed limit and every earlier line, or false.
fn linear_program_1(
    lines: &[Line],
    line: usize,
    radius: f32,
    preferred: Vec2,
    direction_only: bool,
    result: &mut Vec2,
) -> bool {
    let this = lines[line];
    let dot = this.point.dot(this.direction);
    let discriminant = dot * dot + radius * radius - this.point.length_squared();
    if discriminant < 0.0 {
        return false;
    }
    let root = discriminant.sqrt();
    let mut left = -dot - root;
    let mut right = -dot + root;
    for other in &lines[..line] {
        let denominator = det(this.direction, other.direction);
        let numerator = det(other.direction, this.point - other.point);
        if denominator.abs() <= EPSILON {
            if numerator < 0.0 {
                return false;
            }
            continue;
        }
        let t = numerator / denominator;
        if denominator >= 0.0 {
            right = right.min(t);
        } else {
            left = left.max(t);
        }
        if left > right {
            return false;
        }
    }
    *result = if direction_only {
        if preferred.dot(this.direction) > 0.0 {
            this.point + this.direction * right
        } else {
            this.point + this.direction * left
        }
    } else {
        let t = this.direction.dot(preferred - this.point);
        this.point + this.direction * t.clamp(left, right)
    };
    true
}

/// The permitted velocity nearest `preferred`; the index of the first line that could not be
/// met, or `lines.len()` when all were.
fn linear_program_2(
    lines: &[Line],
    radius: f32,
    preferred: Vec2,
    direction_only: bool,
    result: &mut Vec2,
) -> usize {
    *result = if direction_only {
        preferred * radius
    } else if preferred.length_squared() > radius * radius {
        preferred.normalize() * radius
    } else {
        preferred
    };
    for i in 0..lines.len() {
        if det(lines[i].direction, lines[i].point - *result) > 0.0 {
            let before = *result;
            if !linear_program_1(lines, i, radius, preferred, direction_only, result) {
                *result = before;
                return i;
            }
        }
    }
    lines.len()
}

/// When no velocity is permitted: the one that breaks the half-planes from `begin` on least.
fn linear_program_3(lines: &[Line], begin: usize, radius: f32, result: &mut Vec2) {
    let mut distance = 0.0;
    for i in begin..lines.len() {
        if det(lines[i].direction, lines[i].point - *result) <= distance {
            continue;
        }
        let mut projected: Vec<Line> = Vec::with_capacity(i);
        for j in 0..i {
            let determinant = det(lines[i].direction, lines[j].direction);
            let point = if determinant.abs() <= EPSILON {
                if lines[i].direction.dot(lines[j].direction) > 0.0 {
                    continue;
                }
                (lines[i].point + lines[j].point) * 0.5
            } else {
                lines[i].point
                    + lines[i].direction
                        * (det(lines[j].direction, lines[i].point - lines[j].point) / determinant)
            };
            projected.push(Line {
                point,
                direction: (lines[j].direction - lines[i].direction).normalize_or_zero(),
            });
        }
        let before = *result;
        let towards = Vec2::new(-lines[i].direction.y, lines[i].direction.x);
        if linear_program_2(&projected, radius, towards, true, result) < projected.len() {
            *result = before;
        }
        distance = det(lines[i].direction, lines[i].point - *result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Band;

    fn agent(position: Vec2, velocity: Vec2) -> Agent {
        Agent {
            position,
            velocity,
            radius: 0.3,
            goal: position,
            arrived: false,
            band: Band::Near,
        }
    }

    #[test]
    fn two_agents_head_on_turn_aside_the_same_way() {
        let settings = CrowdSettings::default();
        let a = agent(Vec2::new(-2.0, 0.0), Vec2::new(1.4, 0.0));
        let b = agent(Vec2::new(2.0, 0.0), Vec2::new(-1.4, 0.0));
        let va = choose(&a, &[b], Vec2::new(1.4, 0.0), &settings, 1.0 / 60.0);
        let vb = choose(&b, &[a], Vec2::new(-1.4, 0.0), &settings, 1.0 / 60.0);
        assert!(va.y.abs() > 0.01 && vb.y.abs() > 0.01, "{va} {vb}");
        // Reciprocal: mirror images, each to its own right.
        assert!((va + vb).length() < 1e-4, "{va} {vb}");
        assert!(va.length() <= settings.max_speed + 1e-4);
    }

    #[test]
    fn no_neighbours_keeps_the_preferred_velocity() {
        let settings = CrowdSettings::default();
        let a = agent(Vec2::ZERO, Vec2::ZERO);
        let preferred = Vec2::new(0.6, 0.8);
        assert_eq!(choose(&a, &[], preferred, &settings, 0.016), preferred);
        let fast = Vec2::new(30.0, 40.0);
        let held = choose(&a, &[], fast, &settings, 0.016);
        assert!((held.length() - settings.max_speed).abs() < 1e-4);
    }

    #[test]
    fn a_velocity_that_cannot_collide_is_left_alone() {
        let settings = CrowdSettings::default();
        let a = agent(Vec2::ZERO, Vec2::new(1.0, 0.0));
        let b = agent(Vec2::new(0.0, 5.0), Vec2::new(1.0, 0.0));
        let v = choose(&a, &[b], Vec2::new(1.0, 0.0), &settings, 0.016);
        assert!((v - Vec2::new(1.0, 0.0)).length() < 1e-5, "{v}");
    }
}

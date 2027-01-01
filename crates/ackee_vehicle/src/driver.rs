//! Who drives along a [`Line`]: steers at a place ahead on it, keeps to its speeds as far as their
//! skill goes, and passes or follows whoever is in the way.

use ackee_core::math::Vec3;

use crate::line::Line;
use crate::solve::Controls;

/// How somebody drives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Driver {
    /// 1 drives as fast as the line says, 0 a fifth slower and not so near it.
    pub skill: f32,
    /// How close behind and beside others they go.
    pub aggression: f32,
    /// How often and how badly they go wrong.
    pub mistakes: f32,
    /// Times the line's speeds.
    pub pace: f32,
    /// What makes their mistakes theirs.
    pub seed: u32,
}

impl Default for Driver {
    fn default() -> Self {
        Self {
            skill: 0.8,
            aggression: 0.5,
            mistakes: 0.0,
            pace: 1.0,
            seed: 1,
        }
    }
}

/// Where somebody has come to.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Progress {
    /// Metres along the line, and to its right; the first only once `begun`.
    pub distance: f32,
    pub offset: f32,
    pub begun: bool,
    /// Metres to the right of the line they mean to be.
    pub aims: f32,
    /// The rounds made of a closed line.
    pub rounds: u32,
    /// Seconds to the next mistake, or that this one goes on for, and what it is: too fast above 0
    /// and, either way, off the line.
    pub until: f32,
    pub wrong: f32,
    pub random: u32,
}

/// A vehicle as another driver sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Body {
    pub position: Vec3,
    pub forward: Vec3,
    pub velocity: Vec3,
    pub half_length: f32,
    pub half_width: f32,
}

/// What their own vehicle is like to steer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Steers {
    pub wheelbase: f32,
    /// Radians.
    pub furthest: f32,
}

/// Further ahead than this, metres, others are nobody's concern yet.
const SEES: f32 = 90.0;

/// What a driver does in the next `dt` seconds.
pub fn drive(
    line: &Line,
    driver: &Driver,
    progress: &mut Progress,
    me: &Body,
    steers: &Steers,
    others: &[Body],
    dt: f32,
) -> Controls {
    let skill = driver.skill.clamp(0.0, 1.0);
    let aggression = driver.aggression.clamp(0.0, 1.0);
    let hint = progress.begun.then_some(progress.distance);
    let (distance, offset) = line.nearest(me.position, hint);
    if progress.begun && line.closed && distance < progress.distance - 0.5 * line.length() {
        progress.rounds += 1;
    }
    if !progress.begun {
        (progress.begun, progress.aims) = (true, offset);
        progress.random = driver.seed.wrapping_mul(0x9e37_79b9) | 1;
        progress.until = 2.0 + 20.0 * chance(&mut progress.random);
    }
    (progress.distance, progress.offset) = (distance, offset);
    let speed = me.velocity.dot(me.forward);
    err(driver, progress, dt);

    // Whoever is ahead is passed on the side with room, or followed.
    let here = line.at(distance);
    let mut aims = 0.0;
    let mut most = f32::INFINITY;
    let beside = 0.5 + 1.0 * (1.0 - aggression);
    for other in others {
        let (their, side) = line.nearest(other.position, Some(distance));
        let far = (line.at(their).position - other.position).length();
        let gap = line.apart(distance, their);
        let bodies = me.half_length + other.half_length;
        if gap.abs() > SEES || far > 25.0 || gap < -bodies {
            continue;
        }
        let theirs = other.velocity.dot(line.at(their).heading);
        let closes = speed - theirs;
        let clear = gap - bodies;
        let wide = me.half_width + other.half_width + beside;
        // Seconds until they are reached.
        let soon = clear / closes.max(0.1);
        if clear > 4.0 && (closes < 0.5 || soon > 5.0) {
            continue;
        }
        let place = line.at(their);
        let room_left = place.left + side - wide - me.half_width;
        let room_right = place.right - side - wide - me.half_width;
        // The side they are on already, unless it is shut.
        let (to_left, to_right) = (side - wide, side + wide);
        let left = match (room_left > 0.0, room_right > 0.0) {
            (true, true) => (to_left - offset).abs() <= (to_right - offset).abs(),
            (left, _) => left,
        };
        let passes = room_left > 0.0 || room_right > 0.0;
        if passes {
            aims = if left { to_left } else { to_right };
        }
        let abreast = (offset - side).abs() > wide - beside * 0.6;
        if clear > -1.0 && !(passes && abreast) {
            // Behind them until there is a way past.
            let keeps = 1.5 + speed * (0.55 - 0.45 * aggression);
            most = most.min((theirs + (clear - keeps) * 0.7).max(0.0));
        }
    }
    aims += progress.wrong.abs() * 1.5 * (1.0 - skill * 0.5);
    let quick = (2.5 + 2.0 * aggression) * dt;
    progress.aims += (aims - progress.aims).clamp(-quick, quick);

    // At a place ahead, further the faster.
    let ahead = (4.0 + speed.max(0.0) * (0.42 - 0.1 * skill)).max(steers.wheelbase * 1.5);
    let goal = line.at(distance + ahead);
    let right = goal.heading.cross(Vec3::Y).normalize_or_zero();
    let edge = me.half_width + 0.2;
    let off = (progress.aims).clamp(-(goal.left - edge).max(0.0), (goal.right - edge).max(0.0));
    let to = goal.position + right * off - me.position;
    let own_right = me.forward.cross(Vec3::Y).normalize_or_zero();
    let (along, across) = (to.dot(me.forward), to.dot(own_right));
    let bend = 2.0 * across / (along * along + across * across).max(1.0);
    let mut steer = libm::atanf(steers.wheelbase * bend);
    // Sliding, they steer the way the vehicle goes.
    if speed > 4.0 {
        steer += libm::atanf(me.velocity.dot(own_right) / speed) * 0.6;
    }

    // The line's speed here and where the brakes would bring it to.
    let brakes = 0.25 * speed.max(0.0);
    let wanted = here.speed.min(line.at(distance + brakes).speed + 2.0);
    let wanted = wanted * driver.pace.max(0.0) * (0.8 + 0.2 * skill);
    let wanted = wanted * (1.0 + 0.15 * progress.wrong.max(0.0));
    let wanted = match line.closed || distance < line.length() - 1.0 {
        true => wanted.min(most),
        false => 0.0,
    };
    let apart = wanted - speed;
    Controls {
        throttle: (apart * 0.6).clamp(0.0, 1.0),
        brake: ((-apart - 0.4) * 0.3).clamp(0.0, 1.0),
        steer: (steer / steers.furthest.max(0.01)).clamp(-1.0, 1.0),
        helped: true,
        ..Controls::default()
    }
}

/// Goes wrong now and then, for a second or two.
fn err(driver: &Driver, progress: &mut Progress, dt: f32) {
    let often = driver.mistakes.clamp(0.0, 1.0);
    if often <= 0.0 {
        progress.wrong = 0.0;
        return;
    }
    progress.until -= dt;
    if progress.until > 0.0 {
        return;
    }
    if progress.wrong == 0.0 {
        progress.wrong = (chance(&mut progress.random) * 2.0 - 1.0) * often;
        progress.until = 0.6 + 1.4 * chance(&mut progress.random);
    } else {
        progress.wrong = 0.0;
        progress.until = (4.0 + 30.0 * chance(&mut progress.random)) / (0.3 + often);
    }
}

/// From 0 to 1, the next of a seed's own.
fn chance(random: &mut u32) -> f32 {
    *random ^= *random << 13;
    *random ^= *random >> 17;
    *random ^= *random << 5;
    (*random >> 8) as f32 / (1u32 << 24) as f32
}

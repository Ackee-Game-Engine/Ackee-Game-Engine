//! Interpolation: showing remote entities a little in the past, smoothly, from the poses
//! snapshots brought.
//!
//! Snapshots arrive a few times a second, late and unevenly. Rather than jump an entity
//! to each new pose as it arrives, a client keeps each remote entity's recent poses by
//! server tick in a [`PoseBuffer`] and shows it at a *render tick* that trails the
//! server's clock ([`RemoteClock`]): two snapshot intervals plus the measured jitter, so
//! there is nearly always a newer pose to blend towards. Between two poses it interpolates
//! (linearly for position and scale, spherically for rotation); past the newest pose it
//! extrapolates the last motion for at most [`MAX_EXTRAPOLATION_SECS`], then holds. A pose
//! flagged as a teleport is not blended from: the entity snaps to it.

use std::collections::VecDeque;

use ackee_core::math::{Quat, Vec3};

/// Snapshot intervals remote entities trail the server's clock by, before jitter.
pub const DEFAULT_DELAY_INTERVALS: f32 = 2.0;
/// The longest an entity keeps moving past its newest pose.
pub const MAX_EXTRAPOLATION_SECS: f32 = 0.25;
/// Poses kept per entity.
pub const BUFFER_SAMPLES: usize = 32;

/// Marks an entity the server moved discontinuously this tick (a respawn, a portal), so
/// clients snap it to its new pose instead of sliding there. Gameplay inserts it; the
/// server removes it once a snapshot carried it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Teleported;

impl ackee_ecs::Component for Teleported {}

/// A world pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Pose {
    pub const IDENTITY: Pose = Pose {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// Blends towards `other` by `t` (0 is this pose, 1 the other; outside that range it
    /// extrapolates).
    pub fn lerp(&self, other: &Pose, t: f32) -> Pose {
        Pose {
            translation: self.translation.lerp(other.translation, t),
            rotation: self.rotation.slerp(other.rotation, t).normalize(),
            scale: self.scale.lerp(other.scale, t),
        }
    }
}

/// How a sampled pose was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sampling {
    /// Between two known poses.
    Interpolated,
    /// Past the newest pose, carried on from the last motion.
    Extrapolated,
    /// Past the extrapolation limit (or with one pose only): the newest pose.
    Held,
    /// Before the oldest pose kept: the oldest.
    Early,
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    tick: u64,
    pose: Pose,
}

/// One remote entity's recent poses by server tick.
#[derive(Debug, Default)]
pub struct PoseBuffer {
    samples: VecDeque<Sample>,
    teleported: bool,
    /// Whether the last pose that arrived was flagged as a teleport.
    last_flagged: bool,
}

impl PoseBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the pose the server had at `tick`. A teleport drops everything before it, so
    /// the entity snaps there instead of sliding. Older ticks than the newest are ignored.
    pub fn push(&mut self, tick: u64, pose: Pose, teleport: bool) {
        if self.samples.back().is_some_and(|s| tick <= s.tick) {
            return;
        }
        if teleport {
            self.samples.clear();
            self.teleported = true;
        }
        self.samples.push_back(Sample { tick, pose });
        while self.samples.len() > BUFFER_SAMPLES {
            self.samples.pop_front();
        }
    }

    /// Whether `pose` at `tick` is further from the newest pose than anything moves smoothly
    /// in that many ticks (`max_per_tick` metres each). Clients treat such a pose as a
    /// teleport even when the snapshot that flagged it was lost.
    pub fn jumped(&self, tick: u64, pose: &Pose, max_per_tick: f32) -> bool {
        self.samples.back().is_some_and(|newest| {
            let ticks = tick.saturating_sub(newest.tick).max(1) as f32;
            newest.pose.translation.distance(pose.translation) > max_per_tick * ticks
        })
    }

    /// Adds a pose from a snapshot. It is a teleport when the server flagged it and the pose
    /// before was not flagged (a server repeats the flag until every client has seen it, so
    /// only the first of a run counts), or when it is too far to have been reached smoothly
    /// ([`jumped`](Self::jumped)).
    pub fn arrive(&mut self, tick: u64, pose: Pose, flagged: bool, max_per_tick: f32) {
        if self.samples.back().is_some_and(|s| tick <= s.tick) {
            return;
        }
        let teleport = (flagged && !self.last_flagged) || self.jumped(tick, &pose, max_per_tick);
        self.last_flagged = flagged;
        self.push(tick, pose, teleport);
    }

    /// Moves every pose by `-delta`: the world was rebased (Phase 55c), and the poses to come
    /// are in its new coordinates, so the ones held go with them and nothing jumps.
    pub fn shift(&mut self, delta: Vec3) {
        for sample in &mut self.samples {
            sample.pose.translation -= delta;
        }
    }

    /// Whether a teleport arrived since the last call (which clears it).
    pub fn take_teleport(&mut self) -> bool {
        std::mem::take(&mut self.teleported)
    }

    pub fn newest_tick(&self) -> Option<u64> {
        self.samples.back().map(|s| s.tick)
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The pose at server tick `at` (fractional), extrapolating at most
    /// `max_extrapolation_ticks` past the newest pose.
    pub fn sample(&self, at: f64, max_extrapolation_ticks: f64) -> Option<(Pose, Sampling)> {
        let newest = *self.samples.back()?;
        let oldest = *self.samples.front()?;
        if at <= oldest.tick as f64 {
            return Some((oldest.pose, Sampling::Early));
        }
        if at >= newest.tick as f64 {
            let Some(previous) = self.samples.iter().rev().nth(1) else {
                return Some((newest.pose, Sampling::Held));
            };
            let beyond = at - newest.tick as f64;
            if beyond > max_extrapolation_ticks || newest.tick <= previous.tick {
                return Some((newest.pose, Sampling::Held));
            }
            let span = (newest.tick - previous.tick) as f64;
            let t = 1.0 + beyond / span;
            return Some((
                previous.pose.lerp(&newest.pose, t as f32),
                Sampling::Extrapolated,
            ));
        }
        // Between two samples.
        let after = self.samples.iter().position(|s| s.tick as f64 >= at)?;
        let b = self.samples[after];
        let a = self.samples[after - 1];
        let span = (b.tick - a.tick) as f64;
        let t = (at - a.tick as f64) / span;
        Some((a.pose.lerp(&b.pose, t as f32), Sampling::Interpolated))
    }
}

/// The client's estimate of the server's clock, and how far behind it remote entities are
/// shown.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteClock {
    tick_secs: f64,
    interval_ticks: f32,
    now_secs: f64,
    newest: Option<(u64, f64)>,
    jitter_ticks: f32,
}

impl RemoteClock {
    /// For a server with `tick_secs` per tick and `interval_ticks` between snapshots.
    pub fn new(tick_secs: f64, interval_ticks: u32) -> Self {
        Self {
            tick_secs: tick_secs.max(1e-6),
            interval_ticks: interval_ticks.max(1) as f32,
            now_secs: 0.0,
            newest: None,
            jitter_ticks: 0.0,
        }
    }

    /// Time passes.
    pub fn advance(&mut self, seconds: f32) {
        self.now_secs += f64::from(seconds.max(0.0));
    }

    /// A snapshot for `tick` arrived now. How far it lands from the estimate feeds the
    /// jitter measure, which widens the delay.
    pub fn arrived(&mut self, tick: u64) {
        if let Some(estimate) = self.estimate() {
            let error = (tick as f64 - estimate).abs() as f32;
            self.jitter_ticks = self.jitter_ticks * 0.9 + error * 0.1;
        }
        if self.newest.is_none_or(|(newest, _)| tick > newest) {
            self.newest = Some((tick, self.now_secs));
        }
    }

    /// The server's tick right now, as far as the client can tell (fractional).
    pub fn estimate(&self) -> Option<f64> {
        let (tick, at) = self.newest?;
        Some(tick as f64 + (self.now_secs - at) / self.tick_secs)
    }

    /// Ticks behind the estimate remote entities are shown: two snapshot intervals plus
    /// twice the jitter, never less than one interval.
    pub fn delay_ticks(&self) -> f32 {
        (DEFAULT_DELAY_INTERVALS * self.interval_ticks + 2.0 * self.jitter_ticks)
            .max(self.interval_ticks)
    }

    /// The server tick to show remote entities at.
    pub fn render_tick(&self) -> Option<f64> {
        Some(self.estimate()? - f64::from(self.delay_ticks()))
    }

    /// The smoothed distance of snapshot ticks from the estimate, in ticks.
    pub fn jitter_ticks(&self) -> f32 {
        self.jitter_ticks
    }

    /// The extrapolation limit in ticks.
    pub fn max_extrapolation_ticks(&self) -> f64 {
        f64::from(MAX_EXTRAPOLATION_SECS) / self.tick_secs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> Pose {
        Pose {
            translation: Vec3::new(x, 0.0, 0.0),
            ..Pose::IDENTITY
        }
    }

    #[test]
    fn poses_interpolate_extrapolate_and_hold() {
        let mut buffer = PoseBuffer::new();
        assert!(buffer.sample(1.0, 10.0).is_none());
        buffer.push(10, at(0.0), false);
        assert_eq!(
            buffer.sample(12.0, 10.0).unwrap().1,
            Sampling::Held,
            "one pose only"
        );
        buffer.push(12, at(2.0), false);
        buffer.push(11, at(9.0), false);
        assert_eq!(buffer.len(), 2, "an older tick is ignored");

        let (pose, how) = buffer.sample(11.0, 10.0).unwrap();
        assert_eq!(how, Sampling::Interpolated);
        assert!((pose.translation.x - 1.0).abs() < 1e-5);
        let (pose, how) = buffer.sample(13.0, 10.0).unwrap();
        assert_eq!(how, Sampling::Extrapolated);
        assert!((pose.translation.x - 3.0).abs() < 1e-5);
        let (pose, how) = buffer.sample(30.0, 10.0).unwrap();
        assert_eq!(how, Sampling::Held);
        assert!((pose.translation.x - 2.0).abs() < 1e-5);
        let (pose, how) = buffer.sample(5.0, 10.0).unwrap();
        assert_eq!(how, Sampling::Early);
        assert_eq!(pose.translation.x, 0.0);

        // Rotation goes the short way round.
        let mut turning = PoseBuffer::new();
        turning.push(
            0,
            Pose {
                rotation: Quat::from_rotation_y(0.0),
                ..Pose::IDENTITY
            },
            false,
        );
        turning.push(
            10,
            Pose {
                rotation: Quat::from_rotation_y(1.0),
                ..Pose::IDENTITY
            },
            false,
        );
        let (pose, _) = turning.sample(5.0, 0.0).unwrap();
        let (axis, angle) = pose.rotation.to_axis_angle();
        assert!(
            (angle - 0.5).abs() < 1e-4 && axis.y > 0.99,
            "{axis} {angle}"
        );
    }

    #[test]
    fn a_teleport_snaps_and_the_buffer_is_bounded() {
        let mut buffer = PoseBuffer::new();
        for tick in 0..50u64 {
            buffer.push(tick, at(tick as f32), false);
        }
        assert_eq!(buffer.len(), BUFFER_SAMPLES);
        assert!(!buffer.take_teleport());
        buffer.push(60, at(1000.0), true);
        assert_eq!(buffer.len(), 1);
        assert!(buffer.take_teleport());
        assert!(!buffer.take_teleport(), "reported once");
        let (pose, how) = buffer.sample(55.0, 10.0).unwrap();
        assert_eq!(how, Sampling::Early);
        assert_eq!(pose.translation.x, 1000.0, "nothing older to slide from");
    }

    #[test]
    fn the_remote_clock_estimates_the_server_and_trails_it() {
        let tick = 1.0 / 60.0;
        let mut clock = RemoteClock::new(tick, 2);
        assert!(clock.estimate().is_none() && clock.render_tick().is_none());
        assert_eq!(clock.delay_ticks(), 4.0, "two intervals of two ticks");
        clock.arrived(100);
        assert!((clock.estimate().unwrap() - 100.0).abs() < 1e-9);
        clock.advance(tick as f32 * 6.0);
        assert!((clock.estimate().unwrap() - 106.0).abs() < 1e-6);
        assert!((clock.render_tick().unwrap() - 102.0).abs() < 1e-6);
        // Snapshots landing where expected keep the jitter at zero; a late one widens it.
        clock.arrived(106);
        assert!(clock.jitter_ticks() < 1e-6);
        clock.advance(tick as f32 * 2.0);
        clock.arrived(104);
        assert!(clock.jitter_ticks() > 0.3, "{}", clock.jitter_ticks());
        assert!(clock.delay_ticks() > 4.0);
        assert_eq!(
            clock.estimate().map(|e| e.round()),
            Some(108.0),
            "an old tick does not move the estimate back"
        );
        assert!((clock.max_extrapolation_ticks() - 15.0).abs() < 1e-6);
    }

    #[test]
    fn a_pose_too_far_away_counts_as_a_jump() {
        let at = |x: f32| Pose {
            translation: Vec3::new(x, 0.0, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        let mut buffer = PoseBuffer::new();
        assert!(!buffer.jumped(1, &at(100.0), 4.0), "nothing to jump from");
        buffer.push(10, at(0.0), false);
        assert!(
            !buffer.jumped(12, &at(7.0), 4.0),
            "two ticks allow eight metres"
        );
        assert!(buffer.jumped(12, &at(9.0), 4.0));
        assert!(
            buffer.jumped(10, &at(5.0), 4.0),
            "the same tick counts as one"
        );
    }

    #[test]
    fn a_repeated_teleport_flag_snaps_once() {
        let at = |x: f32| Pose {
            translation: Vec3::new(x, 0.0, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        };
        let mut buffer = PoseBuffer::new();
        buffer.arrive(1, at(0.0), false, 4.0);
        buffer.arrive(3, at(20.0), true, 4.0);
        assert!(buffer.take_teleport());
        buffer.arrive(5, at(20.5), true, 4.0);
        assert!(!buffer.take_teleport(), "the same teleport, flagged again");
        assert_eq!(buffer.len(), 2, "and the poses since are kept");
        buffer.arrive(7, at(21.0), false, 4.0);
        buffer.arrive(9, at(-40.0), false, 4.0);
        assert!(buffer.take_teleport(), "an unflagged jump still snaps");
    }
}

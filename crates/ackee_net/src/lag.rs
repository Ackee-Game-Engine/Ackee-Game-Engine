//! Lag compensation: judging a client's shot against the world as that client saw it.
//!
//! A client shows remote entities a little in the past (interpolation), so when it fires at
//! a target it sees, the target has already moved on the server. The server keeps where
//! every hittable entity was over the last [`HISTORY_SECS`] in a [`PoseHistory`], each
//! input command carries the server tick the client was showing, and a shot is traced
//! against the poses of that tick (clamped to the history), not the present ones.

use std::collections::{HashMap, VecDeque};

use ackee_ecs::Entity;

use crate::interpolation::Pose;

/// How far back a shot may be judged.
pub const HISTORY_SECS: f64 = 0.25;

/// Where hittable entities were over the last [`HISTORY_SECS`], by server tick.
#[derive(Debug, Clone, Default)]
pub struct PoseHistory {
    max_ticks: u64,
    newest: Option<u64>,
    entities: HashMap<Entity, VecDeque<(u64, Pose)>>,
}

impl PoseHistory {
    /// A history for a server with `tick_secs` per tick.
    pub fn new(tick_secs: f64) -> Self {
        Self {
            max_ticks: (HISTORY_SECS / tick_secs.max(1e-6)).ceil() as u64,
            newest: None,
            entities: HashMap::new(),
        }
    }

    /// The most ticks a shot is rewound.
    pub fn max_ticks(&self) -> u64 {
        self.max_ticks
    }

    /// The newest tick recorded.
    pub fn newest(&self) -> Option<u64> {
        self.newest
    }

    /// Records where `poses` were at `tick` (after it was simulated). Samples older than
    /// the history are dropped, and so are entities that stopped being recorded.
    pub fn record(&mut self, tick: u64, poses: impl IntoIterator<Item = (Entity, Pose)>) {
        for (entity, pose) in poses {
            let samples = self.entities.entry(entity).or_default();
            if samples.back().is_some_and(|(t, _)| *t >= tick) {
                continue;
            }
            samples.push_back((tick, pose));
        }
        self.newest = Some(self.newest.map_or(tick, |n| n.max(tick)));
        let oldest = tick.saturating_sub(self.max_ticks);
        self.entities.retain(|_, samples| {
            // Keep one sample at or before the oldest tick, to interpolate from.
            while samples.len() > 1 && samples[1].0 <= oldest {
                samples.pop_front();
            }
            samples.back().is_some_and(|(t, _)| *t >= oldest)
        });
    }

    /// Moves every recorded pose by `-delta`: the server's world was rebased (Phase 55c), and
    /// a shot rewound past the rebase meets the hitboxes where they are in its coordinates.
    pub fn shift(&mut self, delta: ackee_core::math::Vec3) {
        for samples in self.entities.values_mut() {
            for (_, pose) in samples.iter_mut() {
                pose.translation -= delta;
            }
        }
    }

    /// Forgets an entity (despawned).
    pub fn remove(&mut self, entity: Entity) {
        self.entities.remove(&entity);
    }

    /// `wanted` (a client's view tick) held within the history: never in the future and
    /// never more than [`max_ticks`](Self::max_ticks) back from `now`.
    pub fn clamp_tick(&self, now: u64, wanted: f64) -> f64 {
        let oldest = now.saturating_sub(self.max_ticks) as f64;
        wanted.clamp(oldest, now as f64)
    }

    /// Where `entity` was at `tick` (fractional), blending the samples around it; the
    /// nearest sample outside them.
    pub fn pose_at(&self, entity: Entity, tick: f64) -> Option<Pose> {
        let samples = self.entities.get(&entity)?;
        let (first_tick, first) = *samples.front()?;
        let (last_tick, last) = *samples.back()?;
        if tick <= first_tick as f64 {
            return Some(first);
        }
        if tick >= last_tick as f64 {
            return Some(last);
        }
        let after = samples.iter().position(|(t, _)| *t as f64 >= tick)?;
        let (b_tick, b) = samples[after];
        let (a_tick, a) = samples[after - 1];
        let t = (tick - a_tick as f64) / (b_tick - a_tick) as f64;
        Some(a.lerp(&b, t as f32))
    }

    /// Every recorded entity's pose at `tick`.
    pub fn poses_at(&self, tick: f64) -> Vec<(Entity, Pose)> {
        let mut poses: Vec<(Entity, Pose)> = self
            .entities
            .keys()
            .filter_map(|e| Some((*e, self.pose_at(*e, tick)?)))
            .collect();
        poses.sort_by_key(|(e, _)| e.to_bits());
        poses
    }

    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::Vec3;

    fn at(x: f32) -> Pose {
        Pose {
            translation: Vec3::new(x, 0.0, 0.0),
            ..Pose::IDENTITY
        }
    }

    #[test]
    fn the_history_blends_between_ticks_and_forgets_the_old() {
        let mut history = PoseHistory::new(1.0 / 60.0);
        assert_eq!(history.max_ticks(), 15);
        let a = Entity::from_bits(1 << 32 | 1);
        let b = Entity::from_bits(1 << 32 | 2);
        for tick in 0..100u64 {
            let mut poses = vec![(a, at(tick as f32))];
            if tick < 50 {
                poses.push((b, at(-(tick as f32))));
            }
            history.record(tick, poses);
        }
        assert_eq!(history.newest(), Some(99));
        assert_eq!(history.len(), 1, "b stopped being recorded and aged out");
        let pose = history.pose_at(a, 90.25).unwrap();
        assert!((pose.translation.x - 90.25).abs() < 1e-4);
        assert_eq!(history.pose_at(a, 99.0).unwrap().translation.x, 99.0);
        assert_eq!(
            history.pose_at(a, 500.0).unwrap().translation.x,
            99.0,
            "the newest"
        );
        // The oldest kept is the last one at or before 99 - 15.
        assert_eq!(history.pose_at(a, 0.0).unwrap().translation.x, 84.0);
        assert!(history.pose_at(b, 90.0).is_none());

        assert_eq!(history.clamp_tick(99, 95.5), 95.5);
        assert_eq!(
            history.clamp_tick(99, 10.0),
            84.0,
            "no further back than the history"
        );
        assert_eq!(history.clamp_tick(99, 120.0), 99.0, "never the future");
        assert_eq!(history.poses_at(92.0).len(), 1);

        // An older tick than the newest is ignored; removal forgets.
        history.record(50, [(a, at(-1.0))]);
        assert_eq!(history.pose_at(a, 99.0).unwrap().translation.x, 99.0);
        history.remove(a);
        assert!(history.is_empty());
    }
}

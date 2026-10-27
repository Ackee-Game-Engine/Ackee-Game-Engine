//! Data channels (76d): one pooled emitter serving many small events -- impacts, footsteps,
//! splashes -- that gameplay writes, each channel with its own budget and distance culling.
//!
//! Gameplay writes an event (where, which way, how strong) to a channel by name; the engine
//! drains every channel once a frame. An event farther from the camera than the channel's
//! `cull_distance` is dropped at once. The rest are taken nearest first while the channel's
//! budget allows: at most `events_per_second` (a token bucket, so a burst can spend up to one
//! second's worth) and never more live particles than `max_particles`. Each event taken becomes
//! a burst of `particles_per_event` from the channel's one pooled emitter, so a thousand impacts
//! cost one emitter, not a thousand entities.
//!
//! Draining depends only on what was written, in the order it was written, the camera and the
//! time, so a replay drains the same events.

use serde::{Deserialize, Serialize};

/// A channel, as an effect declares it ([`crate::EffectDesc::channel`]): an entity of the scene
/// with that effect is the channel's pool, its first emitter the one every event bursts from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelDesc {
    pub name: String,
    /// Particles one event bursts.
    pub particles_per_event: u32,
    /// Events taken a second at most.
    pub events_per_second: f32,
    /// Live particles the pool keeps at most: an event that would pass it waits, and one still
    /// waiting at the end of the frame is dropped.
    pub max_particles: u32,
    /// Metres from the camera past which an event is dropped.
    pub cull_distance: f32,
}

impl Default for ChannelDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            particles_per_event: 6,
            events_per_second: 120.0,
            max_particles: 1024,
            cull_distance: 60.0,
        }
    }
}

/// One event written to a channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelEvent {
    pub position: [f32; 3],
    /// The surface's normal, or the way the event faces: the burst's velocity is pointed along
    /// it.
    pub normal: [f32; 3],
    /// Scales the burst's count, 0 to 1.
    pub strength: f32,
}

/// What a channel did, since it was made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChannelStats {
    pub written: u64,
    pub taken: u64,
    /// Dropped for distance.
    pub culled: u64,
    /// Dropped for the budget.
    pub over_budget: u64,
    /// Particles burst.
    pub particles: u64,
}

/// A channel at run time: what has been written this frame and what its budget has left.
#[derive(Debug, Clone, PartialEq)]
pub struct DataChannel {
    pub desc: ChannelDesc,
    pending: Vec<ChannelEvent>,
    /// Events the budget can still take.
    tokens: f32,
    pub stats: ChannelStats,
}

/// An event a drain took, and how many particles it bursts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burst {
    pub event: ChannelEvent,
    pub count: u32,
}

impl DataChannel {
    pub fn new(desc: ChannelDesc) -> Self {
        let tokens = desc.events_per_second.max(0.0);
        Self {
            desc,
            pending: Vec::new(),
            tokens,
            stats: ChannelStats::default(),
        }
    }

    /// Writes an event (gameplay's call; ABI 1.51's `fx_channel_write` once it lands).
    pub fn write(&mut self, event: ChannelEvent) {
        self.stats.written += 1;
        self.pending.push(event);
    }

    /// Events written and not yet drained.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Takes this frame's events: drops those past the cull distance from `camera`, refills the
    /// budget by `delta` seconds, then takes the nearest first (the earlier written first among
    /// equals) while the budget and the pool's room (`live` particles now) allow. The rest are
    /// dropped: an impact a frame late is an impact in the wrong place.
    pub fn drain(&mut self, camera: [f32; 3], delta: f32, live: u32) -> Vec<Burst> {
        let rate = self.desc.events_per_second.max(0.0);
        self.tokens = (self.tokens + rate * delta.max(0.0)).min(rate.max(1.0));
        let cull2 = self.desc.cull_distance * self.desc.cull_distance;
        let mut near: Vec<(f32, usize, ChannelEvent)> = Vec::new();
        for (i, event) in std::mem::take(&mut self.pending).into_iter().enumerate() {
            let d = [
                event.position[0] - camera[0],
                event.position[1] - camera[1],
                event.position[2] - camera[2],
            ];
            let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if d2 > cull2 {
                self.stats.culled += 1;
            } else {
                near.push((d2, i, event));
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut room = self.desc.max_particles.saturating_sub(live);
        let mut out = Vec::new();
        for (_, _, event) in near {
            let count = ((self.desc.particles_per_event as f32 * event.strength.clamp(0.0, 1.0))
                .round() as u32)
                .max(1);
            if self.tokens < 1.0 || count > room {
                self.stats.over_budget += 1;
                continue;
            }
            self.tokens -= 1.0;
            room -= count;
            self.stats.taken += 1;
            self.stats.particles += u64::from(count);
            out.push(Burst { event, count });
        }
        out
    }
}

/// The channels a world has, by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataChannels {
    pub channels: Vec<DataChannel>,
}

impl DataChannels {
    pub fn add(&mut self, desc: ChannelDesc) {
        if let Some(existing) = self.get_mut(&desc.name) {
            existing.desc = desc;
        } else {
            self.channels.push(DataChannel::new(desc));
        }
    }

    pub fn get(&self, name: &str) -> Option<&DataChannel> {
        self.channels.iter().find(|c| c.desc.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut DataChannel> {
        self.channels.iter_mut().find(|c| c.desc.name == name)
    }

    /// Writes an event to the channel named `name`: false when there is none.
    pub fn write(&mut self, name: &str, event: ChannelEvent) -> bool {
        match self.get_mut(name) {
            Some(channel) => {
                channel.write(event);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(x: f32) -> ChannelEvent {
        ChannelEvent {
            position: [x, 0.0, 0.0],
            normal: [0.0, 1.0, 0.0],
            strength: 1.0,
        }
    }

    #[test]
    fn far_events_are_culled_and_near_ones_go_first() {
        let mut channel = DataChannel::new(ChannelDesc {
            name: "impacts".into(),
            events_per_second: 2.0,
            cull_distance: 10.0,
            ..Default::default()
        });
        for x in [50.0, 5.0, 1.0, 3.0] {
            channel.write(event(x));
        }
        let taken = channel.drain([0.0; 3], 0.0, 0);
        let xs: Vec<f32> = taken.iter().map(|b| b.event.position[0]).collect();
        assert_eq!(xs, [1.0, 3.0]);
        assert_eq!(channel.stats.culled, 1);
        assert_eq!(channel.stats.over_budget, 1);
    }

    #[test]
    fn a_full_pool_takes_nothing() {
        let mut channel = DataChannel::new(ChannelDesc {
            max_particles: 10,
            particles_per_event: 6,
            ..Default::default()
        });
        channel.write(event(0.0));
        channel.write(event(0.0));
        assert_eq!(channel.drain([0.0; 3], 0.0, 0).len(), 1);
        channel.write(event(0.0));
        assert!(channel.drain([0.0; 3], 0.0, 10).is_empty());
    }
}

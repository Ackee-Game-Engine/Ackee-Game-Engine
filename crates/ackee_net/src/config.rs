//! Network settings: the `[net]` section of `ackee.toml`, as the runtime uses them.

use std::time::Duration;

/// How a networked game runs. A project sets these in `ackee.toml`:
///
/// ```toml
/// [net]
/// tick_rate = 60      # server simulation ticks per second (the fixed step)
/// snapshot_rate = 30  # snapshots per second sent to each client
/// port = 7777         # the server's UDP port
/// max_clients = 16
/// rejoin_grace = 30
/// host_migration = false
/// travel_timeout = 60
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetConfig {
    /// Server simulation ticks per second. The fixed update runs at this rate, so gameplay's
    /// `on_fixed_tick` and physics step once per tick on the server and on clients alike.
    pub tick_rate: u32,
    /// Snapshots per second sent to each client, at most `tick_rate`.
    pub snapshot_rate: u32,
    /// The UDP port a server listens on.
    pub port: u16,
    /// Clients a server accepts at once.
    pub max_clients: u32,
    /// How long a server keeps a dropped client's seat, its entities and its owner, for it to
    /// rejoin (Phase 61a); zero lets clients go at once.
    pub rejoin_grace: Duration,
    /// Whether players' microphones are opened for voice chat (Phase 61c). Voices from
    /// others are played either way; a game can feed its own samples without a microphone.
    pub voice_chat: bool,
    /// Whether the clients of a listen server carry the game on when its host leaves (Phase
    /// 61b): the one with the lowest id takes over and the others reconnect to it. Off unless
    /// a game asks, since its gameplay must cope with a new host (the old host's player goes
    /// as a departed client's does, and values only the old host knew start again).
    pub host_migration: bool,
    /// How long a client may take to load the scene the server tells it to, before the server
    /// lets it go.
    pub travel_timeout: Duration,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            tick_rate: 60,
            snapshot_rate: 30,
            port: 7777,
            max_clients: 16,
            rejoin_grace: Duration::from_secs(30),
            voice_chat: false,
            host_migration: false,
            travel_timeout: Duration::from_secs(60),
        }
    }
}

impl NetConfig {
    /// The highest tick rate a project may ask for.
    pub const MAX_TICK_RATE: u32 = 240;
    /// The most clients a server may be set to accept.
    pub const MAX_CLIENTS: u32 = 1024;

    /// The fixed step: one tick.
    pub fn tick_step(&self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.tick_rate.max(1)))
    }

    /// Time between two snapshots.
    pub fn snapshot_step(&self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.snapshot_rate.max(1)))
    }

    /// Ticks between two snapshots, at least one.
    pub fn ticks_per_snapshot(&self) -> u32 {
        (self.tick_rate / self.snapshot_rate.max(1)).max(1)
    }

    /// Checks the rates and limits, naming the first problem.
    pub fn validate(&self) -> Result<(), String> {
        if self.tick_rate == 0 || self.tick_rate > Self::MAX_TICK_RATE {
            return Err(format!(
                "[net] tick_rate must be between 1 and {}",
                Self::MAX_TICK_RATE
            ));
        }
        if self.snapshot_rate == 0 || self.snapshot_rate > self.tick_rate {
            return Err("[net] snapshot_rate must be between 1 and tick_rate".into());
        }
        if self.max_clients == 0 || self.max_clients > Self::MAX_CLIENTS {
            return Err(format!(
                "[net] max_clients must be between 1 and {}",
                Self::MAX_CLIENTS
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_roadmap_rates() {
        let config = NetConfig::default();
        assert_eq!(config.tick_rate, 60);
        assert_eq!(config.snapshot_rate, 30);
        assert_eq!(config.ticks_per_snapshot(), 2);
        assert_eq!(config.tick_step(), Duration::from_secs_f64(1.0 / 60.0));
        assert_eq!(config.snapshot_step(), Duration::from_secs_f64(1.0 / 30.0));
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn validation_names_the_problem() {
        let bad = |f: fn(&mut NetConfig)| {
            let mut config = NetConfig::default();
            f(&mut config);
            config.validate().unwrap_err()
        };
        assert!(bad(|c| c.tick_rate = 0).contains("tick_rate"));
        assert!(bad(|c| c.tick_rate = 1000).contains("tick_rate"));
        assert!(bad(|c| c.snapshot_rate = 61).contains("snapshot_rate"));
        assert!(bad(|c| c.snapshot_rate = 0).contains("snapshot_rate"));
        assert!(bad(|c| c.max_clients = 0).contains("max_clients"));
        let odd = NetConfig {
            tick_rate: 50,
            snapshot_rate: 20,
            ..NetConfig::default()
        };
        assert_eq!(odd.ticks_per_snapshot(), 2, "rounded down, never zero");
    }
}

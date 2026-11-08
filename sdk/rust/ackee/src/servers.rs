//! The dedicated server's controls (ABI 1.51, Phases 88c, 88d and 88e): replication groups,
//! dormancy, spectators, network replays and anti-cheat.
//!
//! Groups keep a replicated entity from the clients outside them (a team's markers, a room's
//! contents); a sleeping (dormant) entity costs nothing until it is flushed or woken; a
//! spectator sees everything. A server records its session as a spectator would be sent it and
//! saves it under the save directory; a world plays a recording back with seeking, for a
//! killcam or a replay after the match. Which fields go to whom is a property's flags:
//! `#[property(replicated, owner_only)]` (or `skip_owner`, `initial_only`).
//!
//! On an older host nothing is grouped, put to sleep, recorded or played, and nothing objected.

use ackee_script_api::*;

use crate::text::read_text;
use crate::{Context, Entity};

/// Where a network replay is ([`Context::net_replay_state`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplayState {
    /// The tick shown.
    pub tick: u64,
    /// The recording's first and last ticks.
    pub first: u64,
    pub last: u64,
    /// How many keyframes it has: the ticks a seek starts from.
    pub keyframes: u32,
    /// Whether it has played to its end.
    pub finished: bool,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 server calls.
    pub fn has_servers(&self) -> bool {
        self.api().abi_minor >= ACKEE_SERVERS_MINOR
    }

    /// Puts a replicated entity in replication groups (a mask of up to 64): it then goes only
    /// to clients that see one of them, and to its owner. 0 takes it out of every group. False
    /// for an entity that is not live and replicated, and on an older host.
    pub fn net_set_groups(&mut self, entity: Entity, groups: u64) -> bool {
        self.has_servers() && host_call!(self, net_set_groups, entity.0, groups)
    }

    /// The entity's replication groups; 0 for none and on an older host.
    pub fn net_groups(&self, entity: Entity) -> u64 {
        if !self.has_servers() {
            return 0;
        }
        host_call!(self, net_groups, entity.0)
    }

    /// The groups a joined client sees (server only). False on a client, for a client that has
    /// not joined, and on an older host.
    pub fn net_set_client_groups(&mut self, client: u32, groups: u64) -> bool {
        self.has_servers() && host_call!(self, net_set_client_groups, client, groups)
    }

    /// Puts a replicated entity to sleep or wakes it. False for an entity that is not live and
    /// replicated, and on an older host.
    pub fn net_set_dormant(&mut self, entity: Entity, dormant: bool) -> bool {
        self.has_servers() && host_call!(self, net_set_dormant, entity.0, dormant)
    }

    /// Sends a sleeping entity's values as they are now, then sleeps again. False for an entity
    /// that is not asleep, and on an older host.
    pub fn net_flush_dormancy(&mut self, entity: Entity) -> bool {
        self.has_servers() && host_call!(self, net_flush_dormancy, entity.0)
    }

    /// Lets every entity through to a joined client, a spectator (server only). False on a
    /// client, for a client that has not joined, and on an older host.
    pub fn net_set_spectator(&mut self, client: u32, on: bool) -> bool {
        self.has_servers() && host_call!(self, net_set_spectator, client, on)
    }

    /// Starts recording this server's session: `keyframe_ticks` between whole snapshots (0 for
    /// the default), keeping the last `window_ticks` (0 for everything). False on a client,
    /// while recording, and on an older host.
    pub fn net_record_start(&mut self, keyframe_ticks: u32, window_ticks: u32) -> bool {
        self.has_servers() && host_call!(self, net_record_start, keyframe_ticks, window_ticks)
    }

    /// Writes the recording to `path` under the save directory: the window, recording on, when
    /// one is kept; otherwise everything, and recording stops. False when not recording, for a
    /// path that leaves the save directory, a failed write, and on an older host.
    pub fn net_record_save(&mut self, path: &str) -> bool {
        self.has_servers() && host_call!(self, net_record_save, path.as_ptr().cast(), path.len())
    }

    /// Plays the recording at `path` under the save directory in this world, from its first
    /// tick. False for a file that is not a recording this build can play, while a session
    /// runs, and on an older host.
    pub fn net_replay_start(&mut self, path: &str) -> bool {
        self.has_servers() && host_call!(self, net_replay_start, path.as_ptr().cast(), path.len())
    }

    /// Moves the playing replay to `tick`. False with none playing and on an older host.
    pub fn net_replay_seek(&mut self, tick: u64) -> bool {
        self.has_servers() && host_call!(self, net_replay_seek, tick)
    }

    /// Ticks played per tick of real time: 1 is real time, 0 pauses.
    pub fn net_replay_set_speed(&mut self, speed: f32) {
        if self.has_servers() {
            host_call!(self, net_replay_set_speed, speed);
        }
    }

    /// Ends the replay and the session it plays through.
    pub fn net_replay_stop(&mut self) {
        if self.has_servers() {
            host_call!(self, net_replay_stop);
        }
    }

    /// Where the playing replay is; `None` with none playing and on an older host.
    pub fn net_replay_state(&self) -> Option<ReplayState> {
        if !self.has_servers() {
            return None;
        }
        let mut state = AckeeReplayState::default();
        host_call!(self, net_replay_state, &mut state).then_some(ReplayState {
            tick: state.tick,
            first: state.first,
            last: state.last,
            keyframes: state.keyframes,
            finished: state.finished,
        })
    }

    /// What the anti-cheat service last found wrong with this machine (why it was
    /// disconnected); `None` for nothing, without a service and on an older host.
    pub fn net_anti_cheat_violation(&self) -> Option<String> {
        if !self.has_servers() {
            return None;
        }
        let why = read_text(|buffer| {
            host_call!(
                self,
                net_anti_cheat_violation,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        });
        (!why.is_empty()).then_some(why)
    }
}

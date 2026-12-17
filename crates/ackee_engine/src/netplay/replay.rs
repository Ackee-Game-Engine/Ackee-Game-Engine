//! Network replays in a running game (Phase 88d): a server records what a spectator would be
//! sent, and a client world plays a recording back, with seeking, through the client path a
//! live server's messages take (`ackee_net::replay`).

use std::sync::{Arc, Mutex};

use ackee_ecs::World;
use ackee_net::replay::{
    DEFAULT_KEYFRAME_INTERVAL, NetRecording, REPLAY_CLIENT, ReplayFeed, ReplayHeader, ReplayPlayer,
    ReplayTransport,
};
use ackee_net::{Channel, NetConfig, RemoteClock};

use super::{ClientSession, ServerSession};

/// What a server keeps while it records.
#[derive(Debug)]
pub(super) struct NetRecorder {
    pub(super) recording: NetRecording,
    keyframe_interval: u64,
    last_keyframe: Option<u64>,
    /// Keep only the last this many ticks (a killcam's window); `None` keeps everything.
    window: Option<u64>,
    /// The level it records is gone: nothing more is taken.
    ended: bool,
}

impl NetRecorder {
    /// The server left the level: what is recorded stays as it is, for whoever asks for it.
    pub(super) fn end(&mut self) {
        self.ended = true;
    }

    pub(super) fn is_recording(&self) -> bool {
        !self.ended
    }

    /// Whether the next snapshot should be whole.
    pub(super) fn keyframe_due(&self, tick: u64) -> bool {
        self.last_keyframe
            .is_none_or(|last| tick.saturating_sub(last) >= self.keyframe_interval)
    }

    /// Records the recorder's snapshot of `tick`.
    pub(super) fn snapshot(&mut self, tick: u64, bytes: Vec<u8>, keyframe: bool) {
        self.recording
            .push(tick, Channel::UnreliableSequenced, bytes);
        if keyframe {
            self.last_keyframe = Some(tick);
            if let Some(window) = self.window
                && tick > window
            {
                self.recording.trim_before(tick - window);
            }
        }
    }

    pub(super) fn reliable(&mut self, tick: u64, channel: Channel, bytes: &[u8]) {
        if !self.ended {
            self.recording.push(tick, channel, bytes.to_vec());
        }
    }
}

/// How a server records (Phase 88d).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordSettings {
    /// Ticks between whole snapshots, where playback can start.
    pub keyframe_interval: u64,
    /// Keep only the last this many ticks, for a killcam; `None` keeps the whole session.
    pub window: Option<u64>,
}

impl Default for RecordSettings {
    fn default() -> Self {
        Self {
            keyframe_interval: DEFAULT_KEYFRAME_INTERVAL,
            window: None,
        }
    }
}

/// Starts recording a running server's session (Phase 88d): from the next snapshot on, what
/// a spectator would be sent, beginning with what a client joining now would be told
/// (the dynamic entities, owners, weather, scenes and breaks). `scene` names the level in the
/// recording.
pub fn start_recording(
    world: &mut World,
    settings: RecordSettings,
    scene: &str,
) -> Result<(), String> {
    let catch_up = super::catch_up_messages(world);
    let session = world
        .resource_mut::<ServerSession>()
        .ok_or("not a server")?;
    if session.recorder.is_some() {
        return Err("already recording".into());
    }
    let config = session.session.config().clone();
    let tick = session.session.tick();
    let mut recording = NetRecording::new(ReplayHeader {
        protocol: ackee_net::PROTOCOL_VERSION,
        schema_hash: session.session.schema_hash(),
        tick_rate: config.tick_rate,
        snapshot_rate: config.snapshot_rate,
        keyframe_interval: settings.keyframe_interval.max(1),
        scene: scene.to_owned(),
    });
    for bytes in catch_up {
        recording.push(tick, Channel::ReliableOrdered, bytes);
    }
    session.snapshots.add_client(REPLAY_CLIENT);
    session.snapshots.set_sees_everything(REPLAY_CLIENT, true);
    session.recorder = Some(NetRecorder {
        recording,
        keyframe_interval: settings.keyframe_interval.max(1),
        last_keyframe: None,
        window: settings.window,
        ended: false,
    });
    Ok(())
}

/// Stops recording and hands over what was recorded.
pub fn stop_recording(world: &mut World) -> Option<NetRecording> {
    let session = world.resource_mut::<ServerSession>()?;
    let recorder = session.recorder.take()?;
    session.snapshots.remove_client(REPLAY_CLIENT);
    Some(recorder.recording)
}

/// What a game saves of its recording (ABI 1.51's `net_record_save`): a copy of the window,
/// recording on, when the recorder keeps one (a killcam's); otherwise the whole recording,
/// which stops. `None` when not recording.
pub fn recording_to_save(world: &mut World) -> Option<NetRecording> {
    let windowed = world
        .resource::<ServerSession>()?
        .recorder
        .as_ref()?
        .window
        .is_some();
    if windowed {
        recording(world).cloned()
    } else {
        stop_recording(world)
    }
}

/// What has been recorded so far (a killcam takes a copy of its window).
pub fn recording(world: &World) -> Option<&NetRecording> {
    world
        .resource::<ServerSession>()?
        .recorder
        .as_ref()
        .map(|r| &r.recording)
}

/// A recording playing in a client world.
#[derive(Debug)]
pub struct NetReplay {
    player: ReplayPlayer,
    feed: Arc<Mutex<ReplayFeed>>,
    /// The tick shown, in ticks with a fraction.
    clock: f64,
    tick_rate: u32,
    /// Ticks played per tick of real time; 0 pauses.
    pub speed: f64,
}

/// Where a replay is.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayState {
    pub tick: u64,
    pub first: u64,
    pub last: u64,
    pub keyframes: Vec<u64>,
    pub finished: bool,
}

/// Plays `recording` in this world (Phase 88d): the same level must be loaded, and the build
/// must replicate what the recording's did. The world becomes a client of the recording, a
/// spectator that owns nothing, from its first tick; [`replay_seek`] moves it, and
/// [`NetReplay::speed`] sets the pace (1 is real time, 0 pauses).
pub fn start_replay(world: &mut World, recording: NetRecording) -> Result<(), String> {
    if recording.header.protocol != ackee_net::PROTOCOL_VERSION {
        return Err(format!(
            "the recording was made with session protocol {}; this build speaks {}",
            recording.header.protocol,
            ackee_net::PROTOCOL_VERSION
        ));
    }
    let first = recording.first_tick().ok_or("the recording is empty")?;
    let (transport, feed) = ReplayTransport::new(&recording.header, first);
    let tick_rate = recording.header.tick_rate;
    let expected = recording.header.schema_hash;
    super::start_client(world, transport)?;
    let hash = world
        .resource::<ClientSession>()
        .map_or(0, |session| session.schema_hash);
    if hash != expected {
        super::stop(world);
        return Err(format!(
            "the recording replicates other fields (schema {expected:016x}, this build {hash:016x})"
        ));
    }
    world.insert_resource(NetReplay {
        player: ReplayPlayer::new(Arc::new(recording)),
        feed,
        clock: first as f64,
        tick_rate,
        speed: 1.0,
    });
    Ok(())
}

/// Moves a playing replay to `tick`: on from what it shows, or back from the start (which
/// resets the client world first).
pub fn replay_seek(world: &mut World, tick: u64) -> Result<(), String> {
    let mut replay = world
        .remove_resource::<NetReplay>()
        .ok_or("no replay is playing")?;
    let plan = replay.player.seek(tick);
    if plan.reset
        && let Some(mut session) = world.remove_resource::<ClientSession>()
    {
        super::resync_client_world(world, &mut session);
        // The interpolation clock starts again from the snapshots that follow.
        let interval = world
            .resource::<NetConfig>()
            .map_or(2, NetConfig::ticks_per_snapshot);
        session.remote_clock = Some(RemoteClock::new(
            session.base_step.as_secs_f64(),
            interval.max(1),
        ));
        world.insert_resource(session);
    }
    {
        let mut feed = replay.feed.lock().unwrap_or_else(|e| e.into_inner());
        if plan.reset {
            feed.clear();
        }
        feed.push(plan.messages);
    }
    replay.clock = tick as f64;
    world.insert_resource(replay);
    Ok(())
}

/// Where the playing replay is.
pub fn replay_state(world: &World) -> Option<ReplayState> {
    let replay = world.resource::<NetReplay>()?;
    let recording = replay.player.recording();
    Some(ReplayState {
        tick: replay.player.tick().unwrap_or(0),
        first: recording.first_tick().unwrap_or(0),
        last: recording.last_tick().unwrap_or(0),
        keyframes: recording.keyframe_ticks(),
        finished: replay.player.finished(),
    })
}

/// A replay gameplay asked to start or stop (ABI 1.51's `net_replay_start` and
/// `net_replay_stop`), made at the end of the frame ([`apply_replay_request`]): a session
/// started or stopped inside a script's call would find the script host out of the world, so
/// its schema (the modules' functions) and its routers would be wrong.
#[derive(Debug)]
pub enum ReplayRequest {
    Start(NetRecording),
    Stop,
}

/// Asks for `recording` to play from the end of this frame; false while a session runs or a
/// request waits.
pub fn request_replay(world: &mut World, recording: NetRecording) -> bool {
    if world.resource::<ServerSession>().is_some()
        || world.resource::<ClientSession>().is_some()
        || world.resource::<ReplayRequest>().is_some()
    {
        return false;
    }
    world.insert_resource(ReplayRequest::Start(recording));
    true
}

/// Asks for the replay to stop at the end of this frame (or forgets one asked to start).
pub fn request_stop_replay(world: &mut World) {
    if matches!(
        world.resource::<ReplayRequest>(),
        Some(ReplayRequest::Start(_))
    ) {
        world.remove_resource::<ReplayRequest>();
    } else if world.resource::<NetReplay>().is_some() {
        world.insert_resource(ReplayRequest::Stop);
    }
}

/// Makes the replay request gameplay left, with the script host in the world (the engine's
/// `process_requests`, first).
pub fn apply_replay_request(world: &mut World) {
    match world.remove_resource::<ReplayRequest>() {
        Some(ReplayRequest::Start(recording)) => {
            if let Err(error) = start_replay(world, recording) {
                ackee_core::log::warn!(%error, "gameplay's replay did not start");
            }
        }
        Some(ReplayRequest::Stop) => stop_replay(world),
        None => {}
    }
}

/// Ends the replay and the client session it plays through.
pub fn stop_replay(world: &mut World) {
    if world.remove_resource::<NetReplay>().is_some() {
        super::stop(world);
    }
}

/// Before the client reads its transport: hands over what the replay's clock has reached.
pub(super) fn feed(world: &mut World, delta: f64) {
    let Some(replay) = world.resource_mut::<NetReplay>() else {
        return;
    };
    replay.clock += delta * f64::from(replay.tick_rate) * replay.speed.max(0.0);
    let messages = replay.player.advance_to(replay.clock.floor() as u64);
    if !messages.is_empty() {
        replay
            .feed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(messages);
    }
}

//! Network replays (Phase 88d): a server's message stream recorded as a spectator would
//! receive it, and played back into a client world, with seeking, for killcams, spectating and
//! match review.
//!
//! **Recording.** The server keeps a recorder: a client that is not connected, sees every
//! entity and acknowledges each snapshot as soon as it is built, so its stream is the one a
//! perfect connection would get. Every [`keyframe_interval`](ReplayHeader::keyframe_interval)
//! ticks its acknowledgement is forgotten and the next snapshot is whole (its baseline is 0):
//! a keyframe, from which playback can start. Reliable messages (spawns, despawns, owners,
//! scenes, weather) are recorded as they are sent to every client.
//!
//! **Playing.** [`ReplayTransport`] is a client transport that answers the hello with a
//! welcome and hands over recorded messages, so the client path that applies a live server's
//! messages applies a recording's; a [`ReplayPlayer`] decides which messages to hand over as
//! the playback clock moves and when seeking. Seeking forward jumps to the last keyframe before
//! the target, with the reliable messages before it; seeking back resets the client world
//! first ([`SeekPlan::reset`]).
//!
//! **Format** (`ACKNREP`, version 1): the magic, the header, then each message as a tick, a
//! channel and its bytes, all with varint lengths. [`NetRecording::decode`] checks every
//! length against what follows and refuses a newer version.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::snapshot::Despawn;
use crate::transport::{
    Channel, ConnectionState, DisconnectReason, PeerId, PeerStats, SendError, Transport,
    TransportEvent,
};
use crate::wire;

/// The first bytes of a recording.
pub const MAGIC: &[u8; 8] = b"ACKNREP\0";
/// The recording format this build writes and the newest it reads.
pub const FORMAT_VERSION: u32 = 1;
/// The id a replay's client is welcomed as: no live server gives it out.
pub const REPLAY_CLIENT: PeerId = PeerId(u64::MAX - 1);
/// Ticks between keyframes unless a game asks for others: two seconds at 60 ticks.
pub const DEFAULT_KEYFRAME_INTERVAL: u64 = 120;
/// The most messages one recording may hold, to bound what a file can make a reader allocate.
pub const MAX_MESSAGES: usize = 1 << 22;

/// What a recording was made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayHeader {
    /// The session protocol it was recorded with ([`crate::PROTOCOL_VERSION`]).
    pub protocol: u32,
    /// The hello hash of the build that recorded it: a client must replicate the same fields
    /// to play it.
    pub schema_hash: u64,
    pub tick_rate: u32,
    pub snapshot_rate: u32,
    /// Ticks between keyframes.
    pub keyframe_interval: u64,
    /// The scene the server played, as the game names it.
    pub scene: String,
}

/// One message from the server, as the recorder received it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayMessage {
    pub tick: u64,
    pub channel: Channel,
    pub bytes: Vec<u8>,
}

/// Why a recording could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayError {
    NotARecording,
    /// Written by a newer engine.
    Version(u32),
    Truncated,
    Invalid(&'static str),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotARecording => f.write_str("not a network recording"),
            Self::Version(v) => write!(
                f,
                "a network recording of format {v}; this build reads up to {FORMAT_VERSION}"
            ),
            Self::Truncated => f.write_str("the recording is cut short"),
            Self::Invalid(what) => write!(f, "the recording is invalid: {what}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// A recorded session: its header and the server's messages in the order they were sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetRecording {
    pub header: ReplayHeader,
    messages: Vec<ReplayMessage>,
    /// Message index of each keyframe (a whole snapshot), in order.
    keyframes: Vec<usize>,
}

/// A snapshot message's tick and baseline tick (0 for a whole snapshot); `None` for another
/// kind of message.
pub fn snapshot_ticks(bytes: &[u8]) -> Option<(u64, u64)> {
    use ackee_reflect::binary::BitReader;
    let mut reader = BitReader::new(bytes);
    match reader.read_bits(8).ok()? as u8 {
        wire::SNAPSHOT => {}
        wire::SNAPSHOT_FAR => {
            // The origin stamp: epoch, three f64s, since.
            reader.read_varint().ok()?;
            for _ in 0..3 {
                reader.read_f64().ok()?;
            }
            reader.read_varint().ok()?;
        }
        _ => return None,
    }
    let tick = reader.read_varint().ok()?;
    let baseline = reader.read_varint().ok()?;
    Some((tick, baseline))
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let group = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            out.push(group);
            break;
        }
        out.push(group | 0x80);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn varint(&mut self) -> Result<u64, ReplayError> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.bytes.get(self.at).ok_or(ReplayError::Truncated)?;
            self.at += 1;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(ReplayError::Invalid("a number runs on"))
    }

    fn bytes(&mut self) -> Result<&[u8], ReplayError> {
        let len = self.varint()?;
        let len = usize::try_from(len).map_err(|_| ReplayError::Truncated)?;
        let end = self.at.checked_add(len).ok_or(ReplayError::Truncated)?;
        let out = self.bytes.get(self.at..end).ok_or(ReplayError::Truncated)?;
        self.at = end;
        Ok(out)
    }

    fn u32(&mut self) -> Result<u32, ReplayError> {
        u32::try_from(self.varint()?).map_err(|_| ReplayError::Invalid("a number is too large"))
    }
}

impl NetRecording {
    pub fn new(header: ReplayHeader) -> Self {
        Self {
            header,
            messages: Vec::new(),
            keyframes: Vec::new(),
        }
    }

    /// Adds a message the server sent at `tick`. Ticks never go back; a whole snapshot is a
    /// keyframe.
    pub fn push(&mut self, tick: u64, channel: Channel, bytes: Vec<u8>) {
        let tick = tick.max(self.last_tick().unwrap_or(0));
        if matches!(snapshot_ticks(&bytes), Some((_, 0))) {
            self.keyframes.push(self.messages.len());
        }
        self.messages.push(ReplayMessage {
            tick,
            channel,
            bytes,
        });
    }

    pub fn messages(&self) -> &[ReplayMessage] {
        &self.messages
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn first_tick(&self) -> Option<u64> {
        self.messages.first().map(|m| m.tick)
    }

    pub fn last_tick(&self) -> Option<u64> {
        self.messages.last().map(|m| m.tick)
    }

    /// The ticks of the keyframes, in order.
    pub fn keyframe_ticks(&self) -> Vec<u64> {
        self.keyframes
            .iter()
            .map(|&i| self.messages[i].tick)
            .collect()
    }

    /// The index of the last keyframe at or before `tick`.
    fn keyframe_before(&self, tick: u64) -> Option<usize> {
        self.keyframes
            .iter()
            .rev()
            .copied()
            .find(|&i| self.messages[i].tick <= tick)
    }

    /// Keeps what playing from `tick` on needs and drops the rest (a killcam's rolling
    /// window): everything from the last keyframe at or before `tick`, and before it only the
    /// reliable messages, without the spawns of entities that were gone again by then.
    pub fn trim_before(&mut self, tick: u64) {
        let Some(keyframe) = self.keyframe_before(tick) else {
            return;
        };
        let gone: HashSet<u32> = self.messages[..keyframe]
            .iter()
            .filter_map(|m| Despawn::decode(&m.bytes)?.ok().map(|d| d.id.0))
            .collect();
        let mut kept = Vec::with_capacity(self.messages.len());
        for (index, message) in std::mem::take(&mut self.messages).into_iter().enumerate() {
            if index >= keyframe {
                kept.push(message);
                continue;
            }
            if !message.channel.is_reliable() {
                continue;
            }
            let spawn_or_despawn_of_gone = match wire::kind(&message.bytes) {
                Some(wire::DESPAWN) => true,
                Some(wire::SPAWN) => spawn_id(&message.bytes).is_some_and(|id| gone.contains(&id)),
                _ => false,
            };
            if !spawn_or_despawn_of_gone {
                kept.push(message);
            }
        }
        self.messages = kept;
        self.keyframes = self
            .messages
            .iter()
            .enumerate()
            .filter(|(_, m)| matches!(snapshot_ticks(&m.bytes), Some((_, 0))))
            .map(|(i, _)| i)
            .collect();
    }

    /// The recording as bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        write_varint(&mut out, u64::from(FORMAT_VERSION));
        write_varint(&mut out, u64::from(self.header.protocol));
        out.extend_from_slice(&self.header.schema_hash.to_le_bytes());
        write_varint(&mut out, u64::from(self.header.tick_rate));
        write_varint(&mut out, u64::from(self.header.snapshot_rate));
        write_varint(&mut out, self.header.keyframe_interval);
        write_varint(&mut out, self.header.scene.len() as u64);
        out.extend_from_slice(self.header.scene.as_bytes());
        write_varint(&mut out, self.messages.len() as u64);
        let mut last = 0;
        for message in &self.messages {
            write_varint(&mut out, message.tick - last);
            last = message.tick;
            out.push(message.channel.id());
            write_varint(&mut out, message.bytes.len() as u64);
            out.extend_from_slice(&message.bytes);
        }
        out
    }

    /// A recording [`encode`](Self::encode) wrote.
    pub fn decode(bytes: &[u8]) -> Result<Self, ReplayError> {
        if bytes.len() < MAGIC.len() || &bytes[..MAGIC.len()] != MAGIC {
            return Err(ReplayError::NotARecording);
        }
        let mut reader = Reader {
            bytes,
            at: MAGIC.len(),
        };
        let version = reader.u32()?;
        if version == 0 || version > FORMAT_VERSION {
            return Err(ReplayError::Version(version));
        }
        let protocol = reader.u32()?;
        let hash = bytes
            .get(reader.at..reader.at + 8)
            .ok_or(ReplayError::Truncated)?;
        let schema_hash = u64::from_le_bytes(hash.try_into().expect("eight bytes"));
        reader.at += 8;
        let tick_rate = reader.u32()?;
        let snapshot_rate = reader.u32()?;
        let keyframe_interval = reader.varint()?;
        let scene = String::from_utf8(reader.bytes()?.to_vec())
            .map_err(|_| ReplayError::Invalid("the scene is not UTF-8"))?;
        let count = reader.varint()?;
        // Each message takes at least three bytes.
        if count > MAX_MESSAGES as u64 || count as usize > bytes.len().saturating_sub(reader.at) {
            return Err(ReplayError::Invalid("too many messages"));
        }
        let mut recording = NetRecording::new(ReplayHeader {
            protocol,
            schema_hash,
            tick_rate,
            snapshot_rate,
            keyframe_interval,
            scene,
        });
        let mut tick = 0u64;
        for _ in 0..count {
            tick = tick
                .checked_add(reader.varint()?)
                .ok_or(ReplayError::Invalid("a tick overflows"))?;
            let channel = bytes
                .get(reader.at)
                .copied()
                .ok_or(ReplayError::Truncated)?;
            reader.at += 1;
            let channel = Channel::from_id(channel).ok_or(ReplayError::Invalid("a channel"))?;
            let message = reader.bytes()?;
            if message.is_empty() || message.len() > crate::MAX_MESSAGE_BYTES {
                return Err(ReplayError::Invalid("a message's length"));
            }
            recording.push(tick, channel, message.to_vec());
        }
        if reader.at != bytes.len() {
            return Err(ReplayError::Invalid("bytes after the last message"));
        }
        Ok(recording)
    }
}

/// The net id a spawn message names.
fn spawn_id(bytes: &[u8]) -> Option<u32> {
    use ackee_reflect::binary::BitReader;
    let mut reader = BitReader::new(bytes);
    if reader.read_bits(8).ok()? != u64::from(wire::SPAWN) {
        return None;
    }
    reader.read_varint().ok()?;
    u32::try_from(reader.read_varint().ok()?).ok()
}

/// What the client must do to show a recording at a tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeekPlan {
    /// Reset the client world first (despawn what the recording spawned, forget snapshots):
    /// the target is behind what it shows.
    pub reset: bool,
    /// The messages to hand over, in order.
    pub messages: Vec<ReplayMessage>,
}

/// Where playback of a recording is, and which messages each move hands over.
#[derive(Debug, Clone)]
pub struct ReplayPlayer {
    recording: Arc<NetRecording>,
    /// The next message not yet handed over.
    cursor: usize,
    /// The tick shown.
    tick: Option<u64>,
}

impl ReplayPlayer {
    pub fn new(recording: Arc<NetRecording>) -> Self {
        Self {
            recording,
            cursor: 0,
            tick: None,
        }
    }

    pub fn recording(&self) -> &NetRecording {
        &self.recording
    }

    /// The tick last played to.
    pub fn tick(&self) -> Option<u64> {
        self.tick
    }

    /// Whether every message has been handed over.
    pub fn finished(&self) -> bool {
        self.cursor >= self.recording.messages.len()
    }

    /// The messages up to `tick` not handed over yet, in order (playing on).
    pub fn advance_to(&mut self, tick: u64) -> Vec<ReplayMessage> {
        let messages = &self.recording.messages;
        let start = self.cursor;
        while self.cursor < messages.len() && messages[self.cursor].tick <= tick {
            self.cursor += 1;
        }
        self.tick = Some(self.tick.map_or(tick, |t| t.max(tick)));
        messages[start..self.cursor].to_vec()
    }

    /// What showing `tick` takes: forward, the reliable messages up to the last keyframe at
    /// or before it, then everything from that keyframe; backward, a reset and the same from
    /// the start of the recording.
    pub fn seek(&mut self, tick: u64) -> SeekPlan {
        let messages = &self.recording.messages;
        let reset = self.tick.is_some_and(|shown| tick < shown);
        let from = if reset { 0 } else { self.cursor };
        let keyframe = self.recording.keyframe_before(tick).filter(|&k| k >= from);
        let mut plan = Vec::new();
        let mut index = from;
        if let Some(keyframe) = keyframe {
            plan.extend(
                messages[from..keyframe]
                    .iter()
                    .filter(|m| m.channel.is_reliable())
                    .cloned(),
            );
            index = keyframe;
        }
        while index < messages.len() && messages[index].tick <= tick {
            plan.push(messages[index].clone());
            index += 1;
        }
        self.cursor = index;
        self.tick = Some(tick);
        SeekPlan {
            reset,
            messages: plan,
        }
    }
}

/// The messages a [`ReplayTransport`] has to hand over, shared with whatever feeds it.
#[derive(Debug, Default)]
pub struct ReplayFeed {
    queues: [VecDeque<Vec<u8>>; 4],
    welcome: Option<Vec<u8>>,
    connected_sent: bool,
    hello_seen: bool,
    closed: bool,
}

impl ReplayFeed {
    /// Queues messages for the client, each on its channel.
    pub fn push(&mut self, messages: impl IntoIterator<Item = ReplayMessage>) {
        for message in messages {
            self.queues[message.channel.id() as usize].push_back(message.bytes);
        }
    }

    /// Drops what is queued and not yet read (before a reset).
    pub fn clear(&mut self) {
        for queue in &mut self.queues {
            queue.clear();
        }
    }

    /// Messages queued and not yet read.
    pub fn pending(&self) -> usize {
        self.queues.iter().map(VecDeque::len).sum()
    }

    /// Ends the replay: the client sees the server leave.
    pub fn close(&mut self) {
        self.closed = true;
    }
}

/// A client transport that plays a recording (Phase 88d): it connects at once, answers the
/// hello with a welcome for [`REPLAY_CLIENT`] from the recording's header, and hands over what
/// its [`ReplayFeed`] holds. What the client sends goes nowhere.
#[derive(Debug, Clone)]
pub struct ReplayTransport {
    feed: Arc<Mutex<ReplayFeed>>,
}

impl ReplayTransport {
    /// A transport for `header`'s recording, welcomed at `tick`, and the feed that fills it.
    pub fn new(header: &ReplayHeader, tick: u64) -> (Self, Arc<Mutex<ReplayFeed>>) {
        let feed = Arc::new(Mutex::new(ReplayFeed {
            welcome: Some(crate::session::replay_welcome(
                REPLAY_CLIENT.0,
                tick,
                header.tick_rate,
                header.snapshot_rate,
            )),
            ..ReplayFeed::default()
        }));
        (Self { feed: feed.clone() }, feed)
    }

    fn feed(&self) -> std::sync::MutexGuard<'_, ReplayFeed> {
        self.feed.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Transport for ReplayTransport {
    fn update(&mut self, _delta: Duration) {}

    fn flush(&mut self) {}

    fn poll_event(&mut self) -> Option<TransportEvent> {
        let mut feed = self.feed();
        if feed.closed {
            feed.closed = false;
            feed.connected_sent = true;
            return Some(TransportEvent::Disconnected {
                peer: PeerId::SERVER,
                reason: DisconnectReason::Remote,
            });
        }
        if feed.connected_sent {
            return None;
        }
        feed.connected_sent = true;
        Some(TransportEvent::Connected(PeerId::SERVER))
    }

    fn state(&self) -> ConnectionState {
        ConnectionState::Connected
    }

    fn peers(&self) -> Vec<PeerId> {
        vec![PeerId::SERVER]
    }

    fn is_connected(&self, peer: PeerId) -> bool {
        peer == PeerId::SERVER
    }

    fn send(&mut self, _peer: PeerId, _channel: Channel, message: &[u8]) -> Result<(), SendError> {
        if wire::kind(message) == Some(wire::HELLO) {
            self.feed().hello_seen = true;
        }
        Ok(())
    }

    fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>> {
        if peer != PeerId::SERVER {
            return None;
        }
        let mut feed = self.feed();
        if channel == Channel::ReliableOrdered
            && feed.hello_seen
            && let Some(welcome) = feed.welcome.take()
        {
            return Some(welcome);
        }
        if feed.welcome.is_some() {
            // Nothing before the welcome.
            return None;
        }
        feed.queues[channel.id() as usize].pop_front()
    }

    fn disconnect(&mut self, _peer: PeerId) {}

    fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        (peer == PeerId::SERVER).then(PeerStats::default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::Vec3;
    use ackee_ecs::{Component, Entity, World};
    use ackee_reflect::{FieldDesc, FieldFlags, FieldMeta, PropertyValue, TypeDesc};

    use crate::registry::{ReplicationRegistry, ReplicationSource};
    use crate::snapshot::{ReplicatedEntity, SnapshotClient, Snapshotter, Spawn};
    use crate::{NetId, Owner, Replicated};

    #[derive(Debug, Clone)]
    struct Count(i32);
    impl Component for Count {}

    #[derive(Debug)]
    struct CountSource;

    impl ReplicationSource for CountSource {
        fn has(&self, world: &World, entity: Entity) -> bool {
            world.has::<Count>(entity)
        }
        fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
            Some(vec![PropertyValue::I32(world.get::<Count>(entity)?.0)])
        }
        fn write(
            &self,
            _: &mut World,
            _: Entity,
            _: usize,
            _: &PropertyValue,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    fn registry() -> ReplicationRegistry {
        let mut registry = ReplicationRegistry::new();
        registry.register(
            "Count",
            vec![FieldDesc {
                name: "n".into(),
                ty: TypeDesc::I32,
                offset: 0,
                meta: FieldMeta {
                    flags: FieldFlags::REPLICATED,
                    ..FieldMeta::default()
                },
            }],
            CountSource,
        );
        registry
    }

    fn header() -> ReplayHeader {
        ReplayHeader {
            protocol: crate::PROTOCOL_VERSION,
            schema_hash: 0xFEED,
            tick_rate: 60,
            snapshot_rate: 60,
            keyframe_interval: 10,
            scene: "level.ron".into(),
        }
    }

    /// Records 50 ticks of three counters (and a spawn at tick 5, gone at tick 20) the way a
    /// server's recorder does: sees everything, acknowledges at once, a keyframe every 10.
    fn record() -> NetRecording {
        let registry = registry();
        let world = World::new();
        let recorder = REPLAY_CLIENT;
        let mut snapshots = Snapshotter::new();
        snapshots.set_sees_everything(recorder, true);
        let mut recording = NetRecording::new(header());
        for tick in 1..=50u64 {
            if tick == 5 {
                let spawn = Spawn {
                    tick,
                    id: NetId(1 << 31),
                    owner: Owner::Server,
                    prefab: "prefabs/ball.ron".into(),
                    values: vec![(0, vec![PropertyValue::I32(-1)])],
                };
                recording.push(
                    tick,
                    Channel::ReliableOrdered,
                    spawn.encode(&registry, &world),
                );
            }
            if tick == 20 {
                let despawn = Despawn {
                    tick,
                    id: NetId(1 << 31),
                };
                recording.push(tick, Channel::ReliableOrdered, despawn.encode());
            }
            if tick % 10 == 1 {
                snapshots.forget_ack(recorder);
            }
            let entities: Vec<ReplicatedEntity> = (1..=3u32)
                .map(|id| {
                    ReplicatedEntity::new(
                        NetId(id),
                        Vec3::ZERO,
                        Replicated::default(),
                        vec![(0, vec![PropertyValue::I32((tick as i32) * id as i32)])],
                    )
                })
                .collect();
            snapshots.begin(&entities);
            let built = snapshots.build(recorder, tick, None, &entities, &registry, &world);
            snapshots.ack(recorder, tick);
            recording.push(tick, Channel::UnreliableSequenced, built.bytes);
        }
        recording
    }

    /// Applies messages to a client's snapshot state; the last values of entity 2.
    fn apply(client: &mut SnapshotClient, messages: &[ReplayMessage]) -> Option<i32> {
        let registry = registry();
        let world = World::new();
        for message in messages {
            if snapshot_ticks(&message.bytes).is_some() {
                client.decode(&message.bytes, &registry, &world).unwrap();
            }
        }
        match client.values(NetId(2))?.first()?.1.first()? {
            PropertyValue::I32(n) => Some(*n),
            _ => None,
        }
    }

    #[test]
    fn a_recording_round_trips_and_marks_its_keyframes() {
        let recording = record();
        assert_eq!(
            recording.keyframe_ticks(),
            vec![1, 11, 21, 31, 41],
            "a whole snapshot every ten ticks"
        );
        let bytes = recording.encode();
        let back = NetRecording::decode(&bytes).unwrap();
        assert_eq!(back, recording);
        assert_eq!(back.first_tick(), Some(1));
        assert_eq!(back.last_tick(), Some(50));
        // Cut short anywhere, it is refused, never misread.
        for cut in [0, 5, 9, 20, bytes.len() / 2, bytes.len() - 1] {
            assert!(NetRecording::decode(&bytes[..cut]).is_err(), "cut at {cut}");
        }
        let mut newer = bytes.clone();
        newer[8] = 2;
        assert_eq!(NetRecording::decode(&newer), Err(ReplayError::Version(2)));
    }

    #[test]
    fn playing_on_and_seeking_both_ways_show_the_recorded_values() {
        let recording = Arc::new(record());
        let mut player = ReplayPlayer::new(recording.clone());
        let mut client = SnapshotClient::new();
        assert_eq!(apply(&mut client, &player.advance_to(17)), Some(34));
        // Forward past two keyframes: only the reliable messages before the last one.
        let plan = player.seek(44);
        assert!(!plan.reset);
        assert!(
            plan.messages
                .iter()
                .all(|m| m.tick >= 41 || m.channel.is_reliable()),
            "nothing unreliable before the keyframe"
        );
        assert!(
            plan.messages
                .iter()
                .any(|m| wire::kind(&m.bytes) == Some(wire::DESPAWN))
        );
        assert_eq!(apply(&mut client, &plan.messages), Some(88));
        // Back: a reset, then from the start to the keyframe before the target.
        let plan = player.seek(23);
        assert!(plan.reset);
        let mut fresh = SnapshotClient::new();
        assert_eq!(apply(&mut fresh, &plan.messages), Some(46));
        assert!(
            plan.messages
                .iter()
                .any(|m| wire::kind(&m.bytes) == Some(wire::SPAWN))
        );
        // Then on to the end.
        assert_eq!(apply(&mut fresh, &player.advance_to(50)), Some(100));
        assert!(player.finished());
    }

    #[test]
    fn a_killcam_window_keeps_what_playing_it_needs() {
        let mut recording = record();
        recording.trim_before(35);
        assert_eq!(recording.first_tick(), Some(31));
        assert_eq!(recording.keyframe_ticks(), vec![31, 41]);
        assert!(
            recording
                .messages()
                .iter()
                .all(|m| m.tick >= 31 || m.channel.is_reliable())
        );
        // The ball was gone by tick 20, so neither its spawn nor its despawn is kept.
        assert!(
            !recording
                .messages()
                .iter()
                .any(|m| matches!(wire::kind(&m.bytes), Some(wire::SPAWN | wire::DESPAWN)))
        );
        let mut player = ReplayPlayer::new(Arc::new(recording));
        let mut client = SnapshotClient::new();
        assert_eq!(apply(&mut client, &player.seek(35).messages), Some(70));
    }

    #[test]
    fn the_transport_welcomes_the_client_and_hands_over_the_feed() {
        let (mut transport, feed) = ReplayTransport::new(&header(), 7);
        assert_eq!(
            transport.poll_event(),
            Some(TransportEvent::Connected(PeerId::SERVER))
        );
        feed.lock().unwrap().push([ReplayMessage {
            tick: 7,
            channel: Channel::UnreliableSequenced,
            bytes: vec![wire::SNAPSHOT, 1],
        }]);
        assert!(
            transport
                .receive(PeerId::SERVER, Channel::UnreliableSequenced)
                .is_none(),
            "nothing before the welcome"
        );
        transport
            .send(PeerId::SERVER, Channel::ReliableOrdered, &[wire::HELLO, 0])
            .unwrap();
        let welcome = transport
            .receive(PeerId::SERVER, Channel::ReliableOrdered)
            .unwrap();
        assert_eq!(wire::kind(&welcome), Some(wire::WELCOME));
        assert_eq!(
            transport.receive(PeerId::SERVER, Channel::UnreliableSequenced),
            Some(vec![wire::SNAPSHOT, 1])
        );
        feed.lock().unwrap().close();
        assert!(matches!(
            transport.poll_event(),
            Some(TransportEvent::Disconnected { .. })
        ));
    }
}

//! Voice chat in networked play (Phase 61c): what each player's microphone hears, encoded with
//! Opus (`ackee_voice`), sent to the server, routed to the other players, and played on their
//! machines, from where the speaker's character stands for proximity voice.
//!
//! [`VoiceChat`] is a resource every game has. It does nothing in standalone play or while a
//! recorded replay plays: voices are not part of the simulation, and they are not in game
//! reports. A client sends its packets to the server on the unreliable channel
//! ([`wire::VOICE`]); the server forwards each to the players its [`VoiceRouter`] says should
//! hear it (not back to the speaker, not to a player who muted them, and within the server's
//! [`VoiceChat::range`] for proximity voice) as [`wire::VOICE_FROM`] with the speaker's id. A
//! listen server's own player speaks as id 0 and hears like any client. Muting a player tells
//! the server ([`wire::VOICE_MUTE`]), so their voice stops being sent, not only played.
//!
//! The microphone is the system's default input, read on a thread of its own and resampled to
//! 48 kHz mono ([`Microphone`]), opened the first time voice runs when the project asks for it
//! (`[net] voice_chat = true`); a game or a test can hand in samples instead
//! ([`VoiceChat::feed`]). `ACKEE_NO_MICROPHONE` keeps the device closed regardless.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use ackee_audio::Audio;
use ackee_audio::spatial::{Listener, Rolloff, Spatial, mix};
use ackee_audio::stream::PcmStream;
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_net::transport::{Channel, PeerId};
use ackee_net::{NetRole, Owner, Replicated, wire};
pub use ackee_voice::{
    FRAME, SAMPLE_RATE, TalkMode, VoiceDecoder, VoiceEncoder, VoicePacket, VoiceRouter,
    VoiceSettings,
};

/// A speaker counts as talking this long after their last packet.
const TALKING_HOLD: f32 = 0.25;
/// The largest Opus frame a packet may carry: 160 kbit/s for 20 ms.
pub const MAX_VOICE_PAYLOAD: usize = 400;
/// The most of one client's packets a server forwards in a frame; the rest are dropped, so a
/// flooding client costs the others nothing.
const MAX_ROUTED_PER_FRAME: usize = 8;
/// The listen server's own player, as a speaker.
pub const HOST_SPEAKER: u32 = 0;

/// Where microphone samples come from.
pub trait VoiceCapture: Send + Sync + std::fmt::Debug {
    /// The samples captured since the last call, 48 kHz mono.
    fn read(&mut self) -> Vec<f32>;
}

/// One speaker this machine hears.
#[derive(Debug)]
struct Speaker {
    decoder: VoiceDecoder,
    stream: Option<PcmStream>,
    /// Seconds since their last packet.
    quiet: f32,
    /// Samples owed to the stream, the fraction carried to the next frame.
    owed: f64,
}

/// Counts, for diagnostics and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoiceStats {
    /// Packets this machine's microphone made.
    pub sent: u64,
    /// Packets heard from others.
    pub received: u64,
    /// On a server: packets forwarded to a listener, and packets dropped for flooding.
    pub routed: u64,
    pub dropped: u64,
}

/// Voice chat's state on this machine.
#[derive(Debug, Default)]
pub struct VoiceChat {
    /// When the microphone sends, at what bit rate.
    pub settings: VoiceSettings,
    /// Whether the push-to-talk button is held.
    pub push_to_talk: bool,
    /// The microphone is muted: nothing is sent.
    pub muted: bool,
    /// Proximity voice: speakers are heard only within this many metres of their character,
    /// fading with distance. On a server it decides who is sent a voice; on a client, how
    /// loud it is. `None`: everyone hears everyone, at full volume.
    pub range: Option<f32>,
    /// Voice chat is off altogether.
    pub disabled: bool,
    encoder: Option<VoiceEncoder>,
    capture: Option<Box<dyn VoiceCapture>>,
    /// Whether the system microphone was tried, so a machine without one is not asked every
    /// frame.
    tried_microphone: bool,
    fed: Vec<f32>,
    /// This machine's packets, for the server.
    pub(crate) outgoing: Vec<VoicePacket>,
    /// On a server: packets heard from clients, to forward.
    pub(crate) inbox: Vec<(u32, VoicePacket)>,
    speakers: BTreeMap<u32, Speaker>,
    muted_players: BTreeSet<u32>,
    /// Mutes the server has not been told of yet.
    pub(crate) mute_changes: Vec<(u32, bool)>,
    volumes: BTreeMap<u32, f32>,
    /// On a server: who hears whom.
    pub(crate) router: VoiceRouter,
    /// On a server: players who came back under another id, old id to new, so a mute that
    /// names the old one (sent before the client heard of the change) reaches the new.
    renamed: BTreeMap<u32, u32>,
    pub stats: VoiceStats,
}

impl VoiceChat {
    /// Hands the microphone over to `capture`.
    pub fn set_capture(&mut self, capture: Box<dyn VoiceCapture>) {
        self.capture = Some(capture);
        self.tried_microphone = true;
    }

    /// Feeds samples as if the microphone heard them (48 kHz mono), for a game's own source or
    /// a test. They are sent with the next frame's.
    pub fn feed(&mut self, samples: &[f32]) {
        self.fed.extend_from_slice(samples);
        self.tried_microphone = true;
    }

    /// Mutes or unmutes another player here: the server stops sending their voice.
    pub fn mute_player(&mut self, player: u32, muted: bool) {
        let changed = if muted {
            self.muted_players.insert(player)
        } else {
            self.muted_players.remove(&player)
        };
        if changed {
            self.mute_changes.push((player, muted));
            if muted && let Some(speaker) = self.speakers.get_mut(&player) {
                speaker.decoder = match VoiceDecoder::new() {
                    Ok(decoder) => decoder,
                    Err(_) => return,
                };
            }
        }
    }

    pub fn player_muted(&self, player: u32) -> bool {
        self.muted_players.contains(&player)
    }

    /// A player's volume here, 0 to 2.
    pub fn set_player_volume(&mut self, player: u32, volume: f32) {
        let volume = if volume.is_finite() {
            volume.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.volumes.insert(player, volume);
    }

    pub fn player_volume(&self, player: u32) -> f32 {
        self.volumes.get(&player).copied().unwrap_or(1.0)
    }

    /// Whether a player was heard in the last quarter of a second.
    pub fn talking(&self, player: u32) -> bool {
        self.speakers
            .get(&player)
            .is_some_and(|s| s.quiet < TALKING_HOLD)
    }

    /// Whether this machine's microphone is sending.
    pub fn sending(&self) -> bool {
        !self.muted && self.encoder.as_ref().is_some_and(VoiceEncoder::sending)
    }

    /// The players heard here, by id.
    pub fn speakers(&self) -> Vec<u32> {
        self.speakers.keys().copied().collect()
    }

    /// A packet heard from `speaker`.
    pub(crate) fn receive(&mut self, speaker: u32, packet: &VoicePacket) {
        if self.disabled || self.muted_players.contains(&speaker) {
            return;
        }
        self.stats.received += 1;
        let speaker = match self.speakers.entry(speaker) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let Ok(decoder) = VoiceDecoder::new() else {
                    return;
                };
                entry.insert(Speaker {
                    decoder,
                    stream: None,
                    quiet: 0.0,
                    owed: 0.0,
                })
            }
        };
        speaker.quiet = 0.0;
        speaker.decoder.push(packet);
    }

    /// A player left: their stream ends, and the server forgets their mutes.
    pub(crate) fn forget(&mut self, player: u32) {
        if let Some(speaker) = self.speakers.remove(&player)
            && let Some(stream) = speaker.stream
        {
            stream.stop();
        }
        self.router.forget(player);
        self.inbox.retain(|(speaker, _)| *speaker != player);
    }

    /// A player came back under a new id: what this machine held for them is theirs, and on
    /// a server so are their mutes and the mutes of them (Phase 61a).
    pub(crate) fn renumber(&mut self, old: u32, new: u32) {
        if old == new {
            return;
        }
        self.remap(|id| Some(if id == old { new } else { id }));
        self.router.rename(old, new);
        self.renamed.insert(old, new);
    }

    /// Gives every player this machine holds something for (a mute, a volume, a voice) the id
    /// `map` says, or forgets them where it says `None`: what a host migration does to ids.
    pub(crate) fn remap(&mut self, map: impl Fn(u32) -> Option<u32>) {
        for (id, speaker) in std::mem::take(&mut self.speakers) {
            match map(id) {
                Some(new) => {
                    self.speakers.insert(new, speaker);
                }
                None => {
                    if let Some(stream) = speaker.stream {
                        stream.stop();
                    }
                }
            }
        }
        self.muted_players = std::mem::take(&mut self.muted_players)
            .into_iter()
            .filter_map(&map)
            .collect();
        self.volumes = std::mem::take(&mut self.volumes)
            .into_iter()
            .filter_map(|(id, volume)| Some((map(id)?, volume)))
            .collect();
        self.mute_changes = std::mem::take(&mut self.mute_changes)
            .into_iter()
            .filter_map(|(id, muted)| Some((map(id)?, muted)))
            .collect();
    }

    /// Tells the server every player muted here, not only what changed: a client that is
    /// back after a lost connection or a host migration, whose server may know none of it
    /// (Phase 61a, 61b).
    pub(crate) fn resend_mutes(&mut self) {
        self.mute_changes = self.muted_players.iter().map(|&id| (id, true)).collect();
    }

    /// Forgets the renames this machine followed as a client: a new server's ids start again,
    /// and an old host's renames would send a mute to the wrong player.
    pub(crate) fn clear_renames(&mut self) {
        self.renamed.clear();
    }

    /// On a server: the id a player has now, following renames from the one a client named.
    fn current_id(&self, mut id: u32) -> u32 {
        // Each rename points to a later id, so the chain ends; the bound guards anyway.
        for _ in 0..self.renamed.len() {
            match self.renamed.get(&id) {
                Some(&next) => id = next,
                None => break,
            }
        }
        id
    }

    /// How `speaker` is heard here now: (gain, pan); `None` before their first packet plays.
    pub fn mix_of(&self, speaker: u32) -> Option<(f32, f32)> {
        self.speakers
            .get(&speaker)
            .and_then(|s| s.stream.as_ref())
            .map(PcmStream::mix)
    }

    /// The speaker's decoder's counts: (played, lost, dropped) frames.
    pub fn decoder_stats(&self, speaker: u32) -> Option<(u64, u64, u64)> {
        self.speakers
            .get(&speaker)
            .map(|s| (s.decoder.played, s.decoder.lost, s.decoder.dropped))
    }
}

/// Where a player's voice comes from: their character, the first entity they own.
pub(crate) fn speaker_position(world: &World, speaker: u32) -> Option<Vec3> {
    let owner = match speaker {
        HOST_SPEAKER => Owner::Server,
        id => Owner::Client(PeerId(u64::from(id))),
    };
    world
        .query_ref::<(Entity, &Replicated, &ackee_scene::Transform)>()
        .filter(|(_, replicated, _)| replicated.owner == owner)
        .min_by_key(|(entity, _, _)| entity.to_bits())
        .map(|(_, _, transform)| transform.translation)
}

/// Whether voice runs here: in networked play, with a local player, outside replays.
fn active(world: &World) -> bool {
    let role = world.resource::<NetRole>().copied().unwrap_or_default();
    matches!(role, NetRole::Client | NetRole::ListenServer)
        && world.resource::<crate::game::InputReplay>().is_none()
}

/// Once a frame, before the network sends: the microphone into packets, and every speaker's
/// voice into their stream, heard from where they stand.
pub fn update_voice(world: &mut World) {
    if world.resource::<VoiceChat>().is_none() {
        world.insert_resource(VoiceChat::default());
    }
    if !active(world) {
        return;
    }
    let dt = world
        .resource::<ackee_core::Time>()
        .map_or(0.0, ackee_core::Time::real_delta_secs);
    let listener = world.resource::<Audio>().map(Audio::listener);
    let microphone_wanted = world
        .resource::<ackee_net::NetConfig>()
        .is_some_and(|config| config.voice_chat);
    let mut voice = world
        .remove_resource::<VoiceChat>()
        .expect("inserted above");
    if voice.disabled {
        world.insert_resource(voice);
        return;
    }
    // The microphone.
    #[cfg(not(target_arch = "wasm32"))]
    if voice.capture.is_none() && !voice.tried_microphone && microphone_wanted {
        voice.tried_microphone = true;
        if Microphone::wanted() {
            voice.capture = Microphone::open().map(|m| Box::new(m) as Box<dyn VoiceCapture>);
        }
    }
    let mut samples = voice
        .capture
        .as_mut()
        .map(|capture| capture.read())
        .unwrap_or_default();
    samples.append(&mut voice.fed);
    if !samples.is_empty() {
        if voice.encoder.is_none() {
            voice.encoder = VoiceEncoder::new(voice.settings).ok();
        }
        let (settings, muted, held) = (voice.settings, voice.muted, voice.push_to_talk);
        if let Some(encoder) = voice.encoder.as_mut() {
            if encoder.settings() != settings {
                encoder.set_settings(settings);
            }
            encoder.set_muted(muted);
            encoder.set_push_to_talk(held);
            let packets = encoder.push(&samples);
            voice.stats.sent += packets.len() as u64;
            voice.outgoing.extend(packets);
        }
    }
    // The speakers.
    let positions: BTreeMap<u32, Option<Vec3>> = voice
        .speakers
        .keys()
        .map(|&id| (id, speaker_position(world, id)))
        .collect();
    if let Some(audio) = world.resource_mut::<Audio>() {
        let bus = ackee_audio::Bus::register("voice").unwrap_or(ackee_audio::Bus::Master);
        for speaker in voice.speakers.values_mut() {
            if speaker.stream.is_none() {
                speaker.stream = Some(audio.open_stream(bus));
            }
        }
    }
    let range = voice.range;
    let volumes = voice.volumes.clone();
    for (&id, speaker) in &mut voice.speakers {
        speaker.quiet += dt;
        speaker.owed += f64::from(dt) * f64::from(SAMPLE_RATE);
        let count = speaker.owed.floor();
        speaker.owed -= count;
        speaker.decoder.volume = volumes.get(&id).copied().unwrap_or(1.0);
        let pcm = speaker.decoder.pull(count as usize);
        let (gain, pan) = heard(listener, positions.get(&id).copied().flatten(), range);
        if let Some(stream) = &speaker.stream {
            stream.push(&pcm);
            stream.set_mix(gain, pan);
        }
    }
    world.insert_resource(voice);
}

/// How loud and where a speaker is heard: through the positional sounds' mix within range,
/// or full and centred.
fn heard(listener: Option<Listener>, at: Option<Vec3>, range: Option<f32>) -> (f32, f32) {
    match (listener, at, range) {
        (Some(listener), Some(at), Some(range)) => {
            let spatial = Spatial {
                min_distance: 2.0_f32.min(range),
                max_distance: range.max(0.01),
                rolloff: Rolloff::Linear,
            };
            let heard = mix(&listener, at, 1.0, &spatial);
            (heard.gain, heard.pan)
        }
        _ => (1.0, 0.0),
    }
}

/// A client's packet for the server.
pub(crate) fn encode_voice(packet: &VoicePacket) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + packet.payload.len());
    out.push(wire::VOICE);
    out.extend_from_slice(&packet.to_bytes());
    out
}

pub(crate) fn decode_voice(bytes: &[u8]) -> Option<VoicePacket> {
    let (&kind, rest) = bytes.split_first()?;
    (kind == wire::VOICE)
        .then(|| VoicePacket::from_bytes(rest))
        .flatten()
        .filter(|p| p.payload.len() <= MAX_VOICE_PAYLOAD)
}

/// A forwarded packet: its speaker, then the packet.
pub(crate) fn encode_voice_from(speaker: u32, packet: &VoicePacket) -> Vec<u8> {
    let mut out = Vec::with_capacity(7 + packet.payload.len());
    out.push(wire::VOICE_FROM);
    out.extend_from_slice(&speaker.to_le_bytes());
    out.extend_from_slice(&packet.to_bytes());
    out
}

pub(crate) fn decode_voice_from(bytes: &[u8]) -> Option<(u32, VoicePacket)> {
    let (&kind, rest) = bytes.split_first()?;
    let (speaker, rest) = rest.split_first_chunk::<4>()?;
    (kind == wire::VOICE_FROM)
        .then(|| VoicePacket::from_bytes(rest))
        .flatten()
        .map(|p| (u32::from_le_bytes(*speaker), p))
}

/// A listener's mute of a speaker.
pub(crate) fn encode_mute(speaker: u32, muted: bool) -> Vec<u8> {
    let mut out = vec![wire::VOICE_MUTE];
    out.extend_from_slice(&speaker.to_le_bytes());
    out.push(u8::from(muted));
    out
}

pub(crate) fn decode_mute(bytes: &[u8]) -> Option<(u32, bool)> {
    match bytes {
        [wire::VOICE_MUTE, a, b, c, d, m @ (0 | 1)] => {
            Some((u32::from_le_bytes([*a, *b, *c, *d]), *m == 1))
        }
        _ => None,
    }
}

/// On a server, as it reads a client's messages: a voice packet or a mute from them. Returns
/// whether the message was well formed.
pub(crate) fn server_accept(world: &mut World, peer: PeerId, bytes: &[u8]) -> bool {
    let listener = peer.0 as u32;
    let voice = match world.resource_mut::<VoiceChat>() {
        Some(voice) => voice,
        None => {
            world.insert_resource(VoiceChat::default());
            world.resource_mut::<VoiceChat>().expect("inserted above")
        }
    };
    match wire::kind(bytes) {
        Some(wire::VOICE) => match decode_voice(bytes) {
            Some(packet) => {
                let queued = voice.inbox.iter().filter(|(s, _)| *s == listener).count();
                if queued < MAX_ROUTED_PER_FRAME && !voice.disabled {
                    voice.inbox.push((listener, packet));
                } else {
                    voice.stats.dropped += 1;
                }
                true
            }
            None => false,
        },
        Some(wire::VOICE_MUTE) => match decode_mute(bytes) {
            Some((speaker, muted)) => {
                let speaker = voice.current_id(speaker);
                voice.router.set_muted(listener, speaker, muted);
                true
            }
            None => false,
        },
        _ => false,
    }
}

/// On a server, as it sends: every voice heard this frame, the host's own included, to the
/// players who should hear it.
pub(crate) fn server_send(
    world: &mut World,
    session: &mut ackee_net::NetServer,
    clients: &[PeerId],
) {
    let role = world.resource::<NetRole>().copied().unwrap_or_default();
    let host_plays = role == NetRole::ListenServer && active(world);
    let Some(mut voice) = world.remove_resource::<VoiceChat>() else {
        return;
    };
    let mut heard = std::mem::take(&mut voice.inbox);
    if host_plays {
        for (speaker, muted) in std::mem::take(&mut voice.mute_changes) {
            let speaker = voice.current_id(speaker);
            voice.router.set_muted(HOST_SPEAKER, speaker, muted);
        }
        heard.extend(
            std::mem::take(&mut voice.outgoing)
                .into_iter()
                .map(|p| (HOST_SPEAKER, p)),
        );
    } else {
        voice.outgoing.clear();
        voice.mute_changes.clear();
    }
    if heard.is_empty() || voice.disabled {
        world.insert_resource(voice);
        return;
    }
    let mut listeners: Vec<u32> = clients.iter().map(|p| p.0 as u32).collect();
    if host_plays {
        listeners.push(HOST_SPEAKER);
    }
    let placed: Vec<(u32, Option<[f32; 3]>)> = listeners
        .iter()
        .map(|&l| (l, speaker_position(world, l).map(|p| p.to_array())))
        .collect();
    for (speaker, packet) in heard {
        let to = match (voice.range, speaker_position(world, speaker)) {
            (Some(range), Some(at)) => {
                voice
                    .router
                    .route_within(speaker, at.to_array(), &placed, range)
            }
            _ => voice.router.route(speaker, &listeners),
        };
        let bytes = encode_voice_from(speaker, &packet);
        for listener in to {
            voice.stats.routed += 1;
            if listener == HOST_SPEAKER {
                voice.receive(speaker, &packet);
            } else if let Err(error) = session.transport_mut().send(
                PeerId(u64::from(listener)),
                Channel::Unreliable,
                &bytes,
            ) {
                ackee_core::log::debug!(%error, "could not forward a voice packet");
            }
        }
    }
    world.insert_resource(voice);
}

/// On a client, as it sends: its packets and its mutes, to the server.
pub(crate) fn client_send(world: &mut World, session: &mut ackee_net::NetClient) {
    let live = active(world);
    let Some(voice) = world.resource_mut::<VoiceChat>() else {
        return;
    };
    let packets = std::mem::take(&mut voice.outgoing);
    let mutes = std::mem::take(&mut voice.mute_changes);
    if !live || !session.is_joined() {
        return;
    }
    for (speaker, muted) in mutes {
        if let Err(error) = session.transport_mut().send(
            PeerId::SERVER,
            Channel::ReliableOrdered,
            &encode_mute(speaker, muted),
        ) {
            ackee_core::log::debug!(%error, "could not send a mute");
        }
    }
    for packet in packets {
        if let Err(error) = session.transport_mut().send(
            PeerId::SERVER,
            Channel::Unreliable,
            &encode_voice(&packet),
        ) {
            ackee_core::log::debug!(%error, "could not send a voice packet");
        }
    }
}

/// On a client: a voice the server forwarded. Returns whether it was well formed.
pub(crate) fn client_receive(world: &mut World, bytes: &[u8]) -> bool {
    let Some((speaker, packet)) = decode_voice_from(bytes) else {
        return false;
    };
    if !active(world) {
        return true;
    }
    if world.resource::<VoiceChat>().is_none() {
        world.insert_resource(VoiceChat::default());
    }
    if let Some(voice) = world.resource_mut::<VoiceChat>() {
        voice.receive(speaker, &packet);
    }
    true
}

/// The system's default microphone, read on a thread of its own (a device stream cannot move
/// between threads everywhere), downmixed and resampled to 48 kHz mono.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub struct Microphone {
    samples: Arc<Mutex<VecDeque<f32>>>,
    stop: std::sync::mpsc::Sender<()>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Microphone {
    /// Whether to open the microphone: `a.microphone`, which `ACKEE_NO_MICROPHONE` being set
    /// turns off (Phase 85b).
    fn wanted() -> bool {
        ackee_core::cvar::flag("a.microphone")
    }

    /// The default input device, if there is one.
    pub fn open() -> Option<Self> {
        let samples = Arc::new(Mutex::new(VecDeque::new()));
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (ready, started) = std::sync::mpsc::channel::<bool>();
        let queue = samples.clone();
        std::thread::Builder::new()
            .name("ackee microphone".into())
            .spawn(move || {
                let stream = open_input(queue);
                let _ = ready.send(stream.is_some());
                // Held until the microphone is dropped.
                let _ = stopped.recv();
                drop(stream);
            })
            .ok()?;
        match started.recv() {
            Ok(true) => Some(Self { samples, stop }),
            _ => None,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Microphone {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl VoiceCapture for Microphone {
    fn read(&mut self) -> Vec<f32> {
        self.samples
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
}

/// Downmixes and resamples a device's frames to 48 kHz mono, linearly.
#[cfg(not(target_arch = "wasm32"))]
struct Resampler {
    channels: usize,
    step: f64,
    phase: f64,
    last: f32,
}

#[cfg(not(target_arch = "wasm32"))]
impl Resampler {
    fn feed(&mut self, data: impl Iterator<Item = f32>, queue: &Mutex<VecDeque<f32>>) {
        let Ok(mut queue) = queue.lock() else {
            return;
        };
        let mut frame = Vec::with_capacity(self.channels);
        for sample in data {
            frame.push(sample);
            if frame.len() < self.channels {
                continue;
            }
            let mono = frame.iter().sum::<f32>() / self.channels as f32;
            frame.clear();
            while self.phase < 1.0 {
                queue.push_back(self.last + (mono - self.last) * self.phase as f32);
                self.phase += self.step;
            }
            self.phase -= 1.0;
            self.last = mono;
        }
        // A second at most, if nobody reads it.
        let over = queue.len().saturating_sub(SAMPLE_RATE as usize);
        queue.drain(..over);
    }
}

/// Without the audio devices (Phase 88a) there is no microphone.
#[cfg(all(not(target_arch = "wasm32"), not(feature = "audio-devices")))]
fn open_input(_queue: Arc<Mutex<VecDeque<f32>>>) -> Option<()> {
    None
}

/// Opens the default input device into `queue`.
#[cfg(all(not(target_arch = "wasm32"), feature = "audio-devices"))]
fn open_input(queue: Arc<Mutex<VecDeque<f32>>>) -> Option<cpal::Stream> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let device = cpal::default_host().default_input_device()?;
    let supported = device.default_input_config().ok()?;
    let mut resampler = Resampler {
        channels: usize::from(supported.channels()).max(1),
        step: f64::from(supported.sample_rate()) / f64::from(SAMPLE_RATE),
        phase: 0.0,
        last: 0.0,
    };
    let config = supported.config();
    let error = |error: cpal::Error| ackee_core::log::warn!(%error, "microphone error");
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| {
                resampler.feed(data.iter().copied(), &queue);
            },
            error,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _: &cpal::InputCallbackInfo| {
                resampler.feed(data.iter().map(|s| f32::from(*s) / 32768.0), &queue);
            },
            error,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            config,
            move |data: &[u16], _: &cpal::InputCallbackInfo| {
                resampler.feed(
                    data.iter().map(|s| (f32::from(*s) - 32768.0) / 32768.0),
                    &queue,
                );
            },
            error,
            None,
        ),
        _ => return None,
    }
    .ok()?;
    stream.play().ok()?;
    Some(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_messages_round_trip_and_reject_what_is_wrong() {
        let packet = VoicePacket {
            seq: 65_535,
            payload: vec![1, 2, 3],
        };
        assert_eq!(decode_voice(&encode_voice(&packet)), Some(packet.clone()));
        assert_eq!(
            decode_voice_from(&encode_voice_from(7, &packet)),
            Some((7, packet.clone()))
        );
        assert_eq!(decode_mute(&encode_mute(9, true)), Some((9, true)));
        assert_eq!(decode_mute(&[wire::VOICE_MUTE, 0, 0, 0, 0, 2]), None);
        assert_eq!(decode_voice(&[wire::VOICE, 0, 0]), None, "no frame");
        let mut big = encode_voice(&packet);
        big.resize(3 + MAX_VOICE_PAYLOAD + 1, 0);
        assert_eq!(decode_voice(&big), None);
        assert!(wire::acceptable_from_client(&encode_voice(&VoicePacket {
            seq: 0,
            payload: vec![0; MAX_VOICE_PAYLOAD]
        })));
        assert!(wire::acceptable_from_server(&encode_voice_from(
            1,
            &VoicePacket {
                seq: 0,
                payload: vec![0; MAX_VOICE_PAYLOAD]
            }
        )));
    }

    #[test]
    fn proximity_fades_to_silence_at_the_range() {
        let listener = Listener::default();
        let near = heard(Some(listener), Some(Vec3::new(0.0, 0.0, -1.0)), Some(20.0));
        let far = heard(Some(listener), Some(Vec3::new(0.0, 0.0, -30.0)), Some(20.0));
        assert!(near.0 > 0.9, "{near:?}");
        assert_eq!(far.0, 0.0);
        assert_eq!(heard(None, None, Some(20.0)), (1.0, 0.0));
        assert_eq!(
            heard(Some(listener), Some(Vec3::splat(100.0)), None),
            (1.0, 0.0),
            "everyone, everywhere"
        );
    }
}

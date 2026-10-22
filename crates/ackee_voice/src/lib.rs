//! Voice chat (Phase 61c): what a player says, from their microphone to the other players'
//! speakers.
//!
//! - **Frames.** Mono 48 kHz audio is cut into 20 ms frames and each is encoded with Opus
//!   (libopus, in its voice mode) into one [`VoicePacket`], numbered so a listener can put them
//!   back in order. Packets go over an unreliable channel: a late voice is worse than a lost one.
//! - **When to send.** [`TalkMode::VoiceActivity`] sends while the microphone is louder than a
//!   threshold, and for a short hangover after, so the ends of words are not clipped;
//!   [`TalkMode::PushToTalk`] sends while a button is held. A muted microphone sends nothing at
//!   all: muting stops the sending, not only the playing.
//! - **Hearing.** Each speaker has a [`VoiceDecoder`] with a jitter buffer: it waits until it
//!   holds [`PLAYOUT_FRAMES`] frames, plays them in order, conceals a lost frame with Opus's
//!   packet-loss concealment, drops late and repeated ones, and starts waiting again when the
//!   speaker stops. A sound of a speaker's voice is then played where the engine puts it: on
//!   the speaker's character for proximity voice.
//! - **Routing.** The server forwards each packet to the players who should hear it
//!   ([`VoiceRouter`]): not back to the speaker, and not to a player who muted them, so a muted
//!   player's voice is not sent to the one who muted them.
//!
//! Voice is outside game reports and replays: what players say is not part of the simulation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, PoisonError};

/// Samples a second.
pub const SAMPLE_RATE: u32 = 48_000;
/// Samples in a frame: 20 ms.
pub const FRAME: usize = 960;
/// Seconds in a frame.
pub const FRAME_SECONDS: f32 = FRAME as f32 / SAMPLE_RATE as f32;
/// Frames a listener holds before it starts to play a speaker: the jitter it absorbs.
pub const PLAYOUT_FRAMES: usize = 2;
/// The longest a frame of speech takes from a microphone to a speaker on a loopback, in
/// seconds: the frame itself, the jitter buffer, and Opus's look-ahead, with a frame to spare.
pub const LOOPBACK_LATENCY: f32 = FRAME_SECONDS * (PLAYOUT_FRAMES as f32 + 2.0);
/// Lost frames concealed in a row before a listener gives up on a speaker and waits again.
const MAX_CONCEALED: u32 = 5;

/// The value inside a lock that only `&mut` reaches.
fn exclusive<T>(lock: &mut Mutex<T>) -> &mut T {
    lock.get_mut().unwrap_or_else(PoisonError::into_inner)
}

/// When a microphone sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TalkMode {
    /// While the voice is louder than the threshold, and for the hangover after.
    #[default]
    VoiceActivity,
    /// While the push-to-talk button is held.
    PushToTalk,
    /// Never.
    Off,
}

/// How a player's voice is sent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceSettings {
    pub mode: TalkMode,
    /// Voice activity's threshold, in dB below full scale.
    pub threshold_db: f32,
    /// Seconds voice activity keeps sending after the voice drops under the threshold.
    pub hangover: f32,
    /// Opus's bit rate, bits a second.
    pub bitrate: i32,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            mode: TalkMode::VoiceActivity,
            threshold_db: -45.0,
            hangover: 0.3,
            bitrate: 24_000,
        }
    }
}

/// One encoded 20 ms frame, numbered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoicePacket {
    pub seq: u16,
    pub payload: Vec<u8>,
}

impl VoicePacket {
    /// The packet on the wire: its number, little-endian, then the Opus frame.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + self.payload.len());
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (seq, payload) = bytes.split_first_chunk::<2>()?;
        (!payload.is_empty()).then(|| Self {
            seq: u16::from_le_bytes(*seq),
            payload: payload.to_vec(),
        })
    }
}

/// A frame's loudness in dB below full scale (RMS); silence is -120.
pub fn level_db(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return -120.0;
    }
    let mean = frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32;
    if mean <= 0.0 {
        -120.0
    } else {
        (10.0 * mean.log10()).max(-120.0)
    }
}

/// Decides, frame by frame, whether a voice is speaking: louder than the threshold, or within
/// the hangover after it was.
#[derive(Debug, Clone)]
pub struct VoiceActivity {
    threshold_db: f32,
    hangover_frames: u32,
    remaining: u32,
}

impl VoiceActivity {
    pub fn new(threshold_db: f32, hangover: f32) -> Self {
        Self {
            threshold_db,
            hangover_frames: (hangover / FRAME_SECONDS).round().max(0.0) as u32,
            remaining: 0,
        }
    }

    pub fn speaking(&mut self, frame: &[f32]) -> bool {
        if level_db(frame) >= self.threshold_db {
            self.remaining = self.hangover_frames + 1;
        }
        if self.remaining > 0 {
            self.remaining -= 1;
            true
        } else {
            false
        }
    }
}

/// A player's microphone into packets.
pub struct VoiceEncoder {
    /// Behind a lock only so a game can hold it in a shared resource: Opus's state is `Send`
    /// and not `Sync`. It is only reached through `&mut self`, so it is never locked.
    encoder: Mutex<opus::Encoder>,
    settings: VoiceSettings,
    activity: VoiceActivity,
    pending: Vec<f32>,
    seq: u16,
    muted: bool,
    held: bool,
    sending: bool,
}

impl std::fmt::Debug for VoiceEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceEncoder")
            .field("settings", &self.settings)
            .field("seq", &self.seq)
            .field("muted", &self.muted)
            .field("sending", &self.sending)
            .finish_non_exhaustive()
    }
}

impl VoiceEncoder {
    pub fn new(settings: VoiceSettings) -> Result<Self, String> {
        let mut encoder =
            opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Voip)
                .map_err(|e| format!("cannot start an Opus encoder: {e}"))?;
        encoder
            .set_bitrate(opus::Bitrate::Bits(settings.bitrate.clamp(6_000, 128_000)))
            .map_err(|e| format!("cannot set Opus's bit rate: {e}"))?;
        // Each packet can carry a coarse copy of the one before, which a listener that lost
        // that one decodes instead.
        let _ = encoder.set_inband_fec(true);
        let _ = encoder.set_packet_loss_perc(10);
        Ok(Self {
            encoder: Mutex::new(encoder),
            activity: VoiceActivity::new(settings.threshold_db, settings.hangover),
            settings,
            pending: Vec::with_capacity(FRAME * 2),
            seq: 0,
            muted: false,
            held: false,
            sending: false,
        })
    }

    pub fn settings(&self) -> VoiceSettings {
        self.settings
    }

    /// Changes how the microphone sends; the encoder keeps its numbering.
    pub fn set_settings(&mut self, settings: VoiceSettings) {
        if settings.bitrate != self.settings.bitrate {
            let _ = exclusive(&mut self.encoder)
                .set_bitrate(opus::Bitrate::Bits(settings.bitrate.clamp(6_000, 128_000)));
        }
        self.activity = VoiceActivity::new(settings.threshold_db, settings.hangover);
        self.settings = settings;
    }

    /// Whether the push-to-talk button is held.
    pub fn set_push_to_talk(&mut self, held: bool) {
        self.held = held;
    }

    /// Mutes the microphone: nothing is encoded or sent until it is unmuted.
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if muted {
            self.pending.clear();
        }
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Whether the last frame was sent.
    pub fn sending(&self) -> bool {
        self.sending
    }

    /// Feeds microphone samples (48 kHz mono, -1 to 1); returns the packets to send.
    pub fn push(&mut self, samples: &[f32]) -> Vec<VoicePacket> {
        if self.muted || self.settings.mode == TalkMode::Off {
            self.sending = false;
            return Vec::new();
        }
        self.pending.extend_from_slice(samples);
        let mut packets = Vec::new();
        while self.pending.len() >= FRAME {
            let frame: Vec<f32> = self.pending.drain(..FRAME).collect();
            let speaking = self.activity.speaking(&frame);
            let send = match self.settings.mode {
                TalkMode::VoiceActivity => speaking,
                TalkMode::PushToTalk => self.held,
                TalkMode::Off => false,
            };
            self.sending = send;
            if !send {
                continue;
            }
            let mut out = vec![0u8; 1275];
            match exclusive(&mut self.encoder).encode_float(&frame, &mut out) {
                Ok(length) => {
                    out.truncate(length);
                    packets.push(VoicePacket {
                        seq: self.seq,
                        payload: out,
                    });
                    self.seq = self.seq.wrapping_add(1);
                }
                Err(_) => continue,
            }
        }
        packets
    }
}

/// One speaker's packets into audio, through a jitter buffer.
pub struct VoiceDecoder {
    /// Behind a lock for the same reason as the encoder's.
    decoder: Mutex<opus::Decoder>,
    /// Packets waiting, by their number unwrapped past 65,535.
    waiting: BTreeMap<u64, Vec<u8>>,
    /// The number of the next frame to play, while playing.
    next: Option<u64>,
    /// The last number seen, unwrapped: what the next one is unwrapped against.
    last: Option<u64>,
    out: VecDeque<f32>,
    concealed: u32,
    /// The speaker's volume, 0 to 2.
    pub volume: f32,
    /// Frames played, concealed and dropped as late or repeated, for diagnostics.
    pub played: u64,
    pub lost: u64,
    pub dropped: u64,
}

impl std::fmt::Debug for VoiceDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceDecoder")
            .field("waiting", &self.waiting.len())
            .field("next", &self.next)
            .field("volume", &self.volume)
            .finish_non_exhaustive()
    }
}

impl VoiceDecoder {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            decoder: Mutex::new(
                opus::Decoder::new(SAMPLE_RATE, opus::Channels::Mono)
                    .map_err(|e| format!("cannot start an Opus decoder: {e}"))?,
            ),
            waiting: BTreeMap::new(),
            next: None,
            last: None,
            out: VecDeque::new(),
            concealed: 0,
            volume: 1.0,
            played: 0,
            lost: 0,
            dropped: 0,
        })
    }

    /// Unwraps a 16-bit number against the last one seen: the nearest of its possible values.
    fn unwrap(&mut self, seq: u16) -> u64 {
        let value = match self.last {
            None => u64::from(seq) + (1 << 16),
            Some(last) => {
                let base = last & !0xFFFF;
                let candidates = [base.wrapping_sub(1 << 16), base, base + (1 << 16)];
                candidates
                    .into_iter()
                    .map(|b| b + u64::from(seq))
                    .min_by_key(|v| v.abs_diff(last))
                    .expect("three candidates")
            }
        };
        if self.last.is_none_or(|last| value > last) {
            self.last = Some(value);
        }
        value
    }

    /// A packet arrived.
    pub fn push(&mut self, packet: &VoicePacket) {
        let number = self.unwrap(packet.seq);
        if self.next.is_some_and(|next| number < next) || self.waiting.contains_key(&number) {
            self.dropped += 1;
            return;
        }
        self.waiting.insert(number, packet.payload.clone());
    }

    /// Whether the speaker is being played (not waiting for frames).
    pub fn playing(&self) -> bool {
        self.next.is_some()
    }

    /// The next `count` samples of the speaker's voice, silence where there is none.
    pub fn pull(&mut self, count: usize) -> Vec<f32> {
        while self.out.len() < count {
            self.frame();
        }
        let volume = self.volume.clamp(0.0, 2.0);
        self.out.drain(..count).map(|s| s * volume).collect()
    }

    /// Decodes one frame into the output.
    fn frame(&mut self) {
        let mut pcm = vec![0.0f32; FRAME];
        let Some(next) = self.next else {
            // Waiting: start once enough is held.
            if self.waiting.len() >= PLAYOUT_FRAMES {
                self.next = self.waiting.keys().next().copied();
                self.concealed = 0;
                return;
            }
            self.out.extend(pcm);
            return;
        };
        if let Some(payload) = self.waiting.remove(&next) {
            if exclusive(&mut self.decoder)
                .decode_float(&payload, &mut pcm, false)
                .is_ok()
            {
                self.played += 1;
            }
            self.concealed = 0;
        } else if self.waiting.is_empty() || self.concealed >= MAX_CONCEALED {
            // The speaker stopped, or too much is lost: wait again.
            self.next = None;
            self.out.extend(pcm);
            return;
        } else {
            // Lost: the next packet's coarse copy of it if that is here, else Opus's guess.
            let decoded = match self.waiting.get(&(next + 1)) {
                Some(following) => {
                    exclusive(&mut self.decoder).decode_float(following, &mut pcm, true)
                }
                None => exclusive(&mut self.decoder).decode_float(&[], &mut pcm, false),
            };
            if decoded.is_err() {
                pcm.fill(0.0);
            }
            self.lost += 1;
            self.concealed += 1;
        }
        self.next = Some(next + 1);
        self.out.extend(pcm);
    }
}

/// Who hears whom, on the server: every player but the speaker, less those who muted them,
/// and within range for proximity voice.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VoiceRouter {
    /// (listener, speaker) pairs: the listener muted the speaker.
    mutes: BTreeSet<(u32, u32)>,
}

impl VoiceRouter {
    /// A listener mutes (or unmutes) a speaker: the speaker's voice is no longer sent to them.
    pub fn set_muted(&mut self, listener: u32, speaker: u32, muted: bool) {
        if muted {
            self.mutes.insert((listener, speaker));
        } else {
            self.mutes.remove(&(listener, speaker));
        }
    }

    pub fn muted(&self, listener: u32, speaker: u32) -> bool {
        self.mutes.contains(&(listener, speaker))
    }

    /// Forgets a player who left: their mutes, and the mutes of them.
    pub fn forget(&mut self, player: u32) {
        self.mutes.retain(|(l, s)| *l != player && *s != player);
    }

    /// A player is known by another id now (a rejoin, a host migration): their mutes and the
    /// mutes of them stay theirs.
    pub fn rename(&mut self, old: u32, new: u32) {
        if old == new {
            return;
        }
        let renamed = |id: u32| if id == old { new } else { id };
        self.mutes = std::mem::take(&mut self.mutes)
            .into_iter()
            .map(|(l, s)| (renamed(l), renamed(s)))
            .filter(|(l, s)| l != s)
            .collect();
    }

    /// The listeners a speaker's packet goes to.
    pub fn route(&self, speaker: u32, listeners: &[u32]) -> Vec<u32> {
        listeners
            .iter()
            .copied()
            .filter(|&l| l != speaker && !self.muted(l, speaker))
            .collect()
    }

    /// As [`VoiceRouter::route`], only to listeners within `range` metres of the speaker
    /// (proximity voice); a listener whose position is unknown hears them.
    pub fn route_within(
        &self,
        speaker: u32,
        at: [f32; 3],
        listeners: &[(u32, Option<[f32; 3]>)],
        range: f32,
    ) -> Vec<u32> {
        listeners
            .iter()
            .filter(|(_, place)| {
                place.is_none_or(|p| {
                    let d = [p[0] - at[0], p[1] - at[1], p[2] - at[2]];
                    d[0] * d[0] + d[1] * d[1] + d[2] * d[2] <= range * range
                })
            })
            .map(|(l, _)| *l)
            .filter(|&l| l != speaker && !self.muted(l, speaker))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice-like test signal: a 220 Hz tone with an envelope.
    fn tone(samples: usize, amplitude: f32) -> Vec<f32> {
        (0..samples)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                amplitude * (std::f32::consts::TAU * 220.0 * t).sin()
            })
            .collect()
    }

    #[test]
    fn packets_round_trip_on_the_wire() {
        let packet = VoicePacket {
            seq: 65_534,
            payload: vec![1, 2, 3],
        };
        assert_eq!(VoicePacket::from_bytes(&packet.to_bytes()), Some(packet));
        assert_eq!(VoicePacket::from_bytes(&[1, 0]), None);
    }

    #[test]
    fn a_loopback_round_trip_is_within_the_latency_stated() {
        let mut encoder = VoiceEncoder::new(VoiceSettings::default()).unwrap();
        let mut decoder = VoiceDecoder::new().unwrap();
        // Silence, then a burst of voice starting at a known sample, fed and played a frame
        // at a time as an audio callback would.
        let start = FRAME * 10;
        let mut mic = vec![0.0f32; start];
        mic.extend(tone(FRAME * 30, 0.5));
        let mut heard = Vec::new();
        for frame in mic.chunks(FRAME) {
            for packet in encoder.push(frame) {
                let wire = packet.to_bytes();
                decoder.push(&VoicePacket::from_bytes(&wire).unwrap());
            }
            heard.extend(decoder.pull(FRAME));
        }
        let first = heard
            .iter()
            .position(|s| s.abs() > 0.05)
            .expect("the voice is heard");
        let latency = (first - start) as f32 / SAMPLE_RATE as f32;
        assert!(
            latency <= LOOPBACK_LATENCY,
            "{latency} s against {LOOPBACK_LATENCY} s"
        );
        // And it is the voice, not noise: about as loud as it went in.
        let level = level_db(&heard[first + FRAME * 5..first + FRAME * 15]);
        assert!(
            (level - level_db(&tone(FRAME * 10, 0.5))).abs() < 3.0,
            "{level} dB"
        );
    }

    #[test]
    fn voice_activity_sends_speech_and_its_hangover_but_not_silence() {
        let mut encoder = VoiceEncoder::new(VoiceSettings::default()).unwrap();
        assert!(encoder.push(&vec![0.0; FRAME * 10]).is_empty(), "silence");
        assert!(
            encoder.push(&tone(FRAME * 5, 0.0005)).is_empty(),
            "below the threshold"
        );
        assert_eq!(encoder.push(&tone(FRAME * 5, 0.3)).len(), 5);
        // The hangover: 0.3 s is 15 frames after the voice drops.
        assert_eq!(encoder.push(&vec![0.0; FRAME * 20]).len(), 15);
    }

    #[test]
    fn push_to_talk_sends_while_held() {
        let mut encoder = VoiceEncoder::new(VoiceSettings {
            mode: TalkMode::PushToTalk,
            ..Default::default()
        })
        .unwrap();
        assert!(encoder.push(&tone(FRAME * 3, 0.3)).is_empty());
        encoder.set_push_to_talk(true);
        assert_eq!(encoder.push(&vec![0.0; FRAME * 3]).len(), 3, "even silence");
        encoder.set_push_to_talk(false);
        assert!(encoder.push(&tone(FRAME * 3, 0.3)).is_empty());
    }

    #[test]
    fn mute_stops_sending_not_only_playing() {
        // The microphone's own mute: nothing leaves.
        let mut encoder = VoiceEncoder::new(VoiceSettings::default()).unwrap();
        encoder.set_muted(true);
        assert!(encoder.push(&tone(FRAME * 10, 0.5)).is_empty());
        assert!(!encoder.sending());
        encoder.set_muted(false);
        assert_eq!(encoder.push(&tone(FRAME * 2, 0.5)).len(), 2);
        // A listener's mute: the server does not send the speaker's packets to them.
        let mut router = VoiceRouter::default();
        assert_eq!(router.route(1, &[1, 2, 3]), [2, 3]);
        router.set_muted(3, 1, true);
        assert_eq!(router.route(1, &[1, 2, 3]), [2]);
        assert_eq!(router.route(2, &[1, 2, 3]), [1, 3], "only that speaker");
        router.forget(3);
        assert_eq!(router.route(1, &[1, 2, 3]), [2, 3]);
        // A player who comes back under a new id keeps their mutes, and the mutes of them.
        router.set_muted(2, 1, true);
        router.set_muted(1, 2, true);
        router.rename(2, 7);
        assert!(router.muted(7, 1) && router.muted(1, 7));
        assert!(!router.muted(2, 1) && !router.muted(1, 2));
        assert_eq!(router.route(1, &[1, 7]), [] as [u32; 0]);
        router.set_muted(1, 7, false);
        router.set_muted(7, 1, false);
        // Proximity: out of range is not sent either.
        let listeners = [
            (2, Some([5.0, 0.0, 0.0])),
            (3, Some([50.0, 0.0, 0.0])),
            (4, None),
        ];
        assert_eq!(router.route_within(1, [0.0; 3], &listeners, 20.0), [2, 4]);
    }

    #[test]
    fn the_jitter_buffer_reorders_conceals_and_drops() {
        let mut encoder = VoiceEncoder::new(VoiceSettings {
            mode: TalkMode::PushToTalk,
            ..Default::default()
        })
        .unwrap();
        encoder.set_push_to_talk(true);
        let packets = encoder.push(&tone(FRAME * 8, 0.4));
        assert_eq!(packets.len(), 8);
        let mut decoder = VoiceDecoder::new().unwrap();
        // Out of order, one lost (4), one repeated (1).
        for i in [1, 0, 2, 3, 1, 6, 5, 7] {
            decoder.push(&packets[i]);
        }
        let heard = decoder.pull(FRAME * 9);
        assert_eq!(heard.len(), FRAME * 9);
        assert_eq!((decoder.played, decoder.lost, decoder.dropped), (7, 1, 1));
        // Concealment carries the voice through the gap rather than a click to silence.
        let gap = &heard[FRAME * 5..FRAME * 6];
        assert!(level_db(gap) > -30.0, "{} dB", level_db(gap));
        // The speaker stopped: it waits again, in silence.
        assert!(!decoder.playing() || decoder.pull(FRAME * 3).iter().all(|s| s.abs() < 0.2));
    }

    #[test]
    fn numbers_wrap_past_65535() {
        let mut decoder = VoiceDecoder::new().unwrap();
        let mut encoder = VoiceEncoder::new(VoiceSettings {
            mode: TalkMode::PushToTalk,
            ..Default::default()
        })
        .unwrap();
        encoder.set_push_to_talk(true);
        encoder.seq = 65_534;
        let packets = encoder.push(&tone(FRAME * 4, 0.4));
        assert_eq!(
            packets.iter().map(|p| p.seq).collect::<Vec<_>>(),
            [65_534, 65_535, 0, 1]
        );
        for packet in &packets {
            decoder.push(packet);
        }
        decoder.pull(FRAME * 5);
        assert_eq!((decoder.played, decoder.lost), (4, 0));
    }
}

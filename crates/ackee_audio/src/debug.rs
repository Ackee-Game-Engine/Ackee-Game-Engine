//! The audio debugger (Phase 83a): what the mix is doing, and why a sound is not heard.
//!
//! [`Audio::debug_view`] takes a picture of the record at the frame it is on: every voice
//! (loops, positional sounds, container voices and synths), real or virtual and why, how loud
//! it is once distance, its shape, walls, its bus and everything its bus plays into have had
//! their say, and what it costs the audio thread; every bus with its volume, snapshot and
//! ducking, and its meter when there is a device; the snapshots' weights; and the occlusion
//! rays from the listener. It is made from the record alone, so a headless run, a replay and a
//! windowed run show the same thing (the meters excepted: they are the device's).
//!
//! [`AudioTimeline`] keeps a picture a frame, so the debugger can be scrubbed back over a run
//! or a replay; the engine records one while the F10 overlay's audio page or the editor's Audio
//! panel is open, or when a replay is run with a timeline asked for.
//!
//! [`why_silent`] answers the question a sound designer asks most: a sound by its handle or
//! its file, and every reason it cannot be heard, the one that silences it most first.
//!
//! # What a voice costs
//!
//! kira does not time its sounds one by one, so a voice's cost is worked out from what it runs
//! ([`CostModel`]): a decoded or streamed file, its own track's filters, the HRTF, a synth's
//! graph. The numbers were measured on the reference machine in a release build
//! (`tests/mixdesk_costs.rs`); a virtual voice costs nothing.

use std::collections::VecDeque;
use std::path::PathBuf;

use ackee_core::math::Vec3;

use crate::{Audio, Bus, SoundHandle, dsp, spatial::Listener};

/// What kind of voice a handle is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceKind {
    Loop,
    Positional,
    Container,
    Synth,
    /// A sound started on a beat or bar (Phase 83e).
    Quantized,
}

impl VoiceKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Positional => "positional",
            Self::Container => "container",
            Self::Synth => "synth",
            Self::Quantized => "quantized",
        }
    }
}

/// What the record remembers of a voice beyond its events.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SourceInfo {
    pub kind: VoiceKind,
    pub path: PathBuf,
    pub bus: Bus,
    pub volume: f32,
    pub pitch: f32,
    pub frame: u64,
    /// When it started on the record's clock, and whether it loops.
    pub start: f64,
    pub looping: bool,
}

/// What a voice costs the audio thread, in microseconds a second of audio, by what it runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CostModel {
    /// A decoded file played by kira (resampling, volume and pan).
    pub decoded: f32,
    /// A streamed file (kira decodes it as it plays, on its own thread, which is counted).
    pub streamed: f32,
    /// A voice's own track with its filters running.
    pub filtered: f32,
    /// The binaural convolution (Phase 83c).
    pub hrtf: f32,
    /// A synth voice (Phase 64's measured engine graph).
    pub synth: f32,
}

impl Default for CostModel {
    /// Measured on a Ryzen 5 7600 in a release build (`tests/mixdesk_costs.rs`, 2026-10-26,
    /// on a loaded machine, the upper end of three runs rounded): kira playing a decoded file
    /// 0.44 to 0.60 ms a second of audio; decoding a second of cooked Vorbis 2.2 ms on top for
    /// a streamed one; a voice's filters 0.28 to 0.52 ms; the HRTF 5.5 to 6.8 ms; a synth
    /// Phase 64's 2.38 ms.
    fn default() -> Self {
        Self {
            decoded: 600.0,
            streamed: 2_800.0,
            filtered: 500.0,
            hrtf: 6_800.0,
            synth: 2_380.0,
        }
    }
}

/// Why a virtual voice is not mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualReason {
    /// Its container has as many real voices as it allows, all keeping their place.
    ContainerLimit(u32),
    /// The table has as many real voices as it allows over every container.
    VoiceCap(u32),
}

/// One voice, as the debugger shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceView {
    pub handle: SoundHandle,
    pub kind: VoiceKind,
    /// The file, with `/` separators.
    pub path: String,
    pub bus: Bus,
    /// Mixed, or kept in time without being mixed.
    pub real: bool,
    pub virtual_reason: Option<VirtualReason>,
    /// Its own volume.
    pub volume: f32,
    /// How loud it reaches the master bus, in dB: its volume, distance, shape, walls, its bus
    /// and every bus it plays into, ducking. `-inf` for silence.
    pub heard_db: f32,
    /// For a positional sound: where it is, how far, and how far it can be heard.
    pub position: Option<Vec3>,
    pub distance: Option<f32>,
    pub max_distance: Option<f32>,
    /// How far a wall is in the way, 0 to 1, and whether it is heard through a portal.
    pub occlusion: f32,
    pub through_portal: bool,
    /// The low-pass it is heard through, in Hz (its own, the walls', the air's).
    pub low_pass: f32,
    /// Microseconds of the audio thread a second of audio.
    pub cost_us: f32,
    /// The frame it started on.
    pub frame: u64,
}

/// One bus, as the debugger shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct BusView {
    pub bus: Bus,
    pub parent: Option<Bus>,
    /// Gameplay's (or the player's) volume.
    pub volume: f32,
    /// After snapshots and modulation.
    pub mixed: f32,
    /// Its volume times every bus it plays into.
    pub chain: f32,
    /// Its ducking now, in dB.
    pub duck_db: f32,
    /// Its meter in dBFS, from the device; `None` without one.
    pub level_db: Option<f32>,
    pub low_pass: f32,
    pub high_pass: f32,
    /// How many voices play on it.
    pub voices: usize,
}

impl BusView {
    /// Whether nothing on it can be heard: it, or a bus it plays into, is at zero.
    pub fn muted(&self) -> bool {
        self.chain <= 1.0e-5
    }
}

/// An occlusion ray: from the listener to a positional sound (or the portal it is heard
/// through).
#[derive(Debug, Clone, PartialEq)]
pub struct RayView {
    pub handle: SoundHandle,
    pub from: Vec3,
    pub to: Vec3,
    pub occlusion: f32,
}

/// The mix at one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioDebugView {
    pub frame: u64,
    /// The record's clock in seconds.
    pub clock: f64,
    pub device: bool,
    pub listener: Listener,
    pub voices: Vec<VoiceView>,
    pub buses: Vec<BusView>,
    pub snapshots: Vec<(String, f32)>,
    pub rays: Vec<RayView>,
    /// The last one-shots started (file, bus, volume, frame): not followed once they start.
    pub one_shots: Vec<(String, Bus, f32, u64)>,
    pub hrtf: bool,
}

impl AudioDebugView {
    pub fn real_count(&self) -> usize {
        self.voices.iter().filter(|v| v.real).count()
    }

    pub fn virtual_count(&self) -> usize {
        self.voices.len() - self.real_count()
    }

    /// The audio thread's time on voices, microseconds a second of audio.
    pub fn cost_us(&self) -> f32 {
        self.voices.iter().map(|v| v.cost_us).sum()
    }

    pub fn bus(&self, bus: Bus) -> Option<&BusView> {
        self.buses.iter().find(|b| b.bus == bus)
    }

    /// The lines the F10 overlay's audio page shows.
    pub fn overlay_lines(&self, most: usize) -> Vec<String> {
        let mut lines = vec![format!(
            "Audio frame {}: {} real, {} virtual voices, {:.2} ms a second ({:.3} ms a 60 fps frame){}",
            self.frame,
            self.real_count(),
            self.virtual_count(),
            self.cost_us() / 1_000.0,
            self.cost_us() / 1_000.0 / 60.0,
            if self.device { "" } else { ", no device" },
        )];
        for bus in &self.buses {
            if bus.voices == 0 && bus.duck_db == 0.0 && bus.mixed == 1.0 && !bus.muted() {
                continue;
            }
            let level = bus
                .level_db
                .map_or_else(|| "-".to_owned(), |db| format!("{db:.1} dBFS"));
            lines.push(format!(
                "Bus {} vol {:.2}{} duck {:.1} dB meter {} ({} voices){}",
                bus.bus,
                bus.mixed,
                if bus.chain < bus.mixed {
                    format!(" (x{:.2} above)", bus.chain / bus.mixed.max(1e-6))
                } else {
                    String::new()
                },
                bus.duck_db,
                level,
                bus.voices,
                if bus.muted() { " MUTED" } else { "" },
            ));
        }
        for (name, weight) in &self.snapshots {
            if *weight > 0.0 {
                lines.push(format!("Snapshot {name} {weight:.2}"));
            }
        }
        let mut voices: Vec<&VoiceView> = self.voices.iter().collect();
        voices.sort_by(|a, b| b.heard_db.total_cmp(&a.heard_db));
        for voice in voices.iter().take(most) {
            lines.push(format!(
                "{} #{} {} on {} {}{} {:.1} dB {:.0} us/s",
                voice.kind.name(),
                voice.handle,
                voice.path,
                voice.bus,
                if voice.real { "real" } else { "virtual" },
                if voice.occlusion > 0.0 {
                    format!(" occl {:.2}", voice.occlusion)
                } else {
                    String::new()
                },
                voice.heard_db,
                voice.cost_us,
            ));
        }
        if voices.len() > most {
            lines.push(format!("... {} more", voices.len() - most));
        }
        lines
    }
}

/// A picture a frame, for scrubbing back over a run.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioTimeline {
    frames: VecDeque<AudioDebugView>,
    capacity: usize,
}

impl AudioTimeline {
    /// Keeps the last `capacity` frames (ten minutes at 60 fps is 36,000).
    pub fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Adds a frame's picture; one for a frame already held replaces it.
    pub fn record(&mut self, view: AudioDebugView) {
        if let Some(last) = self.frames.back_mut()
            && last.frame == view.frame
        {
            *last = view;
            return;
        }
        if self.frames.len() == self.capacity {
            self.frames.pop_front();
        }
        self.frames.push_back(view);
    }

    /// The picture at a frame, or the last one before it.
    pub fn at(&self, frame: u64) -> Option<&AudioDebugView> {
        let index = self.frames.partition_point(|v| v.frame <= frame);
        index.checked_sub(1).map(|i| &self.frames[i])
    }

    /// The first and last frames held.
    pub fn range(&self) -> Option<(u64, u64)> {
        Some((self.frames.front()?.frame, self.frames.back()?.frame))
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn latest(&self) -> Option<&AudioDebugView> {
        self.frames.back()
    }

    pub fn clear(&mut self) {
        self.frames.clear();
    }
}

impl Default for AudioTimeline {
    /// Two minutes at 60 fps: a few kilobytes a frame, some 20 MB at most for a busy mix.
    fn default() -> Self {
        Self::new(7_200)
    }
}

/// A reason a sound is not heard.
#[derive(Debug, Clone, PartialEq)]
pub enum Silence {
    /// Nothing by that handle or file is playing (never started, stopped or ended).
    NotPlaying,
    /// A one-shot that started: the record does not follow one after it starts.
    OneShotStarted { frame: u64 },
    /// There is no audio device: everything is recorded and nothing is heard.
    NoDevice,
    /// A virtual voice: past its container's limit.
    Virtual { limit: u32 },
    /// A virtual voice: past the voice cap over every container (culled).
    Culled { cap: u32 },
    /// Further than its maximum distance.
    OutOfRange { distance: f32, max_distance: f32 },
    /// A wall is in the way.
    Occluded { occlusion: f32 },
    /// Its bus is ducked under another.
    Ducked { bus: Bus, gain_db: f32 },
    /// Its bus or one it plays into is at zero.
    BusMuted { bus: Bus },
    /// Its own volume is zero.
    VolumeZero,
    /// Low-passed so far little is left.
    Filtered { low_pass: f32 },
    /// Everything together leaves it too quiet to hear.
    TooQuiet { heard_db: f32 },
}

impl Silence {
    /// A short code a tool can match on.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotPlaying => "not_playing",
            Self::OneShotStarted { .. } => "one_shot",
            Self::NoDevice => "no_device",
            Self::Virtual { .. } => "virtual",
            Self::Culled { .. } => "culled",
            Self::OutOfRange { .. } => "out_of_range",
            Self::Occluded { .. } => "occluded",
            Self::Ducked { .. } => "ducked",
            Self::BusMuted { .. } => "bus_muted",
            Self::VolumeZero => "volume_zero",
            Self::Filtered { .. } => "filtered",
            Self::TooQuiet { .. } => "too_quiet",
        }
    }

    /// A sentence for a person.
    pub fn message(&self) -> String {
        match self {
            Self::NotPlaying => {
                "nothing by that handle or file is playing: it never started, was stopped or \
                 has ended"
                    .into()
            }
            Self::OneShotStarted { frame } => format!(
                "a one-shot of it started on frame {frame}; the record does not follow \
                 one-shots once they start, so check its bus below"
            ),
            Self::NoDevice => {
                "there is no audio device: the run records every sound and plays none".into()
            }
            Self::Virtual { limit } => format!(
                "virtual: its container already has {limit} real voices of higher priority or \
                 older; it is kept in time and comes back when one ends"
            ),
            Self::Culled { cap } => format!(
                "culled: {cap} voices are already real over every container; it is kept in time \
                 and comes back when one ends"
            ),
            Self::OutOfRange {
                distance,
                max_distance,
            } => format!(
                "out of range: {distance:.1} m from the listener, beyond its maximum distance of \
                 {max_distance:.1} m"
            ),
            Self::Occluded { occlusion } => format!(
                "occluded: a wall is {:.0}% in the way, so it is quieter and low-passed",
                occlusion * 100.0
            ),
            Self::Ducked { bus, gain_db } => {
                format!("ducked: bus {bus} is {gain_db:.1} dB down under its key")
            }
            Self::BusMuted { bus } => {
                format!("bus {bus} is muted (its volume, or a parent's, is 0)")
            }
            Self::VolumeZero => "its own volume is 0 (or faded out)".into(),
            Self::Filtered { low_pass } => {
                format!("low-passed at {low_pass:.0} Hz, which leaves little to hear")
            }
            Self::TooQuiet { heard_db } => {
                format!("too quiet: it reaches the master bus at {heard_db:.1} dB")
            }
        }
    }
}

/// Below this a voice is not heard, in dB at the master bus.
pub const AUDIBLE_DB: f32 = -60.0;

/// What [`why_silent`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnosis {
    /// The voice it was about, when one matched.
    pub voice: Option<VoiceView>,
    /// Whether it can be heard.
    pub heard: bool,
    /// Every reason it is not, the strongest first; empty when it is heard.
    pub reasons: Vec<Silence>,
}

/// Why a sound (a handle's number, or part of a file's path) is not heard at the view's
/// frame. Where several voices match a file, the loudest is the one diagnosed.
pub fn why_silent(view: &AudioDebugView, sound: &str) -> Diagnosis {
    let sound = sound.trim().replace('\\', "/");
    let by_handle = sound
        .strip_prefix('#')
        .unwrap_or(&sound)
        .parse::<u32>()
        .ok();
    let voice = view
        .voices
        .iter()
        .filter(|v| match by_handle {
            Some(h) => v.handle.0 == h,
            None => v.path.contains(sound.as_str()),
        })
        .max_by(|a, b| a.heard_db.total_cmp(&b.heard_db))
        .cloned();
    let mut reasons = Vec::new();
    let Some(voice) = voice else {
        let one_shot = (by_handle.is_none())
            .then(|| {
                view.one_shots
                    .iter()
                    .rev()
                    .find(|(path, ..)| path.contains(sound.as_str()))
            })
            .flatten();
        match one_shot {
            Some((_, bus, volume, frame)) => {
                reasons.push(Silence::OneShotStarted { frame: *frame });
                if *volume <= 0.0 {
                    reasons.push(Silence::VolumeZero);
                }
                bus_reasons(view, *bus, &mut reasons);
            }
            None => reasons.push(Silence::NotPlaying),
        }
        if !view.device {
            reasons.push(Silence::NoDevice);
        }
        return Diagnosis {
            voice: None,
            heard: false,
            reasons,
        };
    };
    match voice.virtual_reason {
        Some(VirtualReason::ContainerLimit(limit)) => reasons.push(Silence::Virtual { limit }),
        Some(VirtualReason::VoiceCap(cap)) => reasons.push(Silence::Culled { cap }),
        None => {}
    }
    if let (Some(distance), Some(max_distance)) = (voice.distance, voice.max_distance)
        && distance >= max_distance
        && !voice.through_portal
    {
        reasons.push(Silence::OutOfRange {
            distance,
            max_distance,
        });
    }
    if voice.volume <= 0.0 {
        reasons.push(Silence::VolumeZero);
    }
    bus_reasons(view, voice.bus, &mut reasons);
    if voice.occlusion > 0.05 {
        reasons.push(Silence::Occluded {
            occlusion: voice.occlusion,
        });
    }
    if voice.low_pass < 250.0 {
        reasons.push(Silence::Filtered {
            low_pass: voice.low_pass,
        });
    }
    let hard = !reasons.is_empty();
    let heard = voice.real && voice.heard_db > AUDIBLE_DB && view.device && !hard;
    if !heard && voice.heard_db <= AUDIBLE_DB && !hard {
        reasons.push(Silence::TooQuiet {
            heard_db: voice.heard_db,
        });
    }
    if !view.device {
        reasons.push(Silence::NoDevice);
    }
    // Occlusion and ducking only quieten: with nothing stronger and the sound still loud
    // enough, it is heard (if muffled).
    let heard = heard
        || (view.device
            && voice.real
            && voice.heard_db > AUDIBLE_DB
            && reasons
                .iter()
                .all(|r| matches!(r, Silence::Occluded { .. } | Silence::Ducked { .. })));
    Diagnosis {
        voice: Some(voice),
        heard,
        reasons,
    }
}

/// A bus's muting (its own or a parent's) and ducking.
fn bus_reasons(view: &AudioDebugView, bus: Bus, reasons: &mut Vec<Silence>) {
    let mut at = Some(bus);
    let mut seen = 0;
    while let Some(b) = at {
        let Some(info) = view.bus(b) else { break };
        if info.mixed <= 1.0e-5 {
            reasons.push(Silence::BusMuted { bus: b });
            break;
        }
        if info.duck_db < -0.5 {
            reasons.push(Silence::Ducked {
                bus: b,
                gain_db: info.duck_db,
            });
        }
        at = info.parent;
        seen += 1;
        if seen > crate::MAX_BUSES {
            break;
        }
    }
}

impl Audio {
    /// The record's picture of the mix now (see the module's notes). Decodes a file the first
    /// time it needs its length, to tell whether a one-shot has ended.
    pub fn debug_view(&mut self) -> AudioDebugView {
        self.debug_view_with(&CostModel::default())
    }

    /// [`Audio::debug_view`] with costs from another model.
    pub fn debug_view_with(&mut self, costs: &CostModel) -> AudioDebugView {
        let root_path = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/");
        // Voices whose file has ended (a positional one-shot with no device to say so).
        let handles: Vec<SoundHandle> = self.sources.keys().copied().collect();
        let mut voices = Vec::new();
        for handle in handles {
            let Some(info) = self.sources.get(&handle).cloned() else {
                continue;
            };
            let alive = info.kind == VoiceKind::Synth
                || self.live.contains(&handle)
                || self.voices.contains(handle)
                || self.spatial.contains_key(&handle);
            if !alive {
                self.sources.remove(&handle);
                continue;
            }
            if !info.looping
                && info.kind == VoiceKind::Positional
                && !self.has_output()
                && let Some((length, _)) = self.clip(&info.path)
                && self.clock - info.start >= length / f64::from(info.pitch.max(1e-3))
            {
                continue;
            }
            voices.push(self.voice_view(handle, &info, costs, &root_path(&info.path)));
        }
        let mut buses = Vec::new();
        for bus in Bus::all() {
            let mix = self.mix_now(bus);
            let parent = match bus {
                Bus::Master => None,
                Bus::Custom(_) => Some(self.parents.get(&bus).copied().unwrap_or(Bus::Master)),
                _ => Some(Bus::Master),
            };
            buses.push(BusView {
                bus,
                parent,
                volume: self.bus(bus).volume,
                mixed: mix.volume,
                chain: self.chain_gain(bus),
                duck_db: self.duck_gain_db(bus),
                level_db: self.levels.as_ref().map(|l| l.get(bus.index())),
                low_pass: mix.filter.low_pass,
                high_pass: mix.filter.high_pass,
                voices: voices.iter().filter(|v| v.bus == bus).count(),
            });
        }
        let rays = self
            .spatial
            .iter()
            .map(|(handle, sound)| RayView {
                handle: *handle,
                from: self.listener.position,
                to: sound.route.map_or(sound.position, |r| r.via),
                occlusion: sound.occlusion,
            })
            .collect();
        AudioDebugView {
            frame: self.frame,
            clock: self.clock,
            device: self.has_output(),
            listener: self.listener,
            voices,
            buses,
            snapshots: self
                .snapshot_names()
                .map(|name| (name.to_owned(), self.snapshot_weight(name)))
                .collect(),
            rays,
            one_shots: self
                .recent_one_shots
                .iter()
                .map(|(p, b, v, f)| (root_path(p), *b, *v, *f))
                .collect(),
            hrtf: self.hrtf,
        }
    }

    /// A bus's volume times every bus it plays into, snapshots and modulation applied.
    fn chain_gain(&self, bus: Bus) -> f32 {
        let mut gain = 1.0;
        let mut at = bus;
        for _ in 0..crate::MAX_BUSES {
            gain *= self.mix_now(at).volume;
            at = match at {
                Bus::Master => return gain,
                Bus::Custom(_) => self.parents.get(&at).copied().unwrap_or(Bus::Master),
                _ => Bus::Master,
            };
        }
        gain
    }

    fn voice_view(
        &self,
        handle: SoundHandle,
        info: &SourceInfo,
        costs: &CostModel,
        path: &str,
    ) -> VoiceView {
        let entry = self.voices.get(handle);
        let real = entry.is_none_or(|e| e.real);
        let virtual_reason = entry.filter(|e| !e.real).map(|e| {
            let real_in_group = self
                .voices
                .iter()
                .filter(|(_, other)| other.group == e.group && other.real)
                .count() as u32;
            if real_in_group >= e.limit {
                VirtualReason::ContainerLimit(e.limit)
            } else {
                VirtualReason::VoiceCap(self.voices.max_real)
            }
        });
        let spatial = self.spatial.get(&handle);
        let mix = self.spatial_mix(handle);
        let own = mix.map_or(info.volume.max(0.0), |m| m.gain);
        let duck = libm::powf(10.0, self.duck_gain_db(info.bus) / 20.0);
        let linear = own * self.chain_gain(info.bus) * duck;
        let heard_db = if linear > 0.0 {
            dsp::to_db(linear)
        } else {
            f32::NEG_INFINITY
        };
        let (distance, max_distance) = match spatial {
            Some(s) => {
                let shape = self.shapes.get(&handle).copied().unwrap_or_default();
                (
                    Some(match s.route {
                        Some(route) => route.length,
                        None => shape.distance(s.position, self.listener.position),
                    }),
                    Some(s.spatial.clamped().max_distance),
                )
            }
            None => (None, None),
        };
        let mut low_pass = self
            .voice_filters
            .get(&handle)
            .map_or(dsp::LOW_PASS_OFF, |f| f.low_pass);
        if let Some(s) = spatial {
            if s.occlusion > 0.0 {
                low_pass = low_pass.min(self.occlusion.filter(s.occlusion).low_pass);
            }
            if let Some(d) = distance {
                low_pass = low_pass.min(self.air.low_pass(d));
            }
        }
        let streams = ackee_vfs::size(&info.path)
            .is_ok_and(|size| crate::wants_stream(&info.path, size, self.stream_over));
        let mut cost = match info.kind {
            VoiceKind::Synth => costs.synth,
            _ if streams => costs.streamed,
            _ => costs.decoded,
        };
        if spatial.is_some() || self.voice_filters.contains_key(&handle) {
            cost += costs.filtered;
        }
        if self.hrtf && spatial.is_some() {
            cost += costs.hrtf;
        }
        VoiceView {
            handle,
            kind: info.kind,
            path: path.to_owned(),
            bus: info.bus,
            real,
            virtual_reason,
            volume: info.volume,
            heard_db,
            position: spatial.map(|s| s.position),
            distance,
            max_distance,
            occlusion: spatial.map_or(0.0, |s| s.occlusion),
            through_portal: spatial.is_some_and(|s| s.route.is_some()),
            low_pass,
            cost_us: if real { cost } else { 0.0 },
            frame: info.frame,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ContainerVoice, OcclusionSettings, Spatial};

    fn container(handle: SoundHandle, group: u32, limit: u32, priority: u8) -> ContainerVoice {
        ContainerVoice {
            handle,
            container: "sounds/step.sound.ron".into(),
            group,
            limit,
            priority,
            bus: Bus::Sfx,
            path: "sounds/step.wav".into(),
            volume: 1.0,
            pitch: 1.0,
            place: None,
            looping: true,
            length: 2.0,
        }
    }

    #[test]
    fn a_loop_on_a_muted_bus_is_silent_because_of_the_bus() {
        let mut audio = Audio::silent();
        let h = audio.play_loop_on(Bus::Music, "music/theme.ogg", 0.8);
        audio.set_bus_volume(Bus::Music, 0.0);
        let view = audio.debug_view();
        let d = why_silent(&view, &h.0.to_string());
        assert!(!d.heard);
        assert_eq!(d.reasons[0], Silence::BusMuted { bus: Bus::Music });
        assert!(d.reasons.contains(&Silence::NoDevice));
        // By its file too.
        let d = why_silent(&view, "theme");
        assert_eq!(d.voice.unwrap().handle, h);
        // Muting the master mutes it as well.
        audio.set_bus_volume(Bus::Music, 1.0);
        audio.set_bus_volume(Bus::Master, 0.0);
        let d = why_silent(&audio.debug_view(), "theme");
        assert_eq!(d.reasons[0], Silence::BusMuted { bus: Bus::Master });
    }

    #[test]
    fn far_away_and_behind_walls_are_told_apart() {
        let mut audio = Audio::silent();
        let spatial = Spatial {
            min_distance: 1.0,
            max_distance: 20.0,
            ..Spatial::default()
        };
        let far = audio.next_handle();
        audio.play_at(
            far,
            Bus::Sfx,
            "sounds/far.wav",
            Vec3::new(0.0, 0.0, -30.0),
            1.0,
            spatial,
            true,
        );
        let walled = audio.next_handle();
        audio.play_at(
            walled,
            Bus::Sfx,
            "sounds/walled.wav",
            Vec3::new(0.0, 0.0, -5.0),
            1.0,
            spatial,
            true,
        );
        audio.set_occlusion_settings(OcclusionSettings::default());
        audio.set_occlusion(walled, 1.0, None);
        let view = audio.debug_view();
        let d = why_silent(&view, "far.wav");
        assert_eq!(d.reasons[0].code(), "out_of_range");
        let d = why_silent(&view, "walled");
        assert_eq!(d.reasons[0].code(), "occluded");
        assert!(d.voice.as_ref().unwrap().low_pass < 2_000.0);
        assert_eq!(view.rays.len(), 2);
        assert_eq!(
            view.rays
                .iter()
                .find(|r| r.handle == walled)
                .unwrap()
                .occlusion,
            1.0
        );
    }

    #[test]
    fn virtual_voices_say_whether_their_container_or_the_cap_holds_them() {
        let mut audio = Audio::silent();
        let mut handles = Vec::new();
        for priority in [3u8, 2, 1] {
            let h = audio.next_handle();
            audio.play_container(container(h, 1, 2, priority));
            handles.push(h);
        }
        let view = audio.debug_view();
        assert_eq!(view.real_count(), 2);
        assert_eq!(view.virtual_count(), 1);
        let d = why_silent(&view, &handles[2].0.to_string());
        assert_eq!(d.reasons[0], Silence::Virtual { limit: 2 });
        // A cap of one over everything: another container's voice is culled.
        audio.set_max_voices(1);
        let h = audio.next_handle();
        audio.play_container(container(h, 2, 4, 0));
        let d = why_silent(&audio.debug_view(), &h.0.to_string());
        assert_eq!(d.reasons[0], Silence::Culled { cap: 1 });
        // A virtual voice costs nothing.
        let view = audio.debug_view();
        assert!(
            view.voices
                .iter()
                .filter(|v| !v.real)
                .all(|v| v.cost_us == 0.0)
        );
        assert!(view.cost_us() > 0.0);
    }

    #[test]
    fn a_stopped_sound_is_not_playing_and_a_one_shot_names_its_frame() {
        let mut audio = Audio::silent();
        let h = audio.play_loop("sounds/hum.wav", 1.0);
        audio.stop(h, 0.0);
        let view = audio.debug_view();
        assert_eq!(why_silent(&view, "hum").reasons[0], Silence::NotPlaying);
        audio.set_frame(42);
        audio.play_on(Bus::Ambience, "sounds/clap.wav", 1.0);
        audio.set_bus_volume(Bus::Ambience, 0.0);
        let d = why_silent(&audio.debug_view(), "clap");
        assert_eq!(d.reasons[0], Silence::OneShotStarted { frame: 42 });
        assert_eq!(d.reasons[1], Silence::BusMuted { bus: Bus::Ambience });
    }

    #[test]
    fn a_timeline_scrubs_to_the_frame_or_the_one_before() {
        let mut audio = Audio::silent();
        let mut timeline = AudioTimeline::new(3);
        for frame in [1u64, 2, 4, 5] {
            audio.set_frame(frame);
            if frame == 4 {
                audio.play_loop("sounds/a.wav", 1.0);
            }
            timeline.record(audio.debug_view());
        }
        assert_eq!(timeline.range(), Some((2, 5)));
        assert!(timeline.at(1).is_none());
        assert_eq!(timeline.at(3).unwrap().frame, 2);
        assert!(timeline.at(3).unwrap().voices.is_empty());
        assert_eq!(timeline.at(4).unwrap().voices.len(), 1);
    }

    #[test]
    fn the_overlay_lists_buses_and_the_loudest_voices() {
        let mut audio = Audio::silent();
        audio.play_loop_on(Bus::Music, "music/a.ogg", 1.0);
        audio.play_loop_on(Bus::Ambience, "amb/b.ogg", 0.1);
        let lines = audio.debug_view().overlay_lines(1);
        assert!(
            lines[0].starts_with("Audio frame 0: 2 real, 0 virtual"),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.starts_with("Bus music")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|l| l.contains("music/a.ogg")), "{lines:?}");
        assert!(lines.last().unwrap().starts_with("... 1 more"));
    }
}

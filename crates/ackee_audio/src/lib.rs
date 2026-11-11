//! Audio playback (kira).
//!
//! [`Audio`] is a world resource. Playback runs on a dedicated audio thread that owns
//! the kira manager, so the resource itself is `Send + Sync`. When no audio device is
//! available (CI, headless runs) or [`Audio::silent`] is used, sounds are recorded
//! but not played.
//!
//! # One-shots, loops and buses
//!
//! [`Audio::play`] fires a sound and forgets it. [`Audio::play_loop`] starts one that repeats
//! until it is stopped and gives back a [`SoundHandle`] to change it with: [`Audio::set_volume`],
//! [`Audio::set_pitch`], [`Audio::fade_to`] and [`Audio::stop`]. Everything goes to a [`Bus`] —
//! one-shots to [`Bus::Sfx`] unless another is named — and each bus has a volume of its own, so
//! a game can duck the music without touching what is playing on it.
//!
//! # Reverb
//!
//! Every bus carries a [`reverb::Reverb`] on its track, off until [`Audio::set_bus_reverb`]
//! turns it up. It is our own Freeverb rather than kira's, so that it can be tested without a
//! device, gives the same bytes whatever the buffer size and costs nothing while it is off;
//! see the [`reverb`] module.
//!
//! # What is recorded
//!
//! Every request is recorded on the calling thread, whether or not there is a device, so a
//! headless run and a windowed run record the same thing. One-shots go into [`Audio::played`],
//! which is what the game report has always printed and must keep printing unchanged;
//! everything (one-shots included, for their order) goes into [`Audio::events`], which the
//! report appends as lines after the one-shots. Handles come from a counter, so the third loop
//! of a run is handle 3 on every machine and a replay compares.
//!
//! # Positional sounds
//!
//! [`Audio::play_at`] plays a sound at a point, heard from the [`Listener`]
//! ([`Audio::set_listener`], which the engine moves to the active camera every frame): panned by
//! which side of the listener it is on and quieter with distance, as [`spatial`] works out. It
//! plays on a bus like any other sound, so the bus's volume and reverb apply to it. The record
//! keeps where each one is ([`Audio::set_position`] moves it), so what a positional sound
//! sounds like is known without a device ([`Audio::spatial_mix`]).

pub mod attenuation;
mod cache;
pub mod channels;
pub mod convolution;
pub mod debug;
pub mod dsp;
#[cfg(not(target_arch = "wasm32"))]
pub mod encode;
mod fx;
pub mod hrtf;
pub mod loudness;
pub mod mix;
pub mod modulation;
pub mod music;
pub mod quantized;
pub mod reverb;
pub mod spatial;
pub mod stream;
pub mod voices;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use ackee_core::math::Vec3;
use kira::sound::PlaybackState;
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
#[cfg(not(target_arch = "wasm32"))]
use kira::sound::{
    FromFileError,
    streaming::{StreamingSoundData, StreamingSoundHandle},
};
use kira::track::{TrackBuilder, TrackHandle};
use kira::{
    AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Panning, PlaybackRate, Tween,
};

pub use attenuation::{AirAbsorption, SourceShape};
pub use cache::DEFAULT_CACHE_BUDGET;
use cache::SoundCache;
pub use debug::{AudioDebugView, AudioTimeline, Diagnosis, Silence, why_silent};
pub use dsp::{CompressorSettings, DuckSettings, EqBand, FilterSettings};
pub use fx::MAX_BUSES;
use fx::{FxBuilder, FxControl, Levels};
use mix::Blend;
pub use mix::{BusDef, BusMix, DuckDef, MasterDynamics, MixConfig, Snapshot, SnapshotBus};
pub use modulation::{ModRoute, ModSource, ModTarget, Modulation};
use music::{MusicCommand, MusicControl, MusicSoundData, StemSound};
pub use music::{Quantize, Tempo};
use reverb::{ReverbControl, ReverbEffectBuilder};
pub use reverb::{ReverbPreset, ReverbSettings};
pub use spatial::{Heard, Listener, Rolloff, Route, Spatial, SpatialMix};
use voices::{VoiceChange, VoiceEntry, Voices};

/// Positional one-shots the record keeps at most without a device to say when they end; the
/// oldest goes first. A device reports each one's end, so with one this is never reached.
const MAX_TRACKED_ONE_SHOTS: usize = 256;

/// A positional sound, as the record keeps it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialSound {
    pub bus: Bus,
    /// Where it is now.
    pub position: Vec3,
    /// Its own volume, before distance.
    pub volume: f32,
    pub spatial: Spatial,
    /// A loop, kept until it is stopped; a one-shot is kept until it ends.
    pub looping: bool,
    /// How far a wall is in the way, 0 (not at all) to 1 (Phase 40b).
    pub occlusion: f32,
    /// The way through the rooms' portals, where the source is in another room.
    pub route: Option<Route>,
    /// How fast it is moving, for the Doppler shift (Phase 40c).
    pub velocity: Vec3,
}

/// What occlusion does to a sound all the way behind a wall (Phase 40b): it is quieter by
/// `attenuation_db` and low-passed at `low_pass` Hz; part way, part of each.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OcclusionSettings {
    pub attenuation_db: f32,
    pub low_pass: f32,
}

impl Default for OcclusionSettings {
    fn default() -> Self {
        Self {
            attenuation_db: -12.0,
            low_pass: 1_200.0,
        }
    }
}

impl OcclusionSettings {
    /// What `occlusion` (0 to 1) leaves of a sound's volume.
    pub fn gain(&self, occlusion: f32) -> f32 {
        dsp::from_db(self.attenuation_db.min(0.0) * occlusion.clamp(0.0, 1.0))
    }

    /// The low-pass `occlusion` puts on a sound.
    pub fn filter(&self, occlusion: f32) -> FilterSettings {
        FilterSettings::OFF.lerp(FilterSettings::low_pass(self.low_pass), occlusion)
    }
}

/// A sound that was requested, in order (useful for tests and replays).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayedSound {
    pub path: PathBuf,
    pub volume: f32,
}

/// A running loop, handed out by [`Audio::play_loop`] and named by everything that changes it.
///
/// Ids come from a counter in the [`Audio`] that allocated them and start at 1, so they are the
/// same in a headless run and a windowed one and a report that names them replays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SoundHandle(pub u32);

impl std::fmt::Display for SoundHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A mixer bus: a group of sounds with a volume of its own.
///
/// [`Bus::Master`] is kira's main track and carries the others, so lowering it lowers
/// everything. A project adds buses of its own in `ackee.toml` (Phase 40a), each playing into a
/// parent; they are [`Bus::Custom`], numbered from 4 in the order their names were first
/// registered ([`Bus::register`]), and named as the project names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Bus {
    Master,
    Ambience,
    Sfx,
    Music,
    /// A bus a project defines, by index (4 and up).
    Custom(u8),
}

/// The names of the buses projects define, by index less 4. A name once registered keeps its
/// number for the life of the process, so a report naming it and a handle carrying its index
/// agree.
static CUSTOM_BUSES: std::sync::RwLock<Vec<&'static str>> = std::sync::RwLock::new(Vec::new());

impl Bus {
    /// The four fixed buses, in the order their indices run.
    pub const ALL: [Bus; 4] = [Bus::Master, Bus::Ambience, Bus::Sfx, Bus::Music];

    /// The name that reaches a report and a settings file.
    pub fn name(self) -> &'static str {
        match self {
            Bus::Master => "master",
            Bus::Ambience => "ambience",
            Bus::Sfx => "sfx",
            Bus::Music => "music",
            Bus::Custom(index) => CUSTOM_BUSES
                .read()
                .ok()
                .and_then(|names| names.get(usize::from(index).wrapping_sub(4)).copied())
                .unwrap_or("sfx"),
        }
    }

    /// The bus's index: [`Bus::ALL`]'s order for the fixed four, then the project's. Requests
    /// that cross a crate boundary carry this rather than the enum, so that a crate does not
    /// have to depend on the audio one to ask for a sound.
    pub fn index(self) -> u8 {
        match self {
            Bus::Master => 0,
            Bus::Ambience => 1,
            Bus::Sfx => 2,
            Bus::Music => 3,
            Bus::Custom(index) => index,
        }
    }

    /// The bus an [`index`](Bus::index) names, or [`Bus::Sfx`] for a number that names none.
    pub fn from_index(index: u8) -> Bus {
        if let Some(bus) = Bus::ALL.get(index as usize) {
            return *bus;
        }
        let registered = CUSTOM_BUSES
            .read()
            .is_ok_and(|names| usize::from(index) - 4 < names.len());
        if registered {
            Bus::Custom(index)
        } else {
            Bus::Sfx
        }
    }

    /// The bus a name means, or `None`.
    pub fn parse(name: &str) -> Option<Bus> {
        if let Some(bus) = Bus::ALL.into_iter().find(|bus| bus.name() == name) {
            return Some(bus);
        }
        let names = CUSTOM_BUSES.read().ok()?;
        let at = names.iter().position(|n| *n == name)?;
        Some(Bus::Custom((at + 4) as u8))
    }

    /// The bus called `name`, registering it as a project's bus if it is new.
    pub fn register(name: &str) -> Result<Bus, String> {
        if let Some(bus) = Bus::parse(name) {
            return Ok(bus);
        }
        let mut names = CUSTOM_BUSES
            .write()
            .map_err(|_| "the bus names are poisoned".to_owned())?;
        if let Some(at) = names.iter().position(|n| *n == name) {
            return Ok(Bus::Custom((at + 4) as u8));
        }
        if names.len() + 4 >= MAX_BUSES {
            return Err(format!(
                "no room for bus `{name}`: at most {MAX_BUSES} buses"
            ));
        }
        // A handful of short names for the life of the process.
        names.push(Box::leak(name.to_owned().into_boxed_str()));
        Ok(Bus::Custom((names.len() + 3) as u8))
    }

    /// Every bus: the fixed four and those registered.
    pub fn all() -> Vec<Bus> {
        let custom = CUSTOM_BUSES.read().map_or(0, |names| names.len());
        Bus::ALL
            .into_iter()
            .chain((0..custom).map(|i| Bus::Custom((i + 4) as u8)))
            .collect()
    }
}

impl std::fmt::Display for Bus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Something gameplay asked the audio for, in the order it asked.
///
/// This is the replayable record of a run's audio: a report prints the lines
/// [`AudioEvent::to_line`] makes and two runs that sounded the same print the same lines.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioEvent {
    /// A fire-and-forget sound. Also in [`Audio::played`].
    OneShot {
        bus: Bus,
        path: PathBuf,
        volume: f32,
    },
    /// A loop started.
    LoopStart {
        handle: SoundHandle,
        bus: Bus,
        path: PathBuf,
        volume: f32,
    },
    /// A loop's volume was set outright.
    Volume { handle: SoundHandle, volume: f32 },
    /// A loop's playback rate was set (1.0 is the file's own pitch).
    Pitch { handle: SoundHandle, rate: f32 },
    /// A loop's volume was sent towards a target over a time.
    Fade {
        handle: SoundHandle,
        volume: f32,
        seconds: f32,
    },
    /// A loop was stopped, after fading out for `seconds` (0 for at once).
    Stop { handle: SoundHandle, seconds: f32 },
    /// A bus's volume was set.
    BusVolume { bus: Bus, volume: f32 },
    /// A bus's reverb was sent towards new settings over a time.
    BusReverb {
        bus: Bus,
        reverb: ReverbSettings,
        seconds: f32,
    },
    /// A positional sound started, a one-shot or a loop (Phase 31a).
    Spatial {
        handle: SoundHandle,
        bus: Bus,
        path: PathBuf,
        volume: f32,
        position: Vec3,
        spatial: Spatial,
        looping: bool,
    },
    /// A positional sound was made to follow an entity, named as the engine names it.
    Attach { handle: SoundHandle, entity: String },
    /// A bus's filters were sent towards new settings over a time (Phase 40a).
    BusFilter {
        bus: Bus,
        filter: FilterSettings,
        seconds: f32,
    },
    /// A loop's or a positional sound's own filters were sent towards new settings.
    VoiceFilter {
        handle: SoundHandle,
        filter: FilterSettings,
        seconds: f32,
    },
    /// A snapshot was sent towards a weight over a time.
    Snapshot {
        name: String,
        weight: f32,
        seconds: f32,
    },
    /// A sound container played a voice (Phase 40d): which file it chose, at what volume and
    /// pitch, where, and on which frame.
    Container {
        handle: SoundHandle,
        container: String,
        bus: Bus,
        path: PathBuf,
        volume: f32,
        pitch: f32,
        position: Option<Vec3>,
        frame: u64,
    },
    /// A positional sound's occlusion started heading for `target` (0 heard, 1 behind a wall)
    /// on a frame (Phase 40b): the engine's rays decide it, so it is part of what a run did.
    Occlusion {
        handle: SoundHandle,
        target: f32,
        frame: u64,
    },
    /// A bus's ducking started heading for `gain_db` (0 or less) on a frame, because what the
    /// bus ducks under got louder or quieter (Phase 40a); see [`Audio::duck_gain_db`].
    Duck { bus: Bus, gain_db: f32, frame: u64 },
    /// A container's voice stopped being mixed, kept in time.
    VoiceVirtual { handle: SoundHandle },
    /// A virtual voice came back, this many seconds into its file.
    VoiceReal { handle: SoundHandle, offset: f64 },
    /// A music track was asked for (Phase 40e), on a beat or bar of the one playing, the old
    /// one fading out over `fade` seconds.
    MusicPlay {
        track: String,
        quantize: Quantize,
        fade: f32,
    },
    /// A stinger was asked for, on a beat or bar.
    MusicStinger {
        path: PathBuf,
        quantize: Quantize,
        volume: f32,
    },
    /// The music's intensity was sent towards a value over a time.
    MusicIntensity { value: f32, seconds: f32 },
    /// The music was faded out.
    MusicStop { quantize: Quantize, fade: f32 },
    /// A synth started (Phase 64): its graph, on a bus, at a volume.
    Synth {
        handle: SoundHandle,
        bus: Bus,
        path: PathBuf,
        volume: f32,
    },
    /// A synth's parameter was set.
    SynthSet {
        handle: SoundHandle,
        parameter: String,
        value: f32,
    },
    /// A synth's trigger fired.
    SynthTrigger {
        handle: SoundHandle,
        trigger: String,
    },
    /// A positional sound was given a shape (Phase 83c).
    Shape {
        handle: SoundHandle,
        shape: SourceShape,
    },
    /// A bus's convolution reverb was set (Phase 83c): its response's file (or `generated`
    /// and its seconds), and how much is mixed in; `None` turns it off.
    Convolution {
        bus: Bus,
        response: Option<String>,
        mix: f32,
    },
    /// A control bus's envelope was gated on or off on a frame (Phase 83e).
    ControlGate { name: String, on: bool, frame: u64 },
    /// A control bus was set to a value on a frame.
    ControlSet {
        name: String,
        value: f32,
        frame: u64,
    },
    /// A sound was asked to start on the music's next beat or bar (Phase 83e).
    Quantized {
        handle: SoundHandle,
        bus: Bus,
        path: PathBuf,
        volume: f32,
        quantize: Quantize,
        frame: u64,
    },
}

/// The words a report line gives filter settings: the low-pass and the high-pass, then the EQ
/// bands when any is not flat.
fn filter_words(filter: &FilterSettings) -> String {
    let mut words = format!(
        "lp {} hp {}",
        number(filter.low_pass),
        number(filter.high_pass)
    );
    if filter.eq.iter().any(|band| band.gain_db != 0.0) {
        for band in filter.eq {
            words += &format!(
                " eq {} {} {}",
                number(band.freq),
                number(band.gain_db),
                number(band.q)
            );
        }
    }
    words
}

impl AudioEvent {
    /// The report line for this event, with `root` stripped off any path and separators made
    /// `/`, or `None` for an event a report already has.
    ///
    /// A one-shot on the default bus is left out: it is in [`Audio::played`], which is where
    /// the report's sound lines have always come from, and printing it twice would change
    /// every report that has ever been written. A one-shot sent to another bus does get a
    /// line, because which bus it went to is otherwise invisible.
    pub fn to_line(&self, root: &Path) -> Option<String> {
        let file = |path: &PathBuf| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
        };
        Some(match self {
            AudioEvent::OneShot { bus, .. } if *bus == Bus::Sfx => return None,
            AudioEvent::OneShot { bus, path, volume } => {
                format!("sound {bus} {} {}", file(path), number(*volume))
            }
            AudioEvent::LoopStart {
                handle,
                bus,
                path,
                volume,
            } => format!(
                "loop {handle} start {bus} {} {}",
                file(path),
                number(*volume)
            ),
            AudioEvent::Volume { handle, volume } => {
                format!("loop {handle} volume {}", number(*volume))
            }
            AudioEvent::Pitch { handle, rate } => format!("loop {handle} pitch {}", number(*rate)),
            AudioEvent::Fade {
                handle,
                volume,
                seconds,
            } => format!(
                "loop {handle} fade {} {}",
                number(*volume),
                number(*seconds)
            ),
            AudioEvent::Stop { handle, seconds } if *seconds <= 0.0 => {
                format!("loop {handle} stop")
            }
            AudioEvent::Stop { handle, seconds } => {
                format!("loop {handle} stop {}", number(*seconds))
            }
            AudioEvent::BusVolume { bus, volume } => format!("bus {bus} {}", number(*volume)),
            AudioEvent::BusReverb {
                bus,
                reverb,
                seconds,
            } if reverb.is_off() => format!("bus {bus} reverb off {}", number(*seconds)),
            AudioEvent::BusReverb {
                bus,
                reverb,
                seconds,
            } => format!(
                "bus {bus} reverb {} {} {} {} {}",
                number(reverb.mix),
                number(reverb.feedback),
                number(reverb.damping),
                number(reverb.pre_delay),
                number(*seconds)
            ),
            AudioEvent::Spatial {
                handle,
                bus,
                path,
                volume,
                position,
                spatial,
                looping,
            } => format!(
                "spatial {handle} {} {bus} {} {} at {} {} {} range {} {} {}",
                if *looping { "loop" } else { "once" },
                file(path),
                number(*volume),
                number(position.x),
                number(position.y),
                number(position.z),
                number(spatial.min_distance),
                number(spatial.max_distance),
                spatial.rolloff.label()
            ),
            AudioEvent::Attach { handle, entity } => format!("spatial {handle} attach {entity}"),
            AudioEvent::BusFilter {
                bus,
                filter,
                seconds,
            } => format!(
                "bus {bus} filter {} {}",
                filter_words(filter),
                number(*seconds)
            ),
            AudioEvent::VoiceFilter {
                handle,
                filter,
                seconds,
            } => format!(
                "loop {handle} filter {} {}",
                filter_words(filter),
                number(*seconds)
            ),
            AudioEvent::Snapshot {
                name,
                weight,
                seconds,
            } => format!("snapshot {name} {} {}", number(*weight), number(*seconds)),
            AudioEvent::Container {
                handle,
                container,
                bus,
                path,
                volume,
                pitch,
                position,
                frame,
            } => {
                let mut line = format!(
                    "container {handle} {container} {bus} {} {} {}",
                    file(path),
                    number(*volume),
                    number(*pitch)
                );
                if let Some(p) = position {
                    line += &format!(" at {} {} {}", number(p.x), number(p.y), number(p.z));
                }
                line + &format!(" frame {frame}")
            }
            AudioEvent::Occlusion {
                handle,
                target,
                frame,
            } => format!("occlusion {handle} {} frame {frame}", number(*target)),
            AudioEvent::Duck {
                bus,
                gain_db,
                frame,
            } => format!("duck {bus} {} frame {frame}", number(*gain_db)),
            AudioEvent::VoiceVirtual { handle } => format!("voice {handle} virtual"),
            AudioEvent::MusicPlay {
                track,
                quantize,
                fade,
            } => format!("music play {track} {} {}", quantize.name(), number(*fade)),
            AudioEvent::MusicStinger {
                path,
                quantize,
                volume,
            } => format!(
                "music stinger {} {} {}",
                file(path),
                quantize.name(),
                number(*volume)
            ),
            AudioEvent::MusicIntensity { value, seconds } => {
                format!("music intensity {} {}", number(*value), number(*seconds))
            }
            AudioEvent::MusicStop { quantize, fade } => {
                format!("music stop {} {}", quantize.name(), number(*fade))
            }
            AudioEvent::Synth {
                handle,
                bus,
                path,
                volume,
            } => format!("synth {handle} {} {bus} {}", file(path), number(*volume)),
            AudioEvent::SynthSet {
                handle,
                parameter,
                value,
            } => format!("synth {handle} set {parameter} {}", number(*value)),
            AudioEvent::SynthTrigger { handle, trigger } => {
                format!("synth {handle} trigger {trigger}")
            }
            AudioEvent::VoiceReal { handle, offset } => {
                format!("voice {handle} real {}", number(*offset as f32))
            }
            AudioEvent::Shape { handle, shape } => {
                format!("spatial {handle} shape {}", shape_words(shape))
            }
            AudioEvent::Convolution { bus, response, mix } => match response {
                Some(response) => format!("bus {bus} convolution {response} {}", number(*mix)),
                None => format!("bus {bus} convolution off"),
            },
            AudioEvent::ControlGate { name, on, frame } => format!(
                "control {name} gate {} frame {frame}",
                if *on { "on" } else { "off" }
            ),
            AudioEvent::ControlSet { name, value, frame } => {
                format!("control {name} set {} frame {frame}", number(*value))
            }
            AudioEvent::Quantized {
                handle,
                bus,
                path,
                volume,
                quantize,
                frame,
            } => format!(
                "quantized {handle} {bus} {} {} {} frame {frame}",
                file(path),
                number(*volume),
                quantize.name()
            ),
        })
    }
}

/// The words a report line gives a sound's shape.
fn shape_words(shape: &SourceShape) -> String {
    let v = |v: Vec3| format!("{} {} {}", number(v.x), number(v.y), number(v.z));
    let q = |q: ackee_core::math::Quat| {
        format!(
            "{} {} {} {}",
            number(q.x),
            number(q.y),
            number(q.z),
            number(q.w)
        )
    };
    match *shape {
        SourceShape::Point => "point".into(),
        SourceShape::Sphere { radius } => format!("sphere {}", number(radius)),
        SourceShape::Box {
            half_extents,
            rotation,
        } => format!("box {} {}", v(half_extents), q(rotation)),
        SourceShape::Capsule {
            radius,
            half_height,
            rotation,
        } => format!(
            "capsule {} {} {}",
            number(radius),
            number(half_height),
            q(rotation)
        ),
        SourceShape::Cone {
            forward,
            inner,
            outer,
            outer_gain,
        } => format!(
            "cone {} {} {} {}",
            v(forward),
            number(inner),
            number(outer),
            number(outer_gain)
        ),
    }
}

/// A number in a report line: rounded to a thousandth, so that a volume a controller worked
/// out reads `0.3` rather than the seventeen digits an `f32` prints in full, and two runs that
/// worked out the same number print the same text.
fn number(value: f32) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    format!("{rounded}")
}

enum Command {
    /// A stream fed from the game (Phase 61c).
    Stream {
        bus: Bus,
        stream: stream::PcmStream,
    },
    /// A sound made elsewhere: a synth (Phase 64).
    Custom {
        bus: Bus,
        sound: Box<dyn kira::sound::Sound>,
    },
    Play {
        bus: Bus,
        path: PathBuf,
        volume: f32,
    },
    PlayLoop {
        handle: SoundHandle,
        bus: Bus,
        path: PathBuf,
        volume: f32,
    },
    SetVolume {
        handle: SoundHandle,
        volume: f32,
        seconds: f32,
    },
    SetPitch {
        handle: SoundHandle,
        rate: f32,
    },
    Stop {
        handle: SoundHandle,
        seconds: f32,
    },
    /// A bus's volume, snapshots applied, eased over a time.
    BusVolume {
        bus: Bus,
        volume: f32,
        seconds: f32,
    },
    /// A bus's filters, snapshots applied, eased over a time.
    BusFilter {
        bus: Bus,
        filter: FilterSettings,
        seconds: f32,
    },
    /// A project's bus, made a sub-track of its parent's.
    AddBus {
        bus: Bus,
        parent: Bus,
    },
    /// A bus ducks under another (none to stop).
    Duck {
        bus: Bus,
        key: Option<Bus>,
        settings: DuckSettings,
    },
    Dynamics(MasterDynamics),
    VoiceFilter {
        handle: SoundHandle,
        filter: FilterSettings,
        seconds: f32,
    },
    BusReverb {
        bus: Bus,
        reverb: ReverbSettings,
        seconds: f32,
    },
    PlayAt {
        handle: SoundHandle,
        bus: Bus,
        path: PathBuf,
        volume: f32,
        position: Vec3,
        spatial: Spatial,
        looping: bool,
    },
    Position {
        handle: SoundHandle,
        position: Vec3,
    },
    Listener(Listener),
    OcclusionSettings(OcclusionSettings),
    Velocity {
        handle: SoundHandle,
        velocity: Vec3,
    },
    Doppler(f32),
    /// A container's voice (Phase 40d), from `offset` seconds into its file.
    PlayVoice {
        handle: SoundHandle,
        bus: Bus,
        path: PathBuf,
        volume: f32,
        pitch: f32,
        place: Option<(Vec3, Spatial)>,
        looping: bool,
        offset: f64,
    },
    /// Stop mixing a voice and keep what it needs to start again.
    ParkVoice {
        handle: SoundHandle,
    },
    /// Start a parked voice again, `offset` seconds into its file.
    UnparkVoice {
        handle: SoundHandle,
        offset: f64,
    },
    /// Play a music track's stems (Phase 40e).
    MusicPlay {
        track: MusicTrack,
        quantize: Quantize,
        fade: f32,
    },
    MusicStinger {
        path: PathBuf,
        quantize: Quantize,
        volume: f32,
    },
    MusicIntensity {
        value: f32,
        seconds: f32,
    },
    MusicStop {
        quantize: Quantize,
        fade: f32,
    },
    Occlusion {
        handle: SoundHandle,
        occlusion: f32,
        route: Option<Route>,
    },
    /// Sounds larger than this many bytes stream (Phase 39b).
    StreamOver(Option<u64>),
    /// A positional sound's shape (Phase 83c).
    Shape {
        handle: SoundHandle,
        shape: SourceShape,
    },
    /// The air's absorption (Phase 83c).
    Air(AirAbsorption),
    /// Binaural sound for headphones on or off (Phase 83c): voices started from now on.
    Hrtf(bool),
    /// A bus's convolution reverb, made on the calling thread (Phase 83c).
    Convolution {
        bus: Bus,
        convolver: Option<Box<convolution::Convolver>>,
        mix: f32,
    },
    /// A sound started on the music's next beat or bar (Phase 83e).
    PlayQuantized {
        bus: Bus,
        path: PathBuf,
        volume: f32,
        quantize: Quantize,
    },
    /// A control bus's factors on a voice's volume and pitch (Phase 83e).
    Modulate {
        handle: SoundHandle,
        volume: f32,
        pitch: f32,
    },
    Shutdown,
}

/// A music track (Phase 40e): stems played together at a tempo, each faded by the music's
/// intensity across its own range or always at full.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicTrack {
    /// What the report calls it: its asset.
    pub name: String,
    pub tempo: Tempo,
    /// The bus the music plays on (the first track's, for the whole run).
    pub bus: Bus,
    pub stems: Vec<(PathBuf, Option<(f32, f32)>)>,
}

/// A voice a sound container plays (Phase 40d), with what the engine chose for it.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainerVoice {
    pub handle: SoundHandle,
    /// The container's asset, as the report names it.
    pub container: String,
    /// The container's number and its limit on voices mixed at once.
    pub group: u32,
    pub limit: u32,
    /// Higher keeps playing when there are too many.
    pub priority: u8,
    pub bus: Bus,
    /// The file chosen.
    pub path: PathBuf,
    pub volume: f32,
    pub pitch: f32,
    /// Where it plays, for a positional container.
    pub place: Option<(Vec3, Spatial)>,
    pub looping: bool,
    /// The file's length in seconds.
    pub length: f64,
}

/// What the record keeps for each bus.
#[derive(Debug, Clone, PartialEq)]
struct BusState {
    /// The volume gameplay (or the player) set.
    volume: f32,
    /// Where the reverb was last sent.
    reverb: ReverbSettings,
    /// Gameplay's filters, easing from `filter_from` to `filter_to`.
    filter_from: FilterSettings,
    filter_to: FilterSettings,
    filter_blend: Blend,
    /// What the device was last sent, snapshots applied.
    sent: BusMix,
}

impl Default for BusState {
    fn default() -> Self {
        Self {
            volume: 1.0,
            reverb: ReverbSettings::OFF,
            filter_from: FilterSettings::OFF,
            filter_to: FilterSettings::OFF,
            filter_blend: Blend::new(1.0, 1.0, 0.0),
            sent: BusMix {
                volume: 1.0,
                filter: FilterSettings::OFF,
            },
        }
    }
}

impl BusState {
    /// Gameplay's filters now, part way through any ease.
    fn filter(&self) -> FilterSettings {
        if self.filter_blend.done() {
            self.filter_to
        } else {
            self.filter_from
                .lerp(self.filter_to, self.filter_blend.value())
        }
    }

    /// The ease's length as recorded: 0 when it arrives at once.
    fn filter_blend_seconds(&self) -> f32 {
        if self.filter_blend.done() {
            0.0
        } else {
            self.filter_blend.seconds() as f32
        }
    }
}

pub struct Audio {
    sender: Option<Sender<Command>>,
    thread: Option<std::thread::JoinHandle<()>>,
    played: Vec<PlayedSound>,
    events: Vec<AudioEvent>,
    /// The next loop id. A counter, on the calling thread, so the ids of a run do not depend
    /// on whether there is a device or on when the audio thread got round to the request.
    next_handle: u32,
    /// The loops that have been started and not stopped, for [`Audio::is_playing`].
    live: HashSet<SoundHandle>,
    /// Each bus's state, by [`Bus::index`].
    buses: Vec<BusState>,
    /// The project's snapshots, by name.
    snapshots: BTreeMap<String, Snapshot>,
    /// Each snapshot's weight, by name, for the snapshots that have been asked for.
    snapshot_weights: BTreeMap<String, Blend>,
    /// Where positional sounds are heard from.
    listener: Listener,
    /// What occlusion does (Phase 40b).
    occlusion: OcclusionSettings,
    /// The Doppler scale (Phase 40c).
    doppler: f32,
    /// The containers' voices and the clock they are kept in time by (Phase 40d).
    voices: Voices,
    clock: f64,
    /// The music track last asked for and the intensity's target (Phase 40e).
    music: Option<String>,
    intensity: f32,
    /// The positional sounds the record still has: loops until they are stopped, one-shots
    /// until the device says they ended.
    spatial: BTreeMap<SoundHandle, SpatialSound>,
    /// The positional sounds the device finished, sent back from the audio thread (behind a
    /// lock only so that the resource is `Sync`).
    finished: Option<std::sync::Mutex<Receiver<SoundHandle>>>,
    /// Where the music is, written by the audio thread (Phase 64).
    music_clock: Arc<music::MusicClock>,
    /// The frame the engine says it is, for the report lines that name one.
    frame: u64,
    /// The project's ducking as the record follows it (Phase 40a), and what each bus plays into.
    ducks: Vec<RecordDuck>,
    parents: BTreeMap<Bus, Bus>,
    /// The sounds playing on buses that key a duck, as loud as they peak.
    keyed: Vec<KeyedSound>,
    /// Each keyed file's length in seconds and its peak, decoded once; `None` for a file that
    /// cannot be decoded or that streams.
    clips: HashMap<PathBuf, Option<(f64, f32)>>,
    /// Sounds larger than this stream, as the audio thread was told.
    stream_over: Option<u64>,
    /// Each loop's or positional sound's own filters, as last sent.
    voice_filters: BTreeMap<SoundHandle, FilterSettings>,
    /// What the debugger shows of each voice (Phase 83a), and the last one-shots started.
    sources: BTreeMap<SoundHandle, debug::SourceInfo>,
    recent_one_shots: VecDeque<(PathBuf, Bus, f32, u64)>,
    /// The device's meters, one per bus.
    levels: Option<Arc<Levels>>,
    /// Positional sounds' shapes, the air, and whether voices are binaural (Phase 83c).
    shapes: BTreeMap<SoundHandle, SourceShape>,
    air: AirAbsorption,
    hrtf: bool,
    /// Control buses (Phase 83e), and the factors last sent for each voice they move.
    modulation: Modulation,
    modulated_voices: BTreeMap<SoundHandle, (f32, f32)>,
}

/// One-shots the debugger remembers (Phase 83a).
const RECENT_ONE_SHOTS: usize = 32;

/// A sound counted towards its bus's level by the record's ducking (Phase 40a).
#[derive(Debug, Clone, PartialEq)]
struct KeyedSound {
    bus: Bus,
    /// A loop's, a positional sound's or a container voice's handle; none for a one-shot.
    handle: Option<SoundHandle>,
    /// Its file's peak, linear.
    peak: f32,
    /// Its own volume.
    volume: f32,
    /// When it ends on the record's clock; `None` for one that plays until it is stopped.
    until: Option<f64>,
}

/// One `[[audio.duck]]` as the record follows it: where its gain is and where it is heading.
#[derive(Debug, Clone, PartialEq)]
struct RecordDuck {
    bus: Bus,
    key: Bus,
    settings: DuckSettings,
    gain_db: f32,
    target_db: f32,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio")
            .field("output", &self.sender.is_some())
            .field("played", &self.played.len())
            .field("events", &self.events.len())
            .field("loops", &self.live.len())
            .finish()
    }
}

impl Audio {
    /// Starts audio output on the default device, falling back to silent if unavailable.
    pub fn new() -> Self {
        Self::with_cache_budget(DEFAULT_CACHE_BUDGET)
    }

    /// [`Audio::new`] with a decoded-sound cache of `budget` bytes (see [`DEFAULT_CACHE_BUDGET`]).
    pub fn with_cache_budget(budget: usize) -> Self {
        let (sender, receiver) = channel();
        let (ready_send, ready_recv) = channel();
        let (finished_send, finished_recv) = channel();
        let music_clock: Arc<music::MusicClock> = Arc::default();
        let thread_clock = music_clock.clone();
        let levels = Levels::new();
        let thread_levels = levels.clone();
        let thread = std::thread::Builder::new()
            .name("ackee-audio".into())
            .spawn(move || {
                audio_thread(
                    receiver,
                    ready_send,
                    finished_send,
                    budget,
                    thread_clock,
                    thread_levels,
                )
            })
            .ok();
        match (thread, ready_recv.recv()) {
            (Some(thread), Ok(true)) => {
                let mut audio = Self::silent();
                audio.levels = Some(levels);
                audio.music_clock = music_clock;
                audio.sender = Some(sender);
                audio.thread = Some(thread);
                audio.finished = Some(std::sync::Mutex::new(finished_recv));
                audio
            }
            (thread, _) => {
                if let Some(thread) = thread {
                    let _ = thread.join();
                }
                Self::silent()
            }
        }
    }

    /// Records sounds without playing them.
    pub fn silent() -> Self {
        Self {
            sender: None,
            thread: None,
            played: Vec::new(),
            events: Vec::new(),
            next_handle: 1,
            live: HashSet::new(),
            buses: vec![BusState::default(); MAX_BUSES],
            snapshots: BTreeMap::new(),
            snapshot_weights: BTreeMap::new(),
            listener: Listener::default(),
            occlusion: OcclusionSettings::default(),
            doppler: 1.0,
            voices: Voices::default(),
            clock: 0.0,
            music: None,
            intensity: 0.0,
            spatial: BTreeMap::new(),
            finished: None,
            music_clock: Arc::default(),
            frame: 0,
            ducks: Vec::new(),
            parents: BTreeMap::new(),
            keyed: Vec::new(),
            clips: HashMap::new(),
            stream_over: None,
            voice_filters: BTreeMap::new(),
            sources: BTreeMap::new(),
            recent_one_shots: VecDeque::new(),
            levels: None,
            shapes: BTreeMap::new(),
            air: AirAbsorption::default(),
            hrtf: false,
            modulation: Modulation::default(),
            modulated_voices: BTreeMap::new(),
        }
    }

    /// Tells the record which frame it is: the frame the report lines that name one carry
    /// (containers, occlusion, ducking). The engine sets it from its clock before it plays
    /// anything in a frame.
    pub fn set_frame(&mut self, frame: u64) {
        self.frame = frame;
    }

    /// The frame the record was last told it is.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Whether sounds reach an audio device.
    pub fn has_output(&self) -> bool {
        self.sender.is_some()
    }

    /// Plays a sound file on [`Bus::Sfx`]. `volume` is linear (1.0 = unchanged).
    pub fn play(&mut self, path: impl AsRef<Path>, volume: f32) {
        self.play_on(Bus::Sfx, path, volume);
    }

    /// Plays a sound file on `bus`.
    pub fn play_on(&mut self, bus: Bus, path: impl AsRef<Path>, volume: f32) {
        let path = path.as_ref().to_path_buf();
        self.played.push(PlayedSound {
            path: path.clone(),
            volume,
        });
        self.events.push(AudioEvent::OneShot {
            bus,
            path: path.clone(),
            volume,
        });
        if self.recent_one_shots.len() == RECENT_ONE_SHOTS {
            self.recent_one_shots.pop_front();
        }
        self.recent_one_shots
            .push_back((path.clone(), bus, volume, self.frame));
        self.key(bus, None, &path, volume, 1.0, false);
        self.send(Command::Play { bus, path, volume });
    }

    /// The next loop id, without starting anything.
    ///
    /// Gameplay that asks for a loop through the engine's request queue needs the id in the
    /// same call it asked in, before the engine gets round to starting the sound; it takes one
    /// from here and passes it to [`Audio::play_loop_with_handle`] later.
    pub fn next_handle(&mut self) -> SoundHandle {
        let handle = SoundHandle(self.next_handle);
        self.next_handle += 1;
        handle
    }

    /// Starts a sound looping over its whole length on [`Bus::Sfx`], and returns its handle.
    pub fn play_loop(&mut self, path: impl AsRef<Path>, volume: f32) -> SoundHandle {
        self.play_loop_on(Bus::Sfx, path, volume)
    }

    /// Starts a sound looping on `bus`, and returns its handle.
    pub fn play_loop_on(&mut self, bus: Bus, path: impl AsRef<Path>, volume: f32) -> SoundHandle {
        let handle = self.next_handle();
        self.play_loop_with_handle(handle, bus, path, volume);
        handle
    }

    /// Starts a loop under an id taken earlier from [`Audio::next_handle`].
    pub fn play_loop_with_handle(
        &mut self,
        handle: SoundHandle,
        bus: Bus,
        path: impl AsRef<Path>,
        volume: f32,
    ) {
        let path = path.as_ref().to_path_buf();
        self.events.push(AudioEvent::LoopStart {
            handle,
            bus,
            path: path.clone(),
            volume,
        });
        self.remember(
            handle,
            debug::VoiceKind::Loop,
            &path,
            bus,
            volume,
            1.0,
            true,
        );
        self.live.insert(handle);
        self.key(bus, Some(handle), &path, volume, 1.0, true);
        self.send(Command::PlayLoop {
            handle,
            bus,
            path,
            volume,
        });
    }

    /// Plays a sound made elsewhere on `bus`: a synth's voice (Phase 64). What it plays is up
    /// to it; the record is the caller's to write ([`Audio::note`]). Without a device it is
    /// dropped.
    pub fn play_custom(&mut self, bus: Bus, sound: Box<dyn kira::sound::Sound>) {
        self.send(Command::Custom { bus, sound });
    }

    /// Writes an event in the record without doing anything: what a caller that plays
    /// through [`Audio::play_custom`] tells the report.
    pub fn note(&mut self, event: AudioEvent) {
        match &event {
            AudioEvent::Synth {
                handle,
                bus,
                path,
                volume,
            } => {
                let path = path.clone();
                self.remember(
                    *handle,
                    debug::VoiceKind::Synth,
                    &path,
                    *bus,
                    *volume,
                    1.0,
                    true,
                );
            }
            AudioEvent::Stop { handle, .. } => {
                self.sources.remove(handle);
            }
            _ => {}
        }
        self.events.push(event);
    }

    /// Writes down what the debugger shows of a voice (Phase 83a).
    #[expect(clippy::too_many_arguments, reason = "one call per kind of voice")]
    fn remember(
        &mut self,
        handle: SoundHandle,
        kind: debug::VoiceKind,
        path: &Path,
        bus: Bus,
        volume: f32,
        pitch: f32,
        looping: bool,
    ) {
        self.sources.insert(
            handle,
            debug::SourceInfo {
                kind,
                path: path.to_owned(),
                bus,
                volume,
                pitch,
                frame: self.frame,
                start: self.clock,
                looping,
            },
        );
    }

    /// Where the music is, for synth clocks that follow it (Phase 64).
    pub fn music_clock(&self) -> Arc<music::MusicClock> {
        self.music_clock.clone()
    }

    /// Opens a stream on `bus` that the game feeds samples to, a player's voice (Phase 61c).
    /// It is not part of the record: what players say is not part of the game. Without a
    /// device it takes samples and plays nothing.
    pub fn open_stream(&mut self, bus: Bus) -> stream::PcmStream {
        let stream = stream::PcmStream::new();
        self.send(Command::Stream {
            bus,
            stream: stream.clone(),
        });
        stream
    }

    /// Plays a sound at `position` on `bus` under an id taken from [`Audio::next_handle`],
    /// heard from the [`Listener`] as `spatial` says; a loop when `looping`, stopped like any
    /// other with [`Audio::stop`].
    #[allow(clippy::too_many_arguments)]
    pub fn play_at(
        &mut self,
        handle: SoundHandle,
        bus: Bus,
        path: impl AsRef<Path>,
        position: Vec3,
        volume: f32,
        spatial: Spatial,
        looping: bool,
    ) {
        let path = path.as_ref().to_path_buf();
        let spatial = spatial.clamped();
        self.events.push(AudioEvent::Spatial {
            handle,
            bus,
            path: path.clone(),
            volume,
            position,
            spatial,
            looping,
        });
        if looping {
            self.live.insert(handle);
        }
        self.remember(
            handle,
            debug::VoiceKind::Positional,
            &path,
            bus,
            volume,
            1.0,
            looping,
        );
        self.spatial.insert(
            handle,
            SpatialSound {
                bus,
                position,
                volume,
                spatial,
                looping,
                occlusion: 0.0,
                route: None,
                velocity: Vec3::ZERO,
            },
        );
        self.forget_old_one_shots();
        self.key(bus, Some(handle), &path, volume, 1.0, looping);
        self.send(Command::PlayAt {
            handle,
            bus,
            path,
            volume,
            position,
            spatial,
            looping,
        });
    }

    /// Moves a positional sound. A handle that names none is ignored, and the move is not a
    /// report line: a sound on a moving entity moves every frame.
    pub fn set_position(&mut self, handle: SoundHandle, position: Vec3) {
        let Some(sound) = self.spatial.get_mut(&handle) else {
            return;
        };
        if sound.position == position {
            return;
        }
        sound.position = position;
        self.send(Command::Position { handle, position });
    }

    /// Records that a positional sound follows an entity, named as the report names it.
    pub fn note_attached(&mut self, handle: SoundHandle, entity: impl Into<String>) {
        self.events.push(AudioEvent::Attach {
            handle,
            entity: entity.into(),
        });
    }

    /// Moves the listener, which every positional sound is heard from.
    pub fn set_listener(&mut self, listener: Listener) {
        if self.listener == listener {
            return;
        }
        self.listener = listener;
        self.send(Command::Listener(listener));
    }

    /// Moves the listener and every positional sound by `-delta`, velocities untouched: a
    /// floating origin's rebase (Phase 55c), which nobody hears.
    pub fn shift_origin(&mut self, delta: Vec3) {
        let handles: Vec<SoundHandle> = self.spatial.keys().copied().collect();
        for handle in handles {
            if let Some(position) = self.spatial.get(&handle).map(|s| s.position) {
                self.set_position(handle, position - delta);
            }
        }
        let listener = Listener {
            position: self.listener.position - delta,
            ..self.listener
        };
        self.set_listener(listener);
    }

    /// Where positional sounds are heard from.
    pub fn listener(&self) -> Listener {
        self.listener
    }

    /// A positional sound the record still has.
    pub fn spatial_sound(&self, handle: SoundHandle) -> Option<&SpatialSound> {
        self.spatial.get(&handle)
    }

    /// The positional sounds the record still has, oldest first.
    pub fn spatial_handles(&self) -> impl Iterator<Item = SoundHandle> + '_ {
        self.spatial.keys().copied()
    }

    /// What a positional sound sounds like from the listener now: the gains the device plays,
    /// its occlusion and its way through the rooms included.
    pub fn spatial_mix(&self, handle: SoundHandle) -> Option<SpatialMix> {
        let sound = self.spatial.get(&handle)?;
        Some(spatial::mix_shaped(
            &self.listener,
            sound.position,
            sound.volume,
            &sound.spatial,
            &Heard {
                route: sound.route,
                gain: self.occlusion.gain(sound.occlusion),
                velocity: sound.velocity,
                doppler: self.doppler,
            },
            &self.shapes.get(&handle).copied().unwrap_or_default(),
            &self.air,
        ))
    }

    /// Sets how fast a positional sound is moving, for its Doppler shift. The engine sets it
    /// every frame for sounds that follow an entity.
    pub fn set_velocity(&mut self, handle: SoundHandle, velocity: Vec3) {
        let velocity = if velocity.is_finite() {
            velocity
        } else {
            Vec3::ZERO
        };
        let Some(sound) = self.spatial.get_mut(&handle) else {
            return;
        };
        if sound.velocity == velocity {
            return;
        }
        sound.velocity = velocity;
        self.send(Command::Velocity { handle, velocity });
    }

    /// Scales every Doppler shift: 1 (the default) is the physical amount, 0 none. Games
    /// often want less than physics gives, so a passing car does not sound like a siren.
    pub fn set_doppler(&mut self, scale: f32) {
        let scale = if scale.is_finite() {
            scale.max(0.0)
        } else {
            1.0
        };
        self.doppler = scale;
        self.send(Command::Doppler(scale));
    }

    /// The Doppler scale.
    pub fn doppler(&self) -> f32 {
        self.doppler
    }

    /// Sets what occlusion does to a sound all the way behind a wall.
    pub fn set_occlusion_settings(&mut self, settings: OcclusionSettings) {
        self.occlusion = settings;
        self.send(Command::OcclusionSettings(settings));
    }

    /// What occlusion does to a sound all the way behind a wall.
    pub fn occlusion_settings(&self) -> OcclusionSettings {
        self.occlusion
    }

    /// Sets how far a wall is in the way of a positional sound (0 to 1) and its way through the
    /// rooms. The engine sets both every fixed tick; they are not report lines, since they
    /// follow from where things are.
    pub fn set_occlusion(&mut self, handle: SoundHandle, occlusion: f32, route: Option<Route>) {
        let occlusion = if occlusion.is_finite() {
            occlusion.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let Some(sound) = self.spatial.get_mut(&handle) else {
            return;
        };
        if sound.occlusion == occlusion && sound.route == route {
            return;
        }
        sound.occlusion = occlusion;
        sound.route = route;
        self.send(Command::Occlusion {
            handle,
            occlusion,
            route,
        });
    }

    /// Forgets the positional one-shots the device has finished. The engine calls it once a
    /// frame; without a device, one-shots are forgotten oldest first past a limit instead.
    pub fn poll(&mut self) {
        let Some(finished) = &self.finished else {
            return;
        };
        let done: Vec<SoundHandle> = finished
            .lock()
            .map(|finished| finished.try_iter().collect())
            .unwrap_or_default();
        for handle in done {
            if self
                .spatial
                .get(&handle)
                .is_some_and(|sound| !sound.looping)
            {
                self.spatial.remove(&handle);
            }
        }
    }

    fn forget_old_one_shots(&mut self) {
        let one_shots = self.spatial.values().filter(|s| !s.looping).count();
        if one_shots <= MAX_TRACKED_ONE_SHOTS {
            return;
        }
        let excess = one_shots - MAX_TRACKED_ONE_SHOTS;
        let oldest: Vec<SoundHandle> = self
            .spatial
            .iter()
            .filter(|(_, sound)| !sound.looping)
            .map(|(handle, _)| *handle)
            .take(excess)
            .collect();
        for handle in oldest {
            self.spatial.remove(&handle);
        }
    }

    /// Sets a loop's volume at once.
    pub fn set_volume(&mut self, handle: SoundHandle, volume: f32) {
        if let Some(source) = self.sources.get_mut(&handle) {
            source.volume = volume;
        }
        if let Some(sound) = self.spatial.get_mut(&handle) {
            sound.volume = volume;
        }
        self.rekey(handle, volume);
        self.events.push(AudioEvent::Volume { handle, volume });
        self.send(Command::SetVolume {
            handle,
            volume,
            seconds: 0.0,
        });
    }

    /// Sends a loop's volume towards `volume` over `seconds`.
    pub fn fade_to(&mut self, handle: SoundHandle, volume: f32, seconds: f32) {
        // The record takes the target at once: it has no clock to fade by.
        if let Some(sound) = self.spatial.get_mut(&handle) {
            sound.volume = volume;
        }
        self.rekey(handle, volume);
        self.events.push(AudioEvent::Fade {
            handle,
            volume,
            seconds,
        });
        self.send(Command::SetVolume {
            handle,
            volume,
            seconds,
        });
    }

    /// Sets a loop's playback rate: 1.0 is the file's own pitch, 2.0 an octave up and twice
    /// as fast.
    pub fn set_pitch(&mut self, handle: SoundHandle, rate: f32) {
        if let Some(source) = self.sources.get_mut(&handle) {
            source.pitch = rate;
        }
        self.events.push(AudioEvent::Pitch { handle, rate });
        self.send(Command::SetPitch { handle, rate });
    }

    /// Stops a loop, fading out over `seconds` first (0 to stop at once).
    pub fn stop(&mut self, handle: SoundHandle, seconds: f32) {
        self.events.push(AudioEvent::Stop { handle, seconds });
        self.live.remove(&handle);
        self.spatial.remove(&handle);
        self.sources.remove(&handle);
        self.shapes.remove(&handle);
        self.modulated_voices.remove(&handle);
        self.voice_filters.remove(&handle);
        self.keyed.retain(|k| k.handle != Some(handle));
        self.send(Command::Stop { handle, seconds });
        if self.voices.remove(handle) {
            self.settle_voices();
        }
    }

    /// Whether a loop has been started and not stopped.
    ///
    /// Best-effort, and deliberately answered from the record rather than the device: a sound
    /// the mixer dropped (the track ran out of room) still reads as playing, and the answer is
    /// the same with no device at all, which is what a replay needs.
    pub fn is_playing(&self, handle: SoundHandle) -> bool {
        self.live.contains(&handle)
    }

    fn bus(&self, bus: Bus) -> &BusState {
        &self.buses[(bus.index() as usize).min(MAX_BUSES - 1)]
    }

    fn bus_mut(&mut self, bus: Bus) -> &mut BusState {
        &mut self.buses[(bus.index() as usize).min(MAX_BUSES - 1)]
    }

    /// Sets a bus's volume. It multiplies what is playing on it; a snapshot playing multiplies
    /// it again.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.bus_mut(bus).volume = volume;
        self.events.push(AudioEvent::BusVolume { bus, volume });
        self.send_mix(bus, 0.0);
    }

    /// A bus's volume as last set (1 until it is), without snapshots.
    pub fn bus_volume(&self, bus: Bus) -> f32 {
        self.bus(bus).volume
    }

    /// Sends a bus's filters towards `filter` over `seconds` (at once for 0), as time passes in
    /// [`Audio::advance`]. A snapshot playing applies on top.
    pub fn set_bus_filter(&mut self, bus: Bus, filter: FilterSettings, seconds: f32) {
        let filter = filter.clamped();
        let state = self.bus_mut(bus);
        state.filter_from = state.filter();
        state.filter_to = filter;
        state.filter_blend = Blend::new(0.0, 1.0, seconds);
        let seconds = state.filter_blend_seconds();
        self.events.push(AudioEvent::BusFilter {
            bus,
            filter,
            seconds,
        });
        if seconds <= 0.0 {
            self.send_mix(bus, 0.0);
        }
    }

    /// The filters gameplay last sent a bus towards, without snapshots.
    pub fn bus_filter(&self, bus: Bus) -> FilterSettings {
        self.bus(bus).filter_to
    }

    /// What a bus sounds like now: its volume and filters with every snapshot applied, as the
    /// device was last sent them.
    pub fn bus_mix(&self, bus: Bus) -> BusMix {
        self.mix_now(bus)
    }

    /// Sends a loop's or a positional sound's own filters towards `filter` over `seconds`.
    /// Occlusion uses this; so can gameplay (a radio's band-pass).
    pub fn set_voice_filter(&mut self, handle: SoundHandle, filter: FilterSettings, seconds: f32) {
        let filter = filter.clamped();
        let seconds = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        self.events.push(AudioEvent::VoiceFilter {
            handle,
            filter,
            seconds,
        });
        self.voice_filters.insert(handle, filter);
        self.send(Command::VoiceFilter {
            handle,
            filter,
            seconds,
        });
    }

    /// Sets up the project's mix: its buses, ducking, master dynamics and snapshots. Buses are
    /// added to what is there, so calling it again with more buses adds them; ducking, dynamics
    /// and snapshots are replaced.
    pub fn configure(&mut self, config: &MixConfig) -> Result<(), String> {
        let fixed: Vec<&str> = Bus::ALL.iter().map(|bus| bus.name()).collect();
        mix::validate(config, &fixed)?;
        for def in &config.buses {
            let bus = Bus::register(&def.name)?;
            let parent = Bus::parse(&def.parent).unwrap_or(Bus::Master);
            self.parents.insert(bus, parent);
            self.send(Command::AddBus { bus, parent });
        }
        self.ducks.clear();
        for bus in Bus::all() {
            self.send(Command::Duck {
                bus,
                key: None,
                settings: DuckSettings::default(),
            });
        }
        for duck in &config.ducks {
            let (Some(bus), Some(key)) = (Bus::parse(&duck.bus), Bus::parse(&duck.by)) else {
                continue;
            };
            self.ducks.push(RecordDuck {
                bus,
                key,
                settings: duck.settings,
                gain_db: 0.0,
                target_db: 0.0,
            });
            self.send(Command::Duck {
                bus,
                key: Some(key),
                settings: duck.settings,
            });
        }
        self.send(Command::Dynamics(config.master));
        self.snapshots = config.snapshots.clone();
        self.snapshot_weights
            .retain(|name, _| config.snapshots.contains_key(name));
        for bus in Bus::all() {
            self.send_mix(bus, 0.0);
        }
        Ok(())
    }

    /// Sends a snapshot towards `weight` (0 out, 1 all the way in) over `seconds`, as time
    /// passes in [`Audio::advance`]. A name the project has no snapshot for is refused.
    pub fn blend_snapshot(&mut self, name: &str, weight: f32, seconds: f32) -> Result<(), String> {
        if !self.snapshots.contains_key(name) {
            return Err(format!("no snapshot `{name}`"));
        }
        let weight = if weight.is_finite() {
            weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let now = self.snapshot_weight(name);
        let blend = Blend::new(now, weight, seconds);
        let seconds = if blend.done() { 0.0 } else { seconds };
        self.snapshot_weights.insert(name.to_owned(), blend);
        self.events.push(AudioEvent::Snapshot {
            name: name.to_owned(),
            weight,
            seconds,
        });
        if seconds <= 0.0 {
            for bus in Bus::all() {
                self.send_mix(bus, 0.0);
            }
        }
        Ok(())
    }

    /// How far in a snapshot is now, 0 to 1.
    pub fn snapshot_weight(&self, name: &str) -> f32 {
        self.snapshot_weights.get(name).map_or(0.0, Blend::value)
    }

    /// The snapshots the project has, by name.
    pub fn snapshot_names(&self) -> impl Iterator<Item = &str> {
        self.snapshots.keys().map(String::as_str)
    }

    /// Moves every snapshot blend and bus filter ease on by `dt` seconds and sends the device
    /// what changed, to ease to over the same time. The engine calls it once a frame.
    pub fn advance(&mut self, dt: f32) {
        let dt = if dt.is_finite() {
            f64::from(dt.max(0.0))
        } else {
            0.0
        };
        for blend in self.snapshot_weights.values_mut() {
            blend.advance(dt);
        }
        for state in &mut self.buses {
            state.filter_blend.advance(dt);
        }
        for bus in Bus::all() {
            self.send_mix(bus, dt as f32);
        }
        self.clock += dt;
        for handle in self.voices.end(self.clock) {
            self.live.remove(&handle);
            self.spatial.remove(&handle);
        }
        self.settle_voices();
        self.follow_ducks(dt);
    }

    /// Plays a voice of a sound container (Phase 40d): the engine has chosen its file, volume
    /// and pitch. It counts against its container's voice limit and the table's, and may start
    /// virtual (see [`voices`]). Stopped like a loop, with [`Audio::stop`].
    pub fn play_container(&mut self, voice: ContainerVoice) {
        let ContainerVoice {
            handle,
            container,
            group,
            limit,
            priority,
            bus,
            path,
            volume,
            pitch,
            place,
            looping,
            length,
        } = voice;
        let pitch = if pitch.is_finite() {
            pitch.clamp(0.125, 8.0)
        } else {
            1.0
        };
        self.events.push(AudioEvent::Container {
            handle,
            container,
            bus,
            path: path.clone(),
            volume,
            pitch,
            position: place.map(|(p, _)| p),
            frame: self.frame,
        });
        self.live.insert(handle);
        self.remember(
            handle,
            debug::VoiceKind::Container,
            &path,
            bus,
            volume,
            pitch,
            looping,
        );
        self.key(bus, Some(handle), &path, volume, pitch, looping);
        if let Some((position, spatial)) = place {
            // Kept until its voice ends by the clock, not by the device.
            self.spatial.insert(
                handle,
                SpatialSound {
                    bus,
                    position,
                    volume,
                    spatial: spatial.clamped(),
                    looping: true,
                    occlusion: 0.0,
                    route: None,
                    velocity: Vec3::ZERO,
                },
            );
        }
        self.voices.add(
            handle,
            VoiceEntry {
                group,
                limit: limit.max(1),
                priority,
                start: self.clock,
                length,
                pitch,
                looping,
                real: true,
            },
        );
        self.send(Command::PlayVoice {
            handle,
            bus,
            path,
            volume,
            pitch,
            place: place.map(|(p, s)| (p, s.clamped())),
            looping,
            offset: 0.0,
        });
        self.settle_voices();
    }

    /// Plays a music track, starting on `quantize` of the one playing (at once with none) and
    /// fading that one out over `fade` seconds from there (Phase 40e). The device times it to
    /// the sample; see [`music`].
    pub fn music_play(&mut self, track: MusicTrack, quantize: Quantize, fade: f32) {
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        self.events.push(AudioEvent::MusicPlay {
            track: track.name.clone(),
            quantize,
            fade,
        });
        self.music = Some(track.name.clone());
        self.send(Command::MusicPlay {
            track,
            quantize,
            fade,
        });
    }

    /// Plays a one-shot on `quantize` of the music playing, on the music's bus.
    pub fn music_stinger(&mut self, path: impl AsRef<Path>, quantize: Quantize, volume: f32) {
        let path = path.as_ref().to_path_buf();
        self.events.push(AudioEvent::MusicStinger {
            path: path.clone(),
            quantize,
            volume,
        });
        self.send(Command::MusicStinger {
            path,
            quantize,
            volume,
        });
    }

    /// Sends the music's intensity towards `value` (0 to 1) over `seconds`: stems fade in and
    /// out across their ranges as it moves.
    pub fn music_intensity(&mut self, value: f32, seconds: f32) {
        let value = if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let seconds = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        self.intensity = value;
        self.events
            .push(AudioEvent::MusicIntensity { value, seconds });
        self.send(Command::MusicIntensity { value, seconds });
    }

    /// Fades the music out over `fade` seconds from `quantize` of what is playing.
    pub fn music_stop(&mut self, quantize: Quantize, fade: f32) {
        let fade = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
        self.events.push(AudioEvent::MusicStop { quantize, fade });
        self.music = None;
        self.send(Command::MusicStop { quantize, fade });
    }

    /// The music track last asked for, until it is stopped.
    pub fn music_track(&self) -> Option<&str> {
        self.music.as_deref()
    }

    /// Where the music's intensity was last sent.
    pub fn music_intensity_target(&self) -> f32 {
        self.intensity
    }

    /// Whether a container's voice is being mixed; `None` for a handle that names none.
    pub fn voice_is_real(&self, handle: SoundHandle) -> Option<bool> {
        self.voices.get(handle).map(|v| v.real)
    }

    /// How far into its file a container's voice is now, real or virtual.
    pub fn voice_offset(&self, handle: SoundHandle) -> Option<f64> {
        self.voices.get(handle).map(|v| v.offset(self.clock))
    }

    /// The most container voices mixed at once (64 unless set).
    pub fn set_max_voices(&mut self, max: u32) {
        self.voices.max_real = max.max(1);
        self.settle_voices();
    }

    /// The record's clock, in seconds: what [`Audio::advance`] has added up.
    pub fn clock(&self) -> f64 {
        self.clock
    }

    fn settle_voices(&mut self) {
        for change in self.voices.settle(self.clock) {
            match change {
                VoiceChange::Virtual(handle) => {
                    self.events.push(AudioEvent::VoiceVirtual { handle });
                    self.send(Command::ParkVoice { handle });
                }
                VoiceChange::Real(handle, offset) => {
                    self.events.push(AudioEvent::VoiceReal { handle, offset });
                    self.send(Command::UnparkVoice { handle, offset });
                }
            }
        }
    }

    /// A bus's volume and filters with every snapshot applied, in name order.
    /// Whether a sound at `path` will stream rather than be decoded whole: marked by a
    /// side-car, or larger than `[audio] stream_over_kb` (Phase 39b).
    pub fn will_stream(&self, path: &Path) -> bool {
        ackee_vfs::size(path).is_ok_and(|size| wants_stream(path, size, self.stream_over))
    }

    /// Gives a positional sound a shape (Phase 83c): heard from its nearest surface, or as a
    /// cone. A report line, since it changes what the sound sounds like.
    pub fn set_shape(&mut self, handle: SoundHandle, shape: SourceShape) {
        self.events.push(AudioEvent::Shape { handle, shape });
        if shape == SourceShape::Point {
            self.shapes.remove(&handle);
        } else {
            self.shapes.insert(handle, shape);
        }
        self.send(Command::Shape { handle, shape });
    }

    /// A positional sound's shape.
    pub fn shape(&self, handle: SoundHandle) -> SourceShape {
        self.shapes.get(&handle).copied().unwrap_or_default()
    }

    /// How much the air darkens far sounds (Phase 83c): 0 for not at all, 1 for the physical
    /// amount. A project's setting, so not a report line.
    pub fn set_air_absorption(&mut self, air: AirAbsorption) {
        self.air = air;
        self.send(Command::Air(air));
    }

    pub fn air_absorption(&self) -> AirAbsorption {
        self.air
    }

    /// Binaural sound for headphones (Phase 83c): positional voices started from now on are
    /// convolved with head-related responses ([`hrtf`]) instead of panned. A player's setting,
    /// so not a report line; what the record works out (gains, the report) does not change.
    pub fn set_hrtf(&mut self, on: bool) {
        if on {
            // The table is made here, on the game's thread, not on the audio thread.
            let _ = hrtf::HrirSet::generated();
        }
        self.hrtf = on;
        self.send(Command::Hrtf(on));
    }

    pub fn hrtf(&self) -> bool {
        self.hrtf
    }

    /// Gives a bus a convolution reverb (Phase 83c): `response` heard `mix` of the way in,
    /// named `label` in the report (its file, or `generated <seconds>`). `None` turns it off.
    /// The partitions' transforms are made here, not on the audio thread.
    pub fn set_bus_convolution(
        &mut self,
        bus: Bus,
        response: Option<(&str, &convolution::ImpulseResponse)>,
        mix: f32,
    ) {
        let mix = if mix.is_finite() {
            mix.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.events.push(AudioEvent::Convolution {
            bus,
            response: response.map(|(label, _)| label.to_owned()),
            mix,
        });
        let convolver = response
            .filter(|_| self.sender.is_some())
            .map(|(_, ir)| Box::new(convolution::Convolver::new(ir)));
        self.send(Command::Convolution {
            bus,
            convolver,
            mix,
        });
    }

    /// Defines a control bus (Phase 83e): a project's `[[audio.control]]`.
    pub fn define_control(&mut self, name: &str, source: ModSource, routes: Vec<ModRoute>) {
        self.modulation.define(name, source, routes);
    }

    /// The control buses.
    pub fn modulation(&self) -> &Modulation {
        &self.modulation
    }

    /// Gates a control bus's envelope on or off, on this tick; whether it exists.
    pub fn control_gate(&mut self, name: &str, on: bool) -> bool {
        if !self.modulation.gate(name, on) {
            return false;
        }
        self.events.push(AudioEvent::ControlGate {
            name: name.to_owned(),
            on,
            frame: self.frame,
        });
        true
    }

    /// Sets a value control bus; whether it exists.
    pub fn control_set(&mut self, name: &str, value: f32) -> bool {
        if !self.modulation.set(name, value) {
            return false;
        }
        self.events.push(AudioEvent::ControlSet {
            name: name.to_owned(),
            value,
            frame: self.frame,
        });
        true
    }

    /// Moves the control buses a fixed tick of `dt` seconds on and sends the device what their
    /// routes do to voices (buses follow in [`Audio::advance`]).
    pub fn tick_modulation(&mut self, dt: f64) {
        if self.modulation.is_empty() {
            return;
        }
        self.modulation.tick(dt);
        let mut factors: BTreeMap<SoundHandle, (f32, f32)> = BTreeMap::new();
        for (target, value) in self.modulation.voice_routes() {
            match target {
                ModTarget::VoiceVolume(handle) => {
                    factors.entry(handle).or_insert((1.0, 1.0)).0 *= value
                }
                ModTarget::VoicePitch(handle) => {
                    factors.entry(handle).or_insert((1.0, 1.0)).1 *= value
                }
                _ => {}
            }
        }
        for (handle, (volume, pitch)) in factors {
            if self.modulated_voices.get(&handle) != Some(&(volume, pitch)) {
                self.modulated_voices.insert(handle, (volume, pitch));
                self.send(Command::Modulate {
                    handle,
                    volume,
                    pitch,
                });
            }
        }
    }

    /// Plays a sound on the music's next beat or bar (Phase 83e), at once with no music. The
    /// device starts it to the sample ([`quantized`]); the record writes the request and its
    /// frame.
    pub fn play_quantized(
        &mut self,
        bus: Bus,
        path: impl AsRef<Path>,
        volume: f32,
        quantize: Quantize,
    ) -> SoundHandle {
        let handle = self.next_handle();
        self.play_quantized_with_handle(handle, bus, path, volume, quantize);
        handle
    }

    /// [`Audio::play_quantized`] under a handle taken from [`Audio::next_handle`] earlier: what
    /// a request made by gameplay applies at the end of the frame.
    pub fn play_quantized_with_handle(
        &mut self,
        handle: SoundHandle,
        bus: Bus,
        path: impl AsRef<Path>,
        volume: f32,
        quantize: Quantize,
    ) {
        let path = path.as_ref().to_path_buf();
        self.events.push(AudioEvent::Quantized {
            handle,
            bus,
            path: path.clone(),
            volume,
            quantize,
            frame: self.frame,
        });
        if self.recent_one_shots.len() == RECENT_ONE_SHOTS {
            self.recent_one_shots.pop_front();
        }
        self.recent_one_shots
            .push_back((path.clone(), bus, volume, self.frame));
        self.send(Command::PlayQuantized {
            bus,
            path,
            volume,
            quantize,
        });
    }

    fn mix_now(&self, bus: Bus) -> BusMix {
        let state = self.bus(bus);
        let mut mix = BusMix {
            volume: state.volume,
            filter: state.filter(),
        };
        for (name, blend) in &self.snapshot_weights {
            if let Some(settings) = self
                .snapshots
                .get(name)
                .and_then(|snapshot| snapshot.buses.get(bus.name()))
            {
                mix::apply_snapshot(&mut mix, settings, blend.value());
            }
        }
        if !self.modulation.is_empty() {
            let (volume, low, high) = self.modulation.bus(bus);
            mix.volume *= volume;
            if let Some(low) = low {
                mix.filter.low_pass = mix.filter.low_pass.min(low);
            }
            if let Some(high) = high {
                mix.filter.high_pass = mix.filter.high_pass.max(high);
            }
        }
        mix
    }

    /// Sends the device a bus's mix if it changed, to ease to over `seconds`.
    fn send_mix(&mut self, bus: Bus, seconds: f32) {
        let mix = self.mix_now(bus);
        let sent = self.bus(bus).sent;
        if mix.volume != sent.volume {
            self.send(Command::BusVolume {
                bus,
                volume: mix.volume,
                seconds,
            });
        }
        if mix.filter != sent.filter {
            self.send(Command::BusFilter {
                bus,
                filter: mix.filter,
                seconds,
            });
        }
        self.bus_mut(bus).sent = mix;
    }

    /// Sounds whose files are larger than `bytes` stream (are decoded as they play) rather
    /// than being decoded whole and cached; `None` streams only sounds marked by a side-car
    /// (see [`wants_stream`]). Music and long ambience beds are what this is for.
    pub fn set_stream_over(&mut self, bytes: Option<u64>) {
        self.stream_over = bytes;
        self.send(Command::StreamOver(bytes));
    }

    /// Sends a bus's reverb towards `reverb` over `seconds` (at once for 0).
    ///
    /// [`ReverbSettings::OFF`], or any settings with no mix, turns it off; a bus whose reverb
    /// is off costs nothing. Out-of-range numbers are clamped (see [`ReverbSettings::clamped`]).
    pub fn set_bus_reverb(&mut self, bus: Bus, reverb: ReverbSettings, seconds: f32) {
        let reverb = reverb.clamped();
        let seconds = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
        self.bus_mut(bus).reverb = reverb;
        self.events.push(AudioEvent::BusReverb {
            bus,
            reverb,
            seconds,
        });
        self.send(Command::BusReverb {
            bus,
            reverb,
            seconds,
        });
    }

    /// The settings a bus's reverb was last sent towards (it may still be on its way).
    pub fn bus_reverb(&self, bus: Bus) -> ReverbSettings {
        self.bus(bus).reverb
    }

    /// The one-shots requested this run, in order.
    pub fn played(&self) -> &[PlayedSound] {
        &self.played
    }

    /// Everything requested this run, in order.
    pub fn events(&self) -> &[AudioEvent] {
        &self.events
    }

    /// The report lines for this run's loops, fades and bus changes, with `root` stripped off
    /// the paths, in the order they happened.
    ///
    /// One-shots on the default bus are not here: they are [`Audio::played`], which the report
    /// prints itself, and this is appended after them.
    pub fn event_lines(&self, root: &Path) -> Vec<String> {
        self.events
            .iter()
            .filter_map(|event| event.to_line(root))
            .collect()
    }

    /// Writes down that a positional sound's occlusion is heading for `target` from this frame
    /// (Phase 40b). The engine's occlusion calls it when the target changes.
    pub fn note_occlusion(&mut self, handle: SoundHandle, target: f32) {
        self.events.push(AudioEvent::Occlusion {
            handle,
            target,
            frame: self.frame,
        });
    }

    /// Sends one of a bus's EQ bands (0 the low shelf, 1 the peak, 2 the high shelf) towards
    /// `band` over `seconds`, leaving its cutoffs and its other bands where gameplay last sent
    /// them (Phase 40a). False for a band that is not one.
    pub fn set_bus_eq(&mut self, bus: Bus, index: usize, band: EqBand, seconds: f32) -> bool {
        if index >= 3 {
            return false;
        }
        let mut filter = self.bus(bus).filter_to;
        filter.eq[index] = band;
        self.set_bus_filter(bus, filter, seconds);
        true
    }

    /// [`Audio::set_bus_eq`] for a loop's or a positional sound's own filters.
    pub fn set_voice_eq(
        &mut self,
        handle: SoundHandle,
        index: usize,
        band: EqBand,
        seconds: f32,
    ) -> bool {
        if index >= 3 {
            return false;
        }
        let mut filter = self.voice_filter(handle);
        filter.eq[index] = band;
        self.set_voice_filter(handle, filter, seconds);
        true
    }

    /// The filters a loop or a positional sound was last sent ([`FilterSettings::OFF`] until
    /// it is), without occlusion's.
    pub fn voice_filter(&self, handle: SoundHandle) -> FilterSettings {
        self.voice_filters
            .get(&handle)
            .copied()
            .unwrap_or(FilterSettings::OFF)
    }

    /// How far down a bus is ducked now, in decibels (0 or less), as the record follows it.
    ///
    /// The device ducks by the level its meters measure. The record has no samples to
    /// measure, so it takes a key bus's level to be the loudest sound playing on it (or on a
    /// bus playing into it): its file's peak times its volume, times what distance and walls
    /// leave of a positional one. A sound that streams, and a one-shot whose file cannot be
    /// decoded, count for nothing. The gain then moves as the device's does, frame by frame
    /// at the duck's attack and release. Where the target changes, a report line says so.
    pub fn duck_gain_db(&self, bus: Bus) -> f32 {
        self.ducks
            .iter()
            .filter(|duck| duck.bus == bus)
            .map(|duck| duck.gain_db)
            .fold(0.0, f32::min)
    }

    /// Where a bus's ducking is heading, in decibels.
    pub fn duck_target_db(&self, bus: Bus) -> f32 {
        self.ducks
            .iter()
            .filter(|duck| duck.bus == bus)
            .map(|duck| duck.target_db)
            .fold(0.0, f32::min)
    }

    /// Counts a sound towards its bus's level when the bus (or one it plays into) keys a duck.
    fn key(
        &mut self,
        bus: Bus,
        handle: Option<SoundHandle>,
        path: &Path,
        volume: f32,
        pitch: f32,
        looping: bool,
    ) {
        if !self
            .ducks
            .iter()
            .any(|duck| self.feeds(bus, duck.key).is_some())
        {
            return;
        }
        let Some((length, peak)) = self.clip(path) else {
            return;
        };
        let until = (!looping).then(|| self.clock + length / f64::from(pitch.max(1.0e-3)));
        self.keyed.push(KeyedSound {
            bus,
            handle,
            peak,
            volume,
            until,
        });
    }

    /// A keyed sound's volume changed.
    fn rekey(&mut self, handle: SoundHandle, volume: f32) {
        for keyed in self.keyed.iter_mut().filter(|k| k.handle == Some(handle)) {
            keyed.volume = volume;
        }
    }

    /// A file's length and peak, decoded the first time it is asked for. A file that streams
    /// is never decoded whole here either.
    fn clip(&mut self, path: &Path) -> Option<(f64, f32)> {
        if let Some(known) = self.clips.get(path) {
            return *known;
        }
        let streams =
            ackee_vfs::size(path).is_ok_and(|size| wants_stream(path, size, self.stream_over));
        let info = (!streams)
            .then(|| load_sound(path).ok())
            .flatten()
            .map(|data| {
                let peak = data
                    .frames
                    .iter()
                    .fold(0.0f32, |peak, f| peak.max(f.left.abs()).max(f.right.abs()));
                (data.duration().as_secs_f64(), peak)
            });
        self.clips.insert(path.to_owned(), info);
        info
    }

    /// The product of the volumes a sound on `bus` passes through before it reaches `key`'s
    /// meter, or `None` when `bus` does not play into `key`. The key's own volume comes after
    /// its meter, as kira applies a track's volume after its effects.
    fn feeds(&self, bus: Bus, key: Bus) -> Option<f32> {
        let mut at = bus;
        let mut gain = 1.0;
        for _ in 0..MAX_BUSES {
            if at == key {
                return Some(gain);
            }
            gain *= self.mix_now(at).volume;
            at = match at {
                Bus::Master => return None,
                Bus::Custom(_) => self.parents.get(&at).copied().unwrap_or(Bus::Master),
                _ => Bus::Master,
            };
        }
        None
    }

    /// Moves each duck a frame of `dt` seconds on, as the device would with what the record
    /// knows is playing.
    fn follow_ducks(&mut self, dt: f64) {
        if self.ducks.is_empty() {
            return;
        }
        let now = self.clock;
        let voices = &self.voices;
        self.keyed.retain(|k| {
            let ended = k.until.is_some_and(|until| until <= now);
            // A container voice the table has let go of has ended or been stopped.
            let gone = k.handle.is_some_and(|h| {
                voices.get(h).is_none() && !self.live.contains(&h) && !self.spatial.contains_key(&h)
            });
            !(ended || gone)
        });
        for index in 0..self.ducks.len() {
            let key = self.ducks[index].key;
            let level = self
                .keyed
                .iter()
                .filter_map(|k| {
                    let through = self.feeds(k.bus, key)?;
                    // A virtual voice is not mixed.
                    if k.handle
                        .and_then(|h| self.voices.get(h))
                        .is_some_and(|v| !v.real)
                    {
                        return None;
                    }
                    let heard = k
                        .handle
                        .and_then(|h| self.spatial_mix(h))
                        .map_or(1.0, |mix| mix.gain);
                    Some(k.peak * k.volume.max(0.0) * heard * through)
                })
                .fold(0.0f32, f32::max);
            let duck = &mut self.ducks[index];
            // Adding zero makes the "no ducking" of a quiet key 0 rather than -0.
            let target = duck.settings.target_db(dsp::to_db(level)) + 0.0;
            if target != duck.target_db {
                duck.target_db = target;
                let (bus, frame) = (duck.bus, self.frame);
                self.events.push(AudioEvent::Duck {
                    bus,
                    gain_db: target,
                    frame,
                });
            }
            let duck = &mut self.ducks[index];
            let seconds = if duck.target_db < duck.gain_db {
                duck.settings.attack
            } else {
                duck.settings.release
            };
            let k = if seconds > 0.0 {
                libm::exp(-dt / f64::from(seconds)) as f32
            } else {
                0.0
            };
            duck.gain_db = duck.target_db + (duck.gain_db - duck.target_db) * k;
            if duck.gain_db > -1.0e-4 {
                duck.gain_db = 0.0;
            }
        }
    }

    fn send(&self, command: Command) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(command);
        }
    }
}

impl Default for Audio {
    fn default() -> Self {
        Self::silent()
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Command::Shutdown);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A tween of `seconds`, or kira's default (a 10 ms ramp that keeps a change from clicking)
/// when the caller asked for no time at all.
fn tween(seconds: f32) -> Tween {
    if seconds <= 0.0 {
        Tween::default()
    } else {
        Tween {
            duration: Duration::from_secs_f32(seconds),
            ..Tween::default()
        }
    }
}

/// The mixer: kira's main track plus one sub-track per [`Bus`], each with its reverb and its
/// [`fx`] effect (filters, ducking, dynamics and a meter), the project's buses under their
/// parents.
struct Mixer {
    manager: AudioManager,
    /// Each bus's track by [`Bus::index`]; the master bus is the main track, so index 0 is
    /// empty, as is any bus not made.
    tracks: Vec<Option<TrackHandle>>,
    /// Each bus's reverb and effect, by [`Bus::index`].
    reverbs: Vec<Option<ReverbControl>>,
    fx: Vec<Option<FxControl>>,
    /// Each bus's convolution reverb (Phase 83c), by [`Bus::index`].
    convolutions: Vec<Option<convolution::ConvolutionControl>>,
    levels: std::sync::Arc<Levels>,
}

/// How many voices with tracks of their own a bus can hold.
const VOICE_TRACKS: usize = 512;

impl Mixer {
    /// The mixer, on a manager whose main track was built with `master`'s reverb and effect.
    fn new(
        manager: AudioManager,
        master: (ReverbControl, FxControl, convolution::ConvolutionControl),
        levels: std::sync::Arc<Levels>,
    ) -> Result<Self, String> {
        let mut mixer = Self {
            manager,
            tracks: (0..MAX_BUSES).map(|_| None).collect(),
            reverbs: (0..MAX_BUSES).map(|_| None).collect(),
            fx: (0..MAX_BUSES).map(|_| None).collect(),
            convolutions: (0..MAX_BUSES).map(|_| None).collect(),
            levels,
        };
        mixer.reverbs[0] = Some(master.0);
        mixer.fx[0] = Some(master.1);
        mixer.convolutions[0] = Some(master.2);
        for bus in [Bus::Ambience, Bus::Sfx, Bus::Music] {
            mixer.add_bus(bus, Bus::Master)?;
        }
        Ok(mixer)
    }

    /// Makes `bus`'s track under `parent`'s. A bus that has one keeps it.
    fn add_bus(&mut self, bus: Bus, parent: Bus) -> Result<(), String> {
        let index = bus.index() as usize;
        if index == 0 || index >= MAX_BUSES || self.tracks[index].is_some() {
            return Ok(());
        }
        let mut builder = TrackBuilder::new().sub_track_capacity(VOICE_TRACKS);
        let reverb = builder.add_effect(ReverbEffectBuilder);
        let convolution = builder.add_effect(convolution::ConvolutionEffectBuilder);
        let fx = builder.add_effect(FxBuilder::new(Some(bus.index()), self.levels.clone()));
        let track = match parent.index() as usize {
            0 => self.manager.add_sub_track(builder),
            at => match self.tracks.get_mut(at).and_then(Option::as_mut) {
                Some(parent) => parent.add_sub_track(builder),
                None => self.manager.add_sub_track(builder),
            },
        }
        .map_err(|e| e.to_string())?;
        self.tracks[index] = Some(track);
        self.reverbs[index] = Some(reverb);
        self.convolutions[index] = Some(convolution);
        self.fx[index] = Some(fx);
        Ok(())
    }

    fn set_reverb(&mut self, bus: Bus, reverb: ReverbSettings, seconds: f32) {
        if let Some(Some(control)) = self.reverbs.get_mut(bus.index() as usize) {
            control.set(reverb, seconds);
        }
    }

    fn fx(&mut self, bus: Bus) -> Option<&mut FxControl> {
        self.fx.get_mut(bus.index() as usize)?.as_mut()
    }

    /// The track a bus plays on, or the main track's index (none) for the master bus. A bus
    /// with no track plays on [`Bus::Sfx`]'s.
    fn track(&mut self, bus: Bus) -> Option<&mut TrackHandle> {
        let index = bus.index() as usize;
        if index == 0 {
            return None;
        }
        let index = if self.tracks.get(index).is_some_and(Option::is_some) {
            index
        } else {
            Bus::Sfx.index() as usize
        };
        self.tracks[index].as_mut()
    }

    fn play_data<D: kira::sound::SoundData>(
        &mut self,
        bus: Bus,
        data: D,
    ) -> Result<D::Handle, String>
    where
        D::Error: std::fmt::Debug,
    {
        match self.track(bus) {
            Some(track) => track.play(data),
            None => self.manager.main_track().play(data),
        }
        .map_err(|e| format!("{e:?}"))
    }

    fn play(&mut self, bus: Bus, source: Source) -> Result<Playing, String> {
        match source {
            Source::Static(data) => self.play_data(bus, data).map(Playing::Static),
            #[cfg(not(target_arch = "wasm32"))]
            Source::Streaming(data) => self.play_data(bus, data).map(Playing::Streaming),
        }
    }

    /// Plays on a track of the sound's own under `bus`'s, carrying an [`fx`] effect for its
    /// filters. The track goes when the sound has finished after its handle is dropped.
    fn play_on_own_track(
        &mut self,
        bus: Bus,
        source: Source,
    ) -> Result<(Playing, Option<(TrackHandle, FxControl)>), String> {
        self.play_on_own_track_as(bus, source, false)
    }

    /// [`Mixer::play_on_own_track`], binaural when `binaural` (Phase 83c).
    fn play_on_own_track_as(
        &mut self,
        bus: Bus,
        source: Source,
        binaural: bool,
    ) -> Result<(Playing, Option<(TrackHandle, FxControl)>), String> {
        let mut builder = TrackBuilder::new()
            .sub_track_capacity(0)
            .sound_capacity(4)
            .persist_until_sounds_finish(true);
        let mut fx_builder = FxBuilder::new(None, self.levels.clone());
        if binaural {
            fx_builder = fx_builder.binaural();
        }
        let fx = builder.add_effect(fx_builder);
        let track = match self.track(bus) {
            Some(parent) => parent.add_sub_track(builder),
            None => self.manager.add_sub_track(builder),
        };
        let Ok(mut track) = track else {
            // No room for another track: play straight on the bus, unfiltered.
            return self.play(bus, source).map(|sound| (sound, None));
        };
        let sound = match source {
            Source::Static(data) => track
                .play(data)
                .map(Playing::Static)
                .map_err(|e| format!("{e:?}")),
            #[cfg(not(target_arch = "wasm32"))]
            Source::Streaming(data) => track
                .play(data)
                .map(Playing::Streaming)
                .map_err(|e| format!("{e:?}")),
        }?;
        Ok((sound, Some((track, fx))))
    }

    fn set_volume(&mut self, bus: Bus, volume: Decibels, seconds: f32) {
        let tween = tween(seconds);
        match bus.index() as usize {
            0 => self.manager.main_track().set_volume(volume, tween),
            index => {
                if let Some(Some(track)) = self.tracks.get_mut(index) {
                    track.set_volume(volume, tween);
                }
            }
        }
    }
}

/// A sound ready to play: decoded whole (and cached), or streamed from its file's bytes.
enum Source {
    Static(StaticSoundData),
    #[cfg(not(target_arch = "wasm32"))]
    Streaming(StreamingSoundData<FromFileError>),
}

impl Source {
    fn volume(self, volume: Decibels) -> Self {
        match self {
            Self::Static(data) => Self::Static(data.volume(volume)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Streaming(data) => Self::Streaming(data.volume(volume)),
        }
    }

    fn panning(self, panning: Panning) -> Self {
        match self {
            Self::Static(data) => Self::Static(data.panning(panning)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Streaming(data) => Self::Streaming(data.panning(panning)),
        }
    }

    fn playback_rate(self, rate: f64) -> Self {
        match self {
            Self::Static(data) => Self::Static(data.playback_rate(rate)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Streaming(data) => Self::Streaming(data.playback_rate(rate)),
        }
    }

    /// Starts `seconds` into the file.
    fn start_at(self, seconds: f64) -> Self {
        if seconds <= 0.0 {
            return self;
        }
        match self {
            Self::Static(data) => Self::Static(data.start_position(seconds)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Streaming(data) => Self::Streaming(data.start_position(seconds)),
        }
    }

    fn looped(self) -> Self {
        match self {
            Self::Static(data) => Self::Static(data.loop_region(..)),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Streaming(data) => Self::Streaming(data.loop_region(..)),
        }
    }
}

/// A sound the device is playing.
enum Playing {
    Static(StaticSoundHandle),
    #[cfg(not(target_arch = "wasm32"))]
    Streaming(StreamingSoundHandle<FromFileError>),
}

/// Calls the same method on either kind of handle.
macro_rules! playing {
    ($self:expr, $handle:ident => $call:expr) => {
        match $self {
            Playing::Static($handle) => $call,
            #[cfg(not(target_arch = "wasm32"))]
            Playing::Streaming($handle) => $call,
        }
    };
}

impl Playing {
    fn state(&self) -> PlaybackState {
        playing!(self, h => h.state())
    }

    fn set_volume(&mut self, volume: Decibels, tween: Tween) {
        playing!(self, h => h.set_volume(volume, tween));
    }

    fn set_panning(&mut self, panning: Panning, tween: Tween) {
        playing!(self, h => h.set_panning(panning, tween));
    }

    fn set_playback_rate(&mut self, rate: PlaybackRate, tween: Tween) {
        playing!(self, h => h.set_playback_rate(rate, tween));
    }

    fn stop(&mut self, tween: Tween) {
        playing!(self, h => h.stop(tween));
    }
}

/// A loop or a positional sound the device is playing, and the file it came from (so the cache
/// knows not to drop it).
struct Voice {
    sound: Playing,
    path: PathBuf,
    /// Where a positional sound is, and its own volume and fade.
    spatial: Option<VoiceSpatial>,
    /// The voice's own track and its filters (Phase 40a), kept while it plays.
    track: Option<(TrackHandle, FxControl)>,
    /// The filters gameplay set on it; occlusion's and the rear cue's low-passes go on top.
    filter: FilterSettings,
    /// Its own playback rate (gameplay's pitch), and the Doppler shift it is multiplied by.
    rate: f32,
    doppler: f32,
    /// How far behind the listener it is, in twentieths, for the rear low-pass.
    rear: f32,
    /// For a container's voice, what it takes to start it again after it was parked.
    replay: Option<Replay>,
    /// Its own volume (a loop's; a positional sound's is in `spatial`), and what control
    /// buses multiply its volume and pitch by (Phase 83e).
    volume: f32,
    modulation: (f32, f32),
    /// The air's low-pass, in steps of a tenth of an octave, as last sent (Phase 83c).
    air: f32,
}

/// What a parked voice needs to start again (Phase 40d).
#[derive(Debug, Clone, Copy)]
struct Replay {
    bus: Bus,
    volume: f32,
    looping: bool,
}

/// A container's voice that is not being mixed: what it was playing and where.
struct Parked {
    replay: Replay,
    path: PathBuf,
    spatial: Option<VoiceSpatial>,
    filter: FilterSettings,
    rate: f32,
}

impl Voice {
    /// Sends the voice's track gameplay's filters with occlusion's low-pass on top.
    fn send_filter(&mut self, occlusion: &OcclusionSettings, seconds: f32) {
        let Some((_, fx)) = self.track.as_mut() else {
            return;
        };
        let mut filter = self.filter;
        if let Some(state) = &self.spatial
            && state.occlusion > 0.0
        {
            filter.low_pass = filter
                .low_pass
                .min(occlusion.filter(state.occlusion).low_pass);
        }
        if self.air < dsp::LOW_PASS_OFF {
            filter.low_pass = filter.low_pass.min(self.air);
        }
        if self.rear > 0.0 {
            let rear = FilterSettings::OFF
                .lerp(FilterSettings::low_pass(spatial::REAR_LOW_PASS), self.rear);
            filter.low_pass = filter.low_pass.min(rear.low_pass);
        }
        fx.set_filter(filter, seconds);
    }
}

/// A fade of a positional sound's own volume, worked out here: its volume is the fade times the
/// distance, and kira's tween would be cut short by the next move.
#[derive(Debug, Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    seconds: f32,
}

#[derive(Debug, Clone, Copy)]
struct VoiceSpatial {
    position: Vec3,
    spatial: Spatial,
    volume: f32,
    fade: Option<Fade>,
    /// How far a wall is in the way, and the way through the rooms (Phase 40b).
    occlusion: f32,
    route: Option<Route>,
    /// How fast it moves (Phase 40c).
    velocity: Vec3,
    /// What it comes from (Phase 83c).
    shape: SourceShape,
}

/// What the device needs besides a voice to place it: occlusion's settings, the Doppler
/// scale, the air and whether voices are binaural.
#[derive(Debug, Clone, Copy)]
struct Placing {
    occlusion: OcclusionSettings,
    doppler: f32,
    air: AirAbsorption,
    hrtf: bool,
}

impl VoiceSpatial {
    /// Its own volume now, part way through any fade (which ends when it arrives).
    fn volume(&mut self, now: Instant) -> f32 {
        if let Some(fade) = self.fade {
            let t = now.duration_since(fade.start).as_secs_f32() / fade.seconds.max(1e-3);
            if t >= 1.0 {
                self.fade = None;
                self.volume = fade.to;
            } else {
                return fade.from + (fade.to - fade.from) * t;
            }
        }
        self.volume
    }

    fn mix(&mut self, listener: &Listener, now: Instant, placing: &Placing) -> SpatialMix {
        let volume = self.volume(now);
        spatial::mix_shaped(
            listener,
            self.position,
            volume,
            &self.spatial,
            &Heard {
                route: self.route,
                gain: placing.occlusion.gain(self.occlusion),
                velocity: self.velocity,
                doppler: placing.doppler,
            },
            &self.shape,
            &placing.air,
        )
    }
}

/// Sets a positional voice's volume and pan from where the listener is.
fn apply_spatial(voice: &mut Voice, listener: &Listener, now: Instant, placing: &Placing) {
    let Some(state) = voice.spatial.as_mut() else {
        return;
    };
    let mix = state.mix(listener, now, placing);
    voice.sound.set_volume(
        linear_to_decibels(mix.gain * voice.modulation.0),
        tween(0.0),
    );
    // A binaural voice is mixed in the middle and placed by its track's convolution.
    let binaural = voice.track.as_ref().is_some_and(|(_, fx)| fx.binaural());
    if binaural {
        voice.sound.set_panning(Panning(0.0), tween(0.0));
        if let Some((_, fx)) = voice.track.as_mut() {
            fx.set_direction(mix.direction);
        }
    } else {
        voice.sound.set_panning(Panning(mix.pan), tween(0.0));
    }
    if mix.pitch != voice.doppler {
        voice.doppler = mix.pitch;
        voice.sound.set_playback_rate(
            PlaybackRate(f64::from(voice.rate * voice.doppler * voice.modulation.1)),
            tween(0.0),
        );
    }
    // In tenths of an octave, so a sound walked away from does not send a change a frame.
    let air = if mix.air_low_pass >= dsp::LOW_PASS_OFF {
        dsp::LOW_PASS_OFF
    } else {
        libm::exp2f((libm::log2f(mix.air_low_pass) * 10.0).round() / 10.0)
    };
    if air != voice.air {
        voice.air = air;
        voice.send_filter(&placing.occlusion, 0.05);
    }
    // In twentieths, so turning the head does not send the filter a change every frame.
    let rear = (mix.rear * 20.0).round() / 20.0;
    if rear != voice.rear {
        voice.rear = rear;
        voice.send_filter(&placing.occlusion, 0.05);
    }
}

/// A sound made elsewhere, as kira takes it.
struct CustomSoundData(Box<dyn kira::sound::Sound>);

impl kira::sound::SoundData for CustomSoundData {
    type Error = ();
    type Handle = ();

    fn into_sound(self) -> Result<(Box<dyn kira::sound::Sound>, Self::Handle), Self::Error> {
        Ok((self.0, ()))
    }
}

/// Starts the music's sound on `bus`, for the rest of the run.
fn start_music(mixer: &mut Mixer, bus: Bus, clock: &Arc<music::MusicClock>) -> MusicControl {
    let (data, control) = MusicSoundData::new(clock.clone());
    if let Err(error) = mixer.play_data(bus, data) {
        ackee_core::log::warn!(%error, "cannot start the music");
    }
    control
}

/// Starts a container's voice `offset` seconds into its file, on a track of its own: at first,
/// or again after it was parked. `None` after logging why not.
fn start_parked(
    parked: Parked,
    offset: f64,
    (mixer, cache, pinned, stream_over): (
        &mut Mixer,
        &mut SoundCache,
        &HashSet<PathBuf>,
        Option<u64>,
    ),
    (listener, now, placing): (&Listener, Instant, &Placing),
) -> Option<Voice> {
    let Parked {
        replay,
        path,
        mut spatial,
        filter,
        rate,
    } = parked;
    let data = source(cache, pinned, &path, stream_over)?.start_at(offset);
    let (gain, pan, doppler) = match spatial.as_mut() {
        Some(state) => {
            let mix = state.mix(listener, now, placing);
            (mix.gain, mix.pan, mix.pitch)
        }
        None => (replay.volume, 0.0, 1.0),
    };
    let mut data = data
        .volume(linear_to_decibels(gain))
        .panning(Panning(pan))
        .playback_rate(f64::from(rate * doppler));
    if replay.looping {
        data = data.looped();
    }
    let binaural = placing.hrtf && spatial.is_some();
    match mixer.play_on_own_track_as(replay.bus, data, binaural) {
        Ok((sound, track)) => {
            let mut voice = Voice {
                sound,
                path,
                spatial,
                track,
                filter,
                rate,
                doppler,
                rear: 0.0,
                replay: Some(replay),
                volume: replay.volume,
                modulation: (1.0, 1.0),
                air: dsp::LOW_PASS_OFF,
            };
            if filter != FilterSettings::OFF || voice.spatial.is_some_and(|s| s.occlusion > 0.0) {
                voice.send_filter(&placing.occlusion, 0.0);
            }
            if voice.spatial.is_some() {
                apply_spatial(&mut voice, listener, now, placing);
            }
            Some(voice)
        }
        Err(error) => {
            ackee_core::log::warn!(%error, "cannot play a container's voice");
            None
        }
    }
}

fn audio_thread(
    commands: Receiver<Command>,
    ready: Sender<bool>,
    finished: Sender<SoundHandle>,
    budget: usize,
    music_clock: Arc<music::MusicClock>,
    levels: Arc<Levels>,
) {
    // Built without the audio devices (a dedicated server, Phase 88a): no output to open.
    if !cfg!(feature = "devices") {
        ackee_core::log::info!("built without audio devices; sounds are silent");
        let _ = (commands, finished, budget, music_clock);
        let _ = ready.send(false);
        return;
    }
    let mut settings = AudioManagerSettings::<DefaultBackend>::default();
    settings.capacities.sub_track_capacity = VOICE_TRACKS;
    let master_reverb = settings.main_track_builder.add_effect(ReverbEffectBuilder);
    let master_convolution = settings
        .main_track_builder
        .add_effect(convolution::ConvolutionEffectBuilder);
    let master_fx = settings
        .main_track_builder
        .add_effect(FxBuilder::new(Some(Bus::Master.index()), levels.clone()));
    let manager = match AudioManager::<DefaultBackend>::new(settings) {
        Ok(manager) => manager,
        Err(error) => {
            ackee_core::log::warn!(?error, "no audio output device; sounds will be silent");
            let _ = ready.send(false);
            return;
        }
    };
    let mut mixer = match Mixer::new(
        manager,
        (master_reverb, master_fx, master_convolution),
        levels,
    ) {
        Ok(mixer) => mixer,
        Err(error) => {
            ackee_core::log::warn!(%error, "cannot build the mixer buses; sounds will be silent");
            let _ = ready.send(false);
            return;
        }
    };
    let _ = ready.send(true);
    let mut cache = SoundCache::new(budget);
    let mut stream_over: Option<u64> = None;
    let mut voices: HashMap<SoundHandle, Voice> = HashMap::new();
    let mut parked: HashMap<SoundHandle, Parked> = HashMap::new();
    let mut music: Option<MusicControl> = None;
    let mut listener = Listener::default();
    let mut placing = Placing {
        occlusion: OcclusionSettings::default(),
        doppler: 1.0,
        air: AirAbsorption::default(),
        hrtf: false,
    };
    loop {
        // While a positional sound is fading, wake often enough to move its volume along.
        let fading = voices
            .values()
            .any(|voice| voice.spatial.is_some_and(|s| s.fade.is_some()));
        let command = if fading {
            match commands.recv_timeout(Duration::from_millis(15)) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            }
        };
        let now = Instant::now();
        let Some(command) = command else {
            for voice in voices.values_mut() {
                if voice.spatial.is_some_and(|s| s.fade.is_some()) {
                    apply_spatial(voice, &listener, now, &placing);
                }
            }
            continue;
        };
        // A file a loop is playing is never evicted: it is in use, and a volume change would
        // have to decode it again.
        let pinned: HashSet<PathBuf> = voices.values().map(|voice| voice.path.clone()).collect();
        match command {
            Command::Stream { bus, stream } => {
                if let Err(error) = mixer.play_data(bus, stream.data()) {
                    ackee_core::log::warn!(%error, "cannot play a stream");
                }
            }
            Command::Custom { bus, sound } => {
                if let Err(error) = mixer.play_data(bus, CustomSoundData(sound)) {
                    ackee_core::log::warn!(%error, "cannot play a synth");
                }
            }
            Command::Play { bus, path, volume } => {
                let Some(data) = source(&mut cache, &pinned, &path, stream_over) else {
                    continue;
                };
                let data = data.volume(linear_to_decibels(volume));
                if let Err(error) = mixer.play(bus, data) {
                    ackee_core::log::warn!(%error, "cannot play sound");
                }
            }
            Command::PlayLoop {
                handle,
                bus,
                path,
                volume,
            } => {
                let Some(data) = source(&mut cache, &pinned, &path, stream_over) else {
                    continue;
                };
                let data = data.volume(linear_to_decibels(volume)).looped();
                match mixer.play_on_own_track(bus, data) {
                    Ok((sound, track)) => {
                        voices.insert(
                            handle,
                            Voice {
                                sound,
                                path,
                                spatial: None,
                                track,
                                filter: FilterSettings::OFF,
                                rate: 1.0,
                                doppler: 1.0,
                                rear: 0.0,
                                replay: None,
                                volume,
                                modulation: (1.0, 1.0),
                                air: dsp::LOW_PASS_OFF,
                            },
                        );
                    }
                    Err(error) => ackee_core::log::warn!(%error, "cannot play looping sound"),
                }
            }
            Command::PlayAt {
                handle,
                bus,
                path,
                volume,
                position,
                spatial,
                looping,
            } => {
                let Some(data) = source(&mut cache, &pinned, &path, stream_over) else {
                    // Nothing will play, so nothing will end: say so now.
                    let _ = finished.send(handle);
                    continue;
                };
                let mut state = VoiceSpatial {
                    position,
                    spatial,
                    volume,
                    fade: None,
                    occlusion: 0.0,
                    route: None,
                    velocity: Vec3::ZERO,
                    shape: SourceShape::Point,
                };
                let mix = state.mix(&listener, now, &placing);
                let mut data = data
                    .volume(linear_to_decibels(mix.gain))
                    .panning(Panning(mix.pan))
                    .playback_rate(f64::from(mix.pitch));
                if looping {
                    data = data.looped();
                }
                match mixer.play_on_own_track_as(bus, data, placing.hrtf) {
                    Ok((sound, track)) => {
                        voices.insert(
                            handle,
                            Voice {
                                sound,
                                path,
                                spatial: Some(state),
                                track,
                                filter: FilterSettings::OFF,
                                rate: 1.0,
                                doppler: mix.pitch,
                                rear: 0.0,
                                replay: None,
                                volume,
                                modulation: (1.0, 1.0),
                                air: dsp::LOW_PASS_OFF,
                            },
                        );
                        if let Some(voice) = voices.get_mut(&handle) {
                            apply_spatial(voice, &listener, now, &placing);
                        }
                    }
                    Err(error) => {
                        ackee_core::log::warn!(%error, "cannot play positional sound");
                        let _ = finished.send(handle);
                    }
                }
            }
            Command::Position { handle, position } => {
                if let Some(voice) = voices.get_mut(&handle)
                    && let Some(state) = voice.spatial.as_mut()
                {
                    state.position = position;
                    apply_spatial(voice, &listener, now, &placing);
                } else if let Some(state) = parked.get_mut(&handle).and_then(|p| p.spatial.as_mut())
                {
                    state.position = position;
                }
            }
            Command::PlayVoice {
                handle,
                bus,
                path,
                volume,
                pitch,
                place,
                looping,
                offset,
            } => {
                let replay = Replay {
                    bus,
                    volume,
                    looping,
                };
                let state = place.map(|(position, spatial)| VoiceSpatial {
                    position,
                    spatial,
                    volume,
                    fade: None,
                    occlusion: 0.0,
                    route: None,
                    velocity: Vec3::ZERO,
                    shape: SourceShape::Point,
                });
                let parked_voice = Parked {
                    replay,
                    path,
                    spatial: state,
                    filter: FilterSettings::OFF,
                    rate: pitch,
                };
                if let Some(voice) = start_parked(
                    parked_voice,
                    offset,
                    (&mut mixer, &mut cache, &pinned, stream_over),
                    (&listener, now, &placing),
                ) {
                    voices.insert(handle, voice);
                }
            }
            Command::MusicPlay {
                track,
                quantize,
                fade,
            } => {
                let control =
                    music.get_or_insert_with(|| start_music(&mut mixer, track.bus, &music_clock));
                let stems = track
                    .stems
                    .iter()
                    .filter_map(|(path, fade)| {
                        let data = source(&mut cache, &pinned, path, stream_over)?;
                        match data {
                            Source::Static(d) => StemSound::new(d, *fade).ok().map(|(s, _)| s),
                            #[cfg(not(target_arch = "wasm32"))]
                            Source::Streaming(d) => StemSound::new(d, *fade).ok().map(|(s, _)| s),
                        }
                    })
                    .collect();
                control.send(MusicCommand::Play {
                    tempo: track.tempo,
                    stems,
                    quantize,
                    fade,
                });
            }
            Command::MusicStinger {
                path,
                quantize,
                volume,
            } => {
                let control =
                    music.get_or_insert_with(|| start_music(&mut mixer, Bus::Music, &music_clock));
                let sound =
                    source(&mut cache, &pinned, &path, stream_over).and_then(|data| match data {
                        Source::Static(d) => {
                            kira::sound::SoundData::into_sound(d).ok().map(|(s, _)| s)
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        Source::Streaming(d) => {
                            kira::sound::SoundData::into_sound(d).ok().map(|(s, _)| s)
                        }
                    });
                if let Some(sound) = sound {
                    control.send(MusicCommand::Stinger {
                        sound,
                        quantize,
                        volume,
                    });
                }
            }
            Command::MusicIntensity { value, seconds } => {
                if let Some(control) = &music {
                    control.send(MusicCommand::Intensity { value, seconds });
                }
            }
            Command::MusicStop { quantize, fade } => {
                if let Some(control) = &music {
                    control.send(MusicCommand::Stop { quantize, fade });
                }
            }
            Command::ParkVoice { handle } => {
                if let Some(mut voice) = voices.remove(&handle)
                    && let Some(replay) = voice.replay
                {
                    voice.sound.stop(tween(0.02));
                    parked.insert(
                        handle,
                        Parked {
                            replay,
                            path: voice.path,
                            spatial: voice.spatial,
                            filter: voice.filter,
                            rate: voice.rate,
                        },
                    );
                }
            }
            Command::UnparkVoice { handle, offset } => {
                if let Some(parked_voice) = parked.remove(&handle)
                    && let Some(voice) = start_parked(
                        parked_voice,
                        offset,
                        (&mut mixer, &mut cache, &pinned, stream_over),
                        (&listener, now, &placing),
                    )
                {
                    voices.insert(handle, voice);
                }
            }
            Command::Listener(moved) => {
                listener = moved;
                for voice in voices.values_mut() {
                    apply_spatial(voice, &listener, now, &placing);
                }
            }
            Command::SetVolume {
                handle,
                volume,
                seconds,
            } => {
                if let Some(voice) = voices.get_mut(&handle) {
                    if let Some(state) = voice.spatial.as_mut() {
                        let from = state.volume(now);
                        state.fade = (seconds > 0.0).then_some(Fade {
                            from,
                            to: volume,
                            start: now,
                            seconds,
                        });
                        state.volume = volume;
                        apply_spatial(voice, &listener, now, &placing);
                    } else {
                        voice.volume = volume;
                        voice.sound.set_volume(
                            linear_to_decibels(volume * voice.modulation.0),
                            tween(seconds),
                        );
                    }
                }
            }
            Command::SetPitch { handle, rate } => {
                if let Some(voice) = voices.get_mut(&handle) {
                    voice.rate = rate;
                    voice.sound.set_playback_rate(
                        PlaybackRate(f64::from(rate * voice.doppler * voice.modulation.1)),
                        tween(0.0),
                    );
                }
            }
            Command::Stop { handle, seconds } => {
                if let Some(mut voice) = voices.remove(&handle) {
                    voice.sound.stop(tween(seconds));
                }
                parked.remove(&handle);
            }
            Command::BusVolume {
                bus,
                volume,
                seconds,
            } => mixer.set_volume(bus, linear_to_decibels(volume), seconds),
            Command::BusFilter {
                bus,
                filter,
                seconds,
            } => {
                if let Some(fx) = mixer.fx(bus) {
                    fx.set_filter(filter, seconds);
                }
            }
            Command::AddBus { bus, parent } => {
                if let Err(error) = mixer.add_bus(bus, parent) {
                    ackee_core::log::warn!(%error, bus = bus.name(), "cannot make the bus");
                }
            }
            Command::Duck { bus, key, settings } => {
                if let Some(fx) = mixer.fx(bus) {
                    fx.set_duck(key.map(Bus::index), settings);
                }
            }
            Command::Dynamics(master) => {
                if let Some(fx) = mixer.fx(Bus::Master) {
                    fx.set_dynamics(master.compressor, master.limiter_db);
                }
            }
            Command::VoiceFilter {
                handle,
                filter,
                seconds,
            } => {
                if let Some(voice) = voices.get_mut(&handle) {
                    voice.filter = filter;
                    voice.send_filter(&placing.occlusion, seconds);
                }
            }
            Command::OcclusionSettings(settings) => {
                placing.occlusion = settings;
                for voice in voices.values_mut() {
                    apply_spatial(voice, &listener, now, &placing);
                    voice.send_filter(&placing.occlusion, 0.0);
                }
            }
            Command::Doppler(scale) => {
                placing.doppler = scale;
                for voice in voices.values_mut() {
                    apply_spatial(voice, &listener, now, &placing);
                }
            }
            Command::Velocity { handle, velocity } => {
                if let Some(voice) = voices.get_mut(&handle)
                    && let Some(state) = voice.spatial.as_mut()
                {
                    state.velocity = velocity;
                    apply_spatial(voice, &listener, now, &placing);
                }
            }
            Command::Occlusion {
                handle,
                occlusion: amount,
                route,
            } => {
                if let Some(voice) = voices.get_mut(&handle)
                    && let Some(state) = voice.spatial.as_mut()
                {
                    let filter_changed = state.occlusion != amount;
                    state.occlusion = amount;
                    state.route = route;
                    apply_spatial(voice, &listener, now, &placing);
                    if filter_changed {
                        // A tick's worth of easing, so the cutoff does not step.
                        voice.send_filter(&placing.occlusion, 1.0 / 60.0);
                    }
                }
            }
            Command::StreamOver(bytes) => stream_over = bytes,
            Command::Shape { handle, shape } => {
                if let Some(voice) = voices.get_mut(&handle)
                    && let Some(state) = voice.spatial.as_mut()
                {
                    state.shape = shape;
                    apply_spatial(voice, &listener, now, &placing);
                } else if let Some(state) = parked.get_mut(&handle).and_then(|p| p.spatial.as_mut())
                {
                    state.shape = shape;
                }
            }
            Command::Air(air) => {
                placing.air = air;
                for voice in voices.values_mut() {
                    apply_spatial(voice, &listener, now, &placing);
                }
            }
            Command::Hrtf(on) => placing.hrtf = on,
            Command::Convolution {
                bus,
                convolver,
                mix,
            } => {
                if let Some(Some(control)) = mixer.convolutions.get_mut(bus.index() as usize) {
                    control.set(convolver, mix);
                }
            }
            Command::PlayQuantized {
                bus,
                path,
                volume,
                quantize,
            } => {
                let Some(data) = source(&mut cache, &pinned, &path, stream_over) else {
                    continue;
                };
                let data = data.volume(linear_to_decibels(volume));
                let sound = match data {
                    Source::Static(d) => kira::sound::SoundData::into_sound(d).ok().map(|(s, _)| s),
                    #[cfg(not(target_arch = "wasm32"))]
                    Source::Streaming(d) => {
                        kira::sound::SoundData::into_sound(d).ok().map(|(s, _)| s)
                    }
                };
                if let Some(sound) = sound {
                    let held = quantized::QuantizedSound::new(sound, music_clock.clone(), quantize);
                    if let Err(error) = mixer.play_data(bus, CustomSoundData(Box::new(held))) {
                        ackee_core::log::warn!(%error, "cannot play a sound on the beat");
                    }
                }
            }
            Command::Modulate {
                handle,
                volume,
                pitch,
            } => {
                if let Some(voice) = voices.get_mut(&handle) {
                    voice.modulation = (volume, pitch);
                    if voice.spatial.is_some() {
                        apply_spatial(voice, &listener, now, &placing);
                    } else {
                        voice.sound.set_volume(
                            linear_to_decibels(voice.volume * volume),
                            tween(1.0 / 60.0),
                        );
                    }
                    voice.sound.set_playback_rate(
                        PlaybackRate(f64::from(voice.rate * voice.doppler * pitch)),
                        tween(1.0 / 60.0),
                    );
                }
            }
            Command::BusReverb {
                bus,
                reverb,
                seconds,
            } => mixer.set_reverb(bus, reverb, seconds),
            Command::Shutdown => break,
        }
        // A loop that stopped itself (the device went away, the file was a single frame) is no
        // longer holding its file in the cache, and a positional one-shot that ended is told to
        // the record.
        voices.retain(|handle, voice| {
            let playing = voice.sound.state() != PlaybackState::Stopped;
            if !playing && voice.spatial.is_some() {
                let _ = finished.send(*handle);
            }
            playing
        });
    }
}

/// The player setting binaural sound (headphones) is kept under (Phase 83c): 1 on, 0 off. It
/// wins over a project's `hrtf`.
pub const HRTF_SETTING: &str = "audio.hrtf";

/// The player setting a bus's volume is kept under (Phase 39b): `audio.music_volume` and so
/// on, beside the game's other player settings.
pub fn bus_volume_setting(bus: Bus) -> String {
    format!("audio.{}_volume", bus.name())
}

/// The side-car that marks a sound to stream whatever its size: `<sound>.stream`, empty.
pub fn stream_marker(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".stream");
    path.with_file_name(name)
}

/// Whether the sound at `path`, `size` bytes, streams: it is marked by a side-car, or larger
/// than `stream_over` bytes. Never on the web, where kira has no streaming sounds.
pub fn wants_stream(path: &Path, size: u64, stream_over: Option<u64>) -> bool {
    if cfg!(target_arch = "wasm32") {
        return false;
    }
    stream_over.is_some_and(|limit| size > limit) || ackee_vfs::is_file(stream_marker(path))
}

/// A sound to play: streamed when [`wants_stream`] says so (never cached, and read from the
/// disk or the pack a piece at a time as it plays, see [`open_streaming`]), otherwise decoded
/// whole through the cache. `None` after logging why not.
///
/// Whether a sound streams is decided from its size as the file system knows it, without
/// reading it, so a sound under the limit is read once, to be decoded.
fn source(
    cache: &mut SoundCache,
    pinned: &HashSet<PathBuf>,
    path: &Path,
    stream_over: Option<u64>,
) -> Option<Source> {
    #[cfg(not(target_arch = "wasm32"))]
    if !cache.contains(path) {
        let marked = ackee_vfs::is_file(stream_marker(path));
        if marked || stream_over.is_some() {
            match ackee_vfs::size(path) {
                Ok(size) if wants_stream(path, size, stream_over) => {
                    return match open_streaming(path) {
                        Ok(data) => Some(Source::Streaming(data)),
                        Err(error) => {
                            ackee_core::log::error!(%error, path = %path.display(), "cannot stream sound");
                            None
                        }
                    };
                }
                Ok(_) => {}
                Err(error) => {
                    ackee_core::log::error!(%error, path = %path.display(), "cannot load sound");
                    return None;
                }
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = stream_over;
    decode(cache, pinned, path).map(Source::Static)
}

/// A file from the virtual file system as symphonia reads one: in pieces, seeking as it needs.
/// A primed stream's first bytes come from memory ([`prime_stream`], Phase 83b), the rest from
/// the file.
#[cfg(not(target_arch = "wasm32"))]
struct VfsMedia {
    reader: ackee_vfs::Reader,
    prefix: Option<Arc<Vec<u8>>>,
    /// Where symphonia is, and where the reader is (it is moved only when read past the
    /// prefix).
    position: u64,
    reader_at: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl VfsMedia {
    fn new(reader: ackee_vfs::Reader, prefix: Option<Arc<Vec<u8>>>) -> Self {
        Self {
            reader,
            prefix,
            position: 0,
            reader_at: 0,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::io::Read for VfsMedia {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(prefix) = &self.prefix
            && (self.position as usize) < prefix.len()
        {
            let from = &prefix[self.position as usize..];
            let n = from.len().min(buf.len());
            buf[..n].copy_from_slice(&from[..n]);
            self.position += n as u64;
            return Ok(n);
        }
        if self.reader_at != self.position {
            self.reader_at =
                std::io::Seek::seek(&mut self.reader, std::io::SeekFrom::Start(self.position))?;
        }
        let n = std::io::Read::read(&mut self.reader, buf)?;
        self.position += n as u64;
        self.reader_at = self.position;
        Ok(n)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::io::Seek for VfsMedia {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let len = self.reader.len() as i128;
        let target = match pos {
            std::io::SeekFrom::Start(at) => i128::from(at),
            std::io::SeekFrom::End(delta) => len + i128::from(delta),
            std::io::SeekFrom::Current(delta) => i128::from(self.position) + i128::from(delta),
        };
        if target < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a seek before the start",
            ));
        }
        self.position = target as u64;
        Ok(self.position)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl symphonia_core::io::MediaSource for VfsMedia {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.reader.len())
    }
}

/// A sound that streams (Phase 39b), opened from a mounted pack or the disk: kira decodes it a
/// buffer ahead of where it plays, and the file is read a piece at a time as it does, so a
/// track of any length holds a fixed amount of memory. (A pack entry stored compressed can
/// only be read whole; the cook stores sounds marked to stream as they are, see
/// [`stream_marker`].) A primed stream reads its first bytes from memory.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_streaming(path: &Path) -> Result<StreamingSoundData<FromFileError>, String> {
    let reader = ackee_vfs::open(path).map_err(|e| e.to_string())?;
    let prefix = primed().lock().ok().and_then(|p| p.get(path).cloned());
    StreamingSoundData::from_media_source(VfsMedia::new(reader, prefix)).map_err(|e| e.to_string())
}

/// The streams primed so far, by path.
#[cfg(not(target_arch = "wasm32"))]
fn primed() -> &'static std::sync::Mutex<HashMap<PathBuf, Arc<Vec<u8>>>> {
    static PRIMED: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, Arc<Vec<u8>>>>> =
        std::sync::OnceLock::new();
    PRIMED.get_or_init(Default::default)
}

/// Bytes a stream with no priming of its own is primed with: a few pages of any Ogg.
pub const DEFAULT_PRIME_BYTES: usize = 64 * 1024;

/// Reads a stream's first bytes ahead, so it starts without waiting on the disk (Phase 83b):
/// as many as its cook wrote down (`ACKEE_PRIME_BYTES`, the headers and half a second of
/// audio), or [`DEFAULT_PRIME_BYTES`] for a file the cook did not encode. Called where a
/// sound that will stream is first known (a music track loaded); the bytes are kept until
/// [`unprime_stream`]. Returns how many are held.
#[cfg(not(target_arch = "wasm32"))]
pub fn prime_stream(path: &Path) -> Result<usize, String> {
    if let Some(held) = primed()
        .lock()
        .ok()
        .and_then(|p| p.get(path).map(|b| b.len()))
    {
        return Ok(held);
    }
    let mut reader = ackee_vfs::open(path).map_err(|e| e.to_string())?;
    let len = reader.len() as usize;
    let mut head = vec![0u8; DEFAULT_PRIME_BYTES.min(len)];
    std::io::Read::read_exact(&mut reader, &mut head).map_err(|e| e.to_string())?;
    let wanted = encode::vorbis_comment(&head, "ACKEE_PRIME_BYTES")
        .and_then(|n| n.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_PRIME_BYTES)
        .min(len);
    if wanted > head.len() {
        let mut rest = vec![0u8; wanted - head.len()];
        std::io::Read::read_exact(&mut reader, &mut rest).map_err(|e| e.to_string())?;
        head.extend(rest);
    } else {
        head.truncate(wanted);
    }
    let held = head.len();
    if let Ok(mut map) = primed().lock() {
        map.insert(path.to_owned(), Arc::new(head));
    }
    Ok(held)
}

/// Lets a primed stream's bytes go.
#[cfg(not(target_arch = "wasm32"))]
pub fn unprime_stream(path: &Path) {
    if let Ok(mut map) = primed().lock() {
        map.remove(path);
    }
}

/// The decoded clip for `path`, or `None` after logging why not.
fn decode(
    cache: &mut SoundCache,
    pinned: &HashSet<PathBuf>,
    path: &Path,
) -> Option<StaticSoundData> {
    match cache.get_or_load(path, pinned, load_sound) {
        Ok(data) => Some(data),
        Err(error) => {
            ackee_core::log::error!(%error, path = %path.display(), "cannot load sound");
            None
        }
    }
}

/// A sound file's length in seconds, decoding it (Phase 40d: a container's voices are kept in
/// time by it). Read from a mounted pack or the disk.
pub fn clip_seconds(path: &Path) -> Result<f64, String> {
    load_sound(path).map(|data| data.duration().as_secs_f64())
}

/// Decodes a sound from a mounted pack or the disk.
///
/// Sounds are decoded whole unless they stream (see [`wants_stream`]): a streamed sound reads
/// its file a piece at a time and decodes as it plays ([`open_streaming`]), where a decoded one
/// holds every sample; for a few minutes of music that is ten times the memory or more.
fn load_sound(path: &Path) -> Result<StaticSoundData, String> {
    let bytes = ackee_vfs::read(path).map_err(|e| e.to_string())?;
    StaticSoundData::from_cursor(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())
}

/// Decodes a sound to one channel (left and right averaged) at its own rate, from a mounted
/// pack or the disk: what a synth's sample and granular players play (Phase 64).
pub fn decode_mono(path: &Path) -> Result<(u32, Vec<f32>), String> {
    let data = load_sound(path)?;
    let frames = data
        .frames
        .iter()
        .map(|f| (f.left + f.right) * 0.5)
        .collect();
    Ok((data.sample_rate, frames))
}

fn linear_to_decibels(volume: f32) -> Decibels {
    if volume <= 0.0 {
        Decibels::SILENCE
    } else {
        Decibels(20.0 * volume.log10())
    }
}

/// Writes a 16-bit mono PCM WAV file.
pub fn write_wav(path: &Path, sample_rate: u32, samples: &[f32]) -> std::io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(name: &str, seconds: f32) -> PathBuf {
        let dir = std::env::temp_dir().join("ackee_audio_streaming");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let rate = 22_050;
        let samples: Vec<f32> = (0..(rate as f32 * seconds) as usize)
            .map(|i| (i as f32 * 0.05).sin() * 0.5)
            .collect();
        write_wav(&path, rate, &samples).unwrap();
        path
    }

    /// Phase 39b: a sound over the limit streams, so however often it plays the decoded cache
    /// holds none of it; one under the limit is decoded once and kept.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_streamed_sound_keeps_the_cache_flat() {
        let long = wav("long.wav", 4.0);
        let short = wav("short.wav", 0.1);
        let mut cache = SoundCache::new(DEFAULT_CACHE_BUDGET);
        let pinned = HashSet::new();
        let limit = Some(64 * 1024);
        for _ in 0..5 {
            let played = source(&mut cache, &pinned, &long, limit).expect("it plays");
            assert!(matches!(played, Source::Streaming(_)));
        }
        assert_eq!(cache.bytes(), 0, "a streamed sound is never decoded whole");
        assert!(matches!(
            source(&mut cache, &pinned, &short, limit),
            Some(Source::Static(_))
        ));
        let decoded = cache.bytes();
        assert!(decoded > 0);
        source(&mut cache, &pinned, &short, limit);
        assert_eq!(cache.bytes(), decoded, "decoded once");

        // Without a limit nothing streams, unless a side-car says so.
        assert!(matches!(
            source(&mut cache, &pinned, &long, None),
            Some(Source::Static(_))
        ));
        let marked = wav("marked.wav", 0.1);
        std::fs::write(stream_marker(&marked), "").unwrap();
        assert!(matches!(
            source(&mut cache, &pinned, &marked, None),
            Some(Source::Streaming(_))
        ));
    }

    #[test]
    fn bus_volumes_are_remembered() {
        let mut audio = Audio::silent();
        assert_eq!(audio.bus_volume(Bus::Music), 1.0);
        audio.set_bus_volume(Bus::Music, 0.25);
        assert_eq!(audio.bus_volume(Bus::Music), 0.25);
        assert_eq!(audio.bus_volume(Bus::Sfx), 1.0);
    }

    #[test]
    fn a_positional_sound_is_a_report_line_with_its_place() {
        let mut audio = Audio::silent();
        let shot = audio.next_handle();
        audio.play_at(
            shot,
            Bus::Sfx,
            "assets/sounds/shot.wav",
            Vec3::new(1.5, 0.0, -3.25),
            0.8,
            Spatial::default(),
            false,
        );
        let hum = audio.next_handle();
        audio.play_at(
            hum,
            Bus::Ambience,
            "assets/sounds/hum.ogg",
            Vec3::new(0.0, 2.0, 0.0),
            0.5,
            Spatial {
                min_distance: 2.0,
                max_distance: 12.0,
                rolloff: Rolloff::Linear,
            },
            true,
        );
        audio.note_attached(hum, "Generator");
        audio.stop(hum, 0.0);
        assert_eq!(
            audio.event_lines(Path::new("assets")),
            [
                "spatial 1 once sfx sounds/shot.wav 0.8 at 1.5 0 -3.25 range 1 50 inverse",
                "spatial 2 loop ambience sounds/hum.ogg 0.5 at 0 2 0 range 2 12 linear",
                "spatial 2 attach Generator",
                "loop 2 stop",
            ]
        );
        // The one-shots list the report has always printed is unchanged.
        assert!(audio.played().is_empty());
        // Moving and stopping are kept straight: the loop is gone, the one-shot still there.
        assert!(audio.spatial_sound(hum).is_none() && !audio.is_playing(hum));
        audio.set_position(shot, Vec3::new(-4.0, 0.0, 0.0));
        let mix = audio.spatial_mix(shot).unwrap();
        assert!(mix.left > mix.right, "{mix:?}");
    }

    #[test]
    fn without_a_device_old_positional_one_shots_are_forgotten_first() {
        let mut audio = Audio::silent();
        let looped = audio.next_handle();
        audio.play_at(
            looped,
            Bus::Sfx,
            "a.wav",
            Vec3::ZERO,
            1.0,
            Spatial::default(),
            true,
        );
        for _ in 0..MAX_TRACKED_ONE_SHOTS + 10 {
            let handle = audio.next_handle();
            audio.play_at(
                handle,
                Bus::Sfx,
                "b.wav",
                Vec3::ZERO,
                1.0,
                Spatial::default(),
                false,
            );
        }
        assert_eq!(audio.spatial_handles().count(), MAX_TRACKED_ONE_SHOTS + 1);
        assert!(
            audio.spatial_sound(looped).is_some(),
            "loops stay until stopped"
        );
        assert!(audio.spatial_sound(SoundHandle(2)).is_none());
    }

    #[test]
    fn silent_audio_records_requests() {
        let mut audio = Audio::silent();
        assert!(!audio.has_output());
        audio.play("sounds/pickup.wav", 0.5);
        assert_eq!(
            audio.played(),
            [PlayedSound {
                path: "sounds/pickup.wav".into(),
                volume: 0.5
            }]
        );
    }

    #[test]
    fn generated_wav_decodes() {
        let path = std::env::temp_dir().join(format!("ackee-audio-{}.wav", std::process::id()));
        let samples: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        write_wav(&path, 44_100, &samples).unwrap();
        let data = StaticSoundData::from_file(&path).expect("kira decodes the WAV");
        assert_eq!(data.sample_rate, 44_100);
        assert_eq!(data.frames.len(), 4410);
    }

    #[test]
    fn volume_conversion() {
        assert_eq!(linear_to_decibels(1.0), Decibels(0.0));
        assert!((linear_to_decibels(0.5).0 + 6.02).abs() < 0.01);
        assert_eq!(linear_to_decibels(0.0), Decibels::SILENCE);
    }

    #[test]
    fn handles_count_up_from_one() {
        let mut audio = Audio::silent();
        let rain = audio.play_loop("sounds/rain.ogg", 0.5);
        let wind = audio.play_loop_on(Bus::Ambience, "sounds/wind.ogg", 0.2);
        assert_eq!((rain, wind), (SoundHandle(1), SoundHandle(2)));
        assert!(audio.is_playing(rain));
        audio.stop(rain, 0.0);
        assert!(!audio.is_playing(rain));
        assert!(audio.is_playing(wind), "stopping one leaves the other");
        // One-shots take no id, so a run's loops are numbered the same however many sounds
        // fire between them.
        audio.play("sounds/step.wav", 1.0);
        assert_eq!(audio.play_loop("sounds/fire.wav", 1.0), SoundHandle(3));
    }

    #[test]
    fn one_shots_are_played_and_loops_are_events() {
        let mut audio = Audio::silent();
        audio.play("sounds/step.wav", 1.0);
        let rain = audio.play_loop_on(Bus::Ambience, "sounds/rain.ogg", 0.5);
        audio.set_volume(rain, 0.8);
        audio.stop(rain, 0.0);
        assert_eq!(audio.played().len(), 1, "the loop is not a one-shot");
        assert_eq!(audio.events().len(), 4);
    }

    #[test]
    fn the_report_lines_read_as_the_roadmap_writes_them() {
        let mut audio = Audio::silent();
        let root = Path::new("assets");
        audio.play(root.join("sounds/step.wav"), 1.0);
        let rain = audio.play_loop_on(Bus::Ambience, root.join("sounds/rain.ogg"), 0.5);
        audio.set_volume(rain, 0.8);
        audio.set_pitch(rain, 1.25);
        audio.fade_to(rain, 0.0, 2.0);
        audio.stop(rain, 0.0);
        audio.set_bus_volume(Bus::Ambience, 0.6);
        audio.play_on(Bus::Music, root.join("music/theme.ogg"), 0.4);
        assert_eq!(
            audio.event_lines(root),
            [
                "loop 1 start ambience sounds/rain.ogg 0.5",
                "loop 1 volume 0.8",
                "loop 1 pitch 1.25",
                "loop 1 fade 0 2",
                "loop 1 stop",
                "bus ambience 0.6",
                "sound music music/theme.ogg 0.4",
            ]
        );
    }

    #[test]
    fn a_run_without_loops_adds_no_lines() {
        let mut audio = Audio::silent();
        audio.play("assets/sounds/step.wav", 1.0);
        audio.play("assets/sounds/step.wav", 0.5);
        assert!(
            audio.event_lines(Path::new("assets")).is_empty(),
            "a report of one-shots alone must read exactly as it always did"
        );
    }

    #[test]
    fn a_stop_with_a_fade_says_how_long() {
        let mut audio = Audio::silent();
        let wind = audio.play_loop_on(Bus::Ambience, "wind.ogg", 0.3);
        audio.stop(wind, 1.5);
        assert_eq!(
            audio.event_lines(Path::new("")),
            ["loop 1 start ambience wind.ogg 0.3", "loop 1 stop 1.5"]
        );
    }

    #[test]
    fn a_worked_out_volume_prints_short() {
        // What an ambience controller hands over: 0.3 as an f32 is 0.30000001192092896.
        assert_eq!(number(0.1 + 0.2), "0.3");
        assert_eq!(number(1.0), "1");
        assert_eq!(number(0.5), "0.5");
    }

    #[test]
    fn a_bus_reverb_is_recorded_as_a_line_and_remembered() {
        let mut audio = Audio::silent();
        audio.set_bus_reverb(Bus::Sfx, ReverbPreset::Tunnel.settings(), 0.5);
        audio.set_bus_reverb(Bus::Ambience, ReverbSettings::OFF, 0.0);
        audio.set_bus_reverb(
            Bus::Music,
            ReverbSettings {
                mix: 2.0,
                ..ReverbPreset::Cavern.settings()
            },
            -1.0,
        );
        assert_eq!(
            audio.event_lines(Path::new("")),
            [
                "bus sfx reverb 0.25 0.55 0.6 0.008 0.5",
                "bus ambience reverb off 0",
                "bus music reverb 1 0.88 0.3 0.045 0",
            ]
        );
        assert_eq!(audio.bus_reverb(Bus::Sfx), ReverbPreset::Tunnel.settings());
        assert_eq!(audio.bus_reverb(Bus::Music).mix, 1.0, "clamped");
        assert!(audio.bus_reverb(Bus::Master).is_off());
    }

    #[test]
    fn buses_round_trip_through_their_index_and_name() {
        for bus in Bus::ALL {
            assert_eq!(Bus::from_index(bus.index()), bus);
            assert_eq!(Bus::parse(bus.name()), Some(bus));
        }
        assert_eq!(Bus::from_index(200), Bus::Sfx, "the default bus");
    }

    fn mix_config() -> MixConfig {
        let mut snapshots = BTreeMap::new();
        snapshots.insert(
            "underwater".to_owned(),
            Snapshot {
                buses: [(
                    "sfx".to_owned(),
                    SnapshotBus {
                        volume: Some(0.5),
                        low_pass: Some(500.0),
                        high_pass: None,
                        eq: [None; 3],
                    },
                )]
                .into_iter()
                .collect(),
            },
        );
        MixConfig {
            buses: vec![
                BusDef {
                    name: "dialogue".into(),
                    parent: "master".into(),
                },
                BusDef {
                    name: "radio".into(),
                    parent: "dialogue".into(),
                },
            ],
            ducks: vec![DuckDef {
                bus: "music".into(),
                by: "dialogue".into(),
                settings: DuckSettings::default(),
            }],
            snapshots,
            master: MasterDynamics {
                compressor: None,
                limiter_db: Some(-1.0),
            },
        }
    }

    #[test]
    fn a_snapshot_blended_in_over_a_second_arrives_on_the_frame_it_says() {
        let mut audio = Audio::silent();
        audio.configure(&mix_config()).unwrap();
        audio.set_bus_volume(Bus::Sfx, 0.8);
        audio.blend_snapshot("underwater", 1.0, 1.0).unwrap();
        for frame in 1..=60 {
            audio.advance(1.0 / 60.0);
            let mix = audio.bus_mix(Bus::Sfx);
            if frame < 60 {
                assert!(mix.filter.low_pass > 500.0, "frame {frame}");
                assert!(mix.volume > 0.4, "frame {frame}");
            } else {
                assert_eq!(mix.filter.low_pass, 500.0, "frame 60");
                assert!(
                    (mix.volume - 0.4).abs() < 1e-6,
                    "0.8 times the snapshot's 0.5"
                );
            }
        }
        // Half way out after half a second.
        audio.blend_snapshot("underwater", 0.0, 1.0).unwrap();
        for _ in 0..30 {
            audio.advance(1.0 / 60.0);
        }
        assert!((audio.snapshot_weight("underwater") - 0.5).abs() < 1e-4);
        assert_eq!(
            audio.bus_mix(Bus::Music).volume,
            1.0,
            "music is not in the snapshot"
        );
        assert_eq!(
            audio.bus_volume(Bus::Sfx),
            0.8,
            "the player's volume is kept"
        );
        assert!(audio.blend_snapshot("pause", 1.0, 0.0).is_err());
        assert_eq!(
            audio.event_lines(Path::new("")),
            [
                "bus sfx 0.8",
                "snapshot underwater 1 1",
                "snapshot underwater 0 1",
            ]
        );
    }

    #[test]
    fn a_bus_filter_eases_with_the_clock_and_is_a_line() {
        let mut audio = Audio::silent();
        audio.set_bus_filter(Bus::Music, FilterSettings::low_pass(800.0), 0.5);
        assert!(audio.bus_mix(Bus::Music).filter.is_off(), "not yet");
        for _ in 0..30 {
            audio.advance(1.0 / 60.0);
        }
        assert_eq!(audio.bus_mix(Bus::Music).filter.low_pass, 800.0);
        audio.set_voice_filter(SoundHandle(3), FilterSettings::high_pass(300.0), 0.0);
        assert_eq!(
            audio.event_lines(Path::new("")),
            [
                "bus music filter lp 800 hp 0 0.5",
                "loop 3 filter lp 20000 hp 300 0",
            ]
        );
    }

    #[test]
    fn a_project_bus_has_a_name_an_index_and_a_parent() {
        let mut audio = Audio::silent();
        audio.configure(&mix_config()).unwrap();
        let dialogue = Bus::parse("dialogue").unwrap();
        assert!(matches!(dialogue, Bus::Custom(index) if index >= 4));
        assert_eq!(Bus::from_index(dialogue.index()), dialogue);
        assert_eq!(dialogue.name(), "dialogue");
        assert_eq!(
            Bus::register("dialogue").unwrap(),
            dialogue,
            "registered once"
        );
        audio.play_on(dialogue, "line.wav", 1.0);
        audio.set_bus_volume(dialogue, 0.5);
        assert_eq!(
            audio.event_lines(Path::new("")),
            ["sound dialogue line.wav 1", "bus dialogue 0.5"]
        );
        let mut broken = mix_config();
        broken.buses[1].parent = "voices".into();
        assert!(audio.configure(&broken).is_err());
    }

    #[test]
    fn occlusion_lowers_a_sound_by_its_set_amount_and_a_route_by_its_length() {
        let mut audio = Audio::silent();
        audio.set_occlusion_settings(OcclusionSettings {
            attenuation_db: -10.0,
            low_pass: 800.0,
        });
        let spatial = Spatial {
            min_distance: 1.0,
            max_distance: 40.0,
            rolloff: Rolloff::Linear,
        };
        let handle = audio.next_handle();
        audio.play_at(
            handle,
            Bus::Sfx,
            "step.wav",
            Vec3::new(4.0, 0.0, 0.0),
            1.0,
            spatial,
            true,
        );
        let open = audio.spatial_mix(handle).unwrap().gain;
        audio.set_occlusion(handle, 1.0, None);
        let behind = audio.spatial_mix(handle).unwrap().gain;
        assert!((dsp::to_db(behind) - dsp::to_db(open) + 10.0).abs() < 1e-3);
        audio.set_occlusion(handle, 0.5, None);
        let half = audio.spatial_mix(handle).unwrap().gain;
        assert!((dsp::to_db(half) - dsp::to_db(open) + 5.0).abs() < 1e-3);
        // Through a door 1 m to the left, 21 m all told: as loud as a sound 21 m away, from
        // the door's side.
        audio.set_occlusion(
            handle,
            0.0,
            Some(Route {
                via: Vec3::new(-1.0, 0.0, 0.0),
                length: 21.0,
            }),
        );
        let routed = audio.spatial_mix(handle).unwrap();
        assert!((routed.gain - spatial.attenuation(21.0)).abs() < 1e-6);
        assert!(routed.pan < 0.0, "heard from the door, on the left");
        assert_eq!(audio.occlusion_settings().filter(1.0).low_pass, 800.0);
        assert!(audio.occlusion_settings().filter(0.0).is_off());
        assert!(
            audio
                .event_lines(Path::new(""))
                .iter()
                .all(|l| !l.contains("occlu"))
        );
    }

    fn footstep(handle: u32, priority: u8, file: &str) -> ContainerVoice {
        ContainerVoice {
            handle: SoundHandle(handle),
            container: "steps.sound.ron".into(),
            group: 1,
            limit: 2,
            priority,
            bus: Bus::Sfx,
            path: file.into(),
            volume: 0.9,
            pitch: 1.0,
            place: None,
            looping: false,
            length: 1.0,
        }
    }

    #[test]
    fn a_container_past_its_limit_parks_a_voice_and_brings_it_back_in_time() {
        let mut audio = Audio::silent();
        audio.set_frame(1);
        audio.play_container(footstep(1, 50, "a.wav"));
        audio.advance(0.1);
        audio.set_frame(7);
        audio.play_container(footstep(2, 50, "b.wav"));
        audio.advance(0.1);
        audio.set_frame(13);
        audio.play_container(footstep(3, 50, "c.wav"));
        assert_eq!(
            audio.voice_is_real(SoundHandle(1)),
            Some(false),
            "the oldest went"
        );
        assert!(audio.is_playing(SoundHandle(1)), "kept in time");
        audio.advance(0.1);
        audio.stop(SoundHandle(2), 0.0);
        assert_eq!(audio.voice_is_real(SoundHandle(1)), Some(true));
        // Back where it would have been: 0.3 s in.
        assert!((audio.voice_offset(SoundHandle(1)).unwrap() - 0.3).abs() < 1e-6);
        for _ in 0..10 {
            audio.advance(0.1);
        }
        assert!(!audio.is_playing(SoundHandle(1)), "ended by the clock");
        assert_eq!(audio.voice_is_real(SoundHandle(3)), None);
        assert_eq!(
            audio.event_lines(Path::new("")),
            [
                "container 1 steps.sound.ron sfx a.wav 0.9 1 frame 1",
                "container 2 steps.sound.ron sfx b.wav 0.9 1 frame 7",
                "container 3 steps.sound.ron sfx c.wav 0.9 1 frame 13",
                "voice 1 virtual",
                "loop 2 stop",
                "voice 1 real 0.3",
            ]
        );
    }

    /// The ragdoll playground's impact sounds are FLAC written by
    /// `scripts/make_impact_sounds.py` with verbatim subframes; they decode to their length.
    #[test]
    fn the_playground_s_flac_impact_sounds_decode() {
        let sounds = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../samples/ragdoll_playground_assets/sounds");
        for (name, seconds) in [
            ("thud1.flac", 0.22),
            ("thud3.flac", 0.22),
            ("clack.flac", 0.12),
        ] {
            let length = clip_seconds(&sounds.join(name)).unwrap();
            assert!((length - seconds).abs() < 1e-3, "{name}: {length}");
        }
    }

    /// Phase 40a: the record follows a duck as the device does, from what it knows is playing
    /// on the key bus; where the target changes it writes a line naming the frame.
    #[test]
    fn the_record_ducks_under_a_loud_key_and_lets_go_when_it_ends() {
        let shot = wav("duck_shot.wav", 0.5);
        let mut audio = Audio::silent();
        audio
            .configure(&MixConfig {
                ducks: vec![DuckDef {
                    bus: "ambience".into(),
                    by: "sfx".into(),
                    settings: DuckSettings {
                        amount_db: -6.0,
                        threshold_db: -14.0,
                        attack: 0.05,
                        release: 0.3,
                    },
                }],
                ..Default::default()
            })
            .unwrap();
        let bed = audio.next_handle();
        audio.play_loop_with_handle(bed, Bus::Ambience, &shot, 0.5);
        // Too quiet to duck anything: a tenth of a half-scale file is -26 dB.
        audio.set_frame(1);
        audio.play_on(Bus::Sfx, &shot, 0.1);
        let dt = 1.0f32 / 60.0;
        audio.advance(dt);
        assert_eq!(audio.duck_target_db(Bus::Ambience), 0.0);
        // A full shot: the file peaks at half scale, -6 dB, over the threshold by more than
        // the 6 dB the ducking takes to be all the way down.
        let mut gains = Vec::new();
        for frame in 2..=360u64 {
            audio.set_frame(frame);
            if frame == 10 {
                audio.play_on(Bus::Sfx, &shot, 1.0);
            }
            audio.advance(dt);
            gains.push(audio.duck_gain_db(Bus::Ambience));
        }
        // Down within a few attack times, back up a release later.
        let down = gains[8 + 25];
        assert!((down + 6.0).abs() < 0.01, "{down}");
        assert!(gains[..8].iter().all(|g| *g == 0.0));
        assert_eq!(*gains.last().unwrap(), 0.0, "{gains:?}");
        assert!(
            gains.windows(2).skip(40).all(|w| w[1] >= w[0]),
            "letting go"
        );
        let lines: Vec<String> = audio
            .event_lines(Path::new(""))
            .into_iter()
            .filter(|line| line.starts_with("duck "))
            .collect();
        // Played on frame 10 at the clock's 0.15 s, half a second long: over at 0.65 s, which
        // the thirty-ninth advance, frame 39's, reaches.
        assert_eq!(
            lines,
            ["duck ambience -6 frame 10", "duck ambience 0 frame 39"]
        );
        // Nothing keys a bus nobody ducks under, so nothing is decoded for it.
        assert!(audio.clips.contains_key(&shot));
        assert_eq!(audio.clips.len(), 1);
    }

    /// Phase 40a: one EQ band of a bus or a voice is set without moving its cutoffs or its
    /// other bands, and a snapshot carries EQ bands as it carries cutoffs.
    #[test]
    fn eq_bands_are_set_one_at_a_time_and_snapshots_carry_them() {
        let mut audio = Audio::silent();
        audio.set_bus_filter(Bus::Music, FilterSettings::low_pass(800.0), 0.0);
        let band = EqBand {
            freq: 3_000.0,
            gain_db: -6.0,
            q: 1.4,
        };
        assert!(audio.set_bus_eq(Bus::Music, 1, band, 0.5));
        assert!(!audio.set_bus_eq(Bus::Music, 3, band, 0.0), "three bands");
        let filter = audio.bus_filter(Bus::Music);
        assert_eq!(filter.low_pass, 800.0);
        assert_eq!(filter.eq[1], band);
        assert_eq!(filter.eq[0], FilterSettings::OFF.eq[0]);

        let radio = audio.next_handle();
        audio.play_loop_with_handle(radio, Bus::Sfx, "radio.ogg", 1.0);
        audio.set_voice_filter(radio, FilterSettings::high_pass(300.0), 0.0);
        let shelf = EqBand {
            freq: 4_000.0,
            gain_db: 5.0,
            q: 0.7,
        };
        assert!(audio.set_voice_eq(radio, 2, shelf, 0.0));
        assert_eq!(audio.voice_filter(radio).high_pass, 300.0);
        assert_eq!(audio.voice_filter(radio).eq[2], shelf);
        let lines = audio.event_lines(Path::new(""));
        assert_eq!(
            lines[1],
            "bus music filter lp 800 hp 0 eq 200 0 0.707 eq 3000 -6 1.4 eq 5000 0 0.707 0.5"
        );
        assert_eq!(
            lines[4],
            "loop 1 filter lp 20000 hp 300 eq 200 0 0.707 eq 1000 0 0.707 eq 4000 5 0.7 0"
        );

        let mut config = mix_config();
        config
            .snapshots
            .get_mut("underwater")
            .unwrap()
            .buses
            .get_mut("sfx")
            .unwrap()
            .eq[0] = Some(EqBand {
            freq: 150.0,
            gain_db: 4.0,
            q: 0.707,
        });
        audio.configure(&config).unwrap();
        audio.blend_snapshot("underwater", 1.0, 0.0).unwrap();
        let mix = audio.bus_mix(Bus::Sfx);
        assert_eq!(mix.filter.eq[0].gain_db, 4.0);
        assert_eq!(mix.filter.low_pass, 500.0);
    }

    /// Phase 40b: occlusion's targets are report lines with their frame.
    #[test]
    fn an_occlusion_target_is_a_line_with_its_frame() {
        let mut audio = Audio::silent();
        audio.set_frame(42);
        audio.note_occlusion(SoundHandle(3), 1.0);
        assert_eq!(audio.event_lines(Path::new("")), ["occlusion 3 1 frame 42"]);
    }
}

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

mod cache;
pub mod reverb;
pub mod spatial;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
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

pub use cache::DEFAULT_CACHE_BUDGET;
use cache::SoundCache;
use reverb::{ReverbControl, ReverbEffectBuilder};
pub use reverb::{ReverbPreset, ReverbSettings};
pub use spatial::{Listener, Rolloff, Spatial, SpatialMix};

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
/// [`Bus::Master`] is kira's main track and carries the other three, so lowering it lowers
/// everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bus {
    Master,
    Ambience,
    Sfx,
    Music,
}

impl Bus {
    /// Every bus, in the order their indices run.
    pub const ALL: [Bus; 4] = [Bus::Master, Bus::Ambience, Bus::Sfx, Bus::Music];

    /// The name that reaches a report and a settings file.
    pub fn name(self) -> &'static str {
        match self {
            Bus::Master => "master",
            Bus::Ambience => "ambience",
            Bus::Sfx => "sfx",
            Bus::Music => "music",
        }
    }

    /// The bus's place in [`Bus::ALL`]. Requests that cross a crate boundary carry this rather
    /// than the enum, so that a crate does not have to depend on the audio one to ask for a
    /// sound.
    pub fn index(self) -> u8 {
        match self {
            Bus::Master => 0,
            Bus::Ambience => 1,
            Bus::Sfx => 2,
            Bus::Music => 3,
        }
    }

    /// The bus an [`index`](Bus::index) names, or [`Bus::Sfx`] for a number that names none.
    pub fn from_index(index: u8) -> Bus {
        Bus::ALL.get(index as usize).copied().unwrap_or(Bus::Sfx)
    }

    /// The bus a name means, or `None`.
    pub fn parse(name: &str) -> Option<Bus> {
        Bus::ALL.into_iter().find(|bus| bus.name() == name)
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
                spatial.rolloff.name()
            ),
            AudioEvent::Attach { handle, entity } => format!("spatial {handle} attach {entity}"),
        })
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
    BusVolume {
        bus: Bus,
        volume: f32,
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
    /// Sounds larger than this many bytes stream (Phase 39b).
    StreamOver(Option<u64>),
    Shutdown,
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
    /// Where each bus's reverb was last sent, by [`Bus::index`].
    reverbs: [ReverbSettings; 4],
    /// Each bus's volume as last set, by [`Bus::index`].
    bus_volumes: [f32; 4],
    /// Where positional sounds are heard from.
    listener: Listener,
    /// The positional sounds the record still has: loops until they are stopped, one-shots
    /// until the device says they ended.
    spatial: BTreeMap<SoundHandle, SpatialSound>,
    /// The positional sounds the device finished, sent back from the audio thread (behind a
    /// lock only so that the resource is `Sync`).
    finished: Option<std::sync::Mutex<Receiver<SoundHandle>>>,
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
        let thread = std::thread::Builder::new()
            .name("ackee-audio".into())
            .spawn(move || audio_thread(receiver, ready_send, finished_send, budget))
            .ok();
        match (thread, ready_recv.recv()) {
            (Some(thread), Ok(true)) => {
                let mut audio = Self::silent();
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
            reverbs: [ReverbSettings::OFF; 4],
            bus_volumes: [1.0; 4],
            listener: Listener::default(),
            spatial: BTreeMap::new(),
            finished: None,
        }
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
        self.live.insert(handle);
        self.send(Command::PlayLoop {
            handle,
            bus,
            path,
            volume,
        });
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
        self.spatial.insert(
            handle,
            SpatialSound {
                bus,
                position,
                volume,
                spatial,
                looping,
            },
        );
        self.forget_old_one_shots();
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

    /// What a positional sound sounds like from the listener now: the gains the device plays.
    pub fn spatial_mix(&self, handle: SoundHandle) -> Option<SpatialMix> {
        let sound = self.spatial.get(&handle)?;
        Some(spatial::mix(
            &self.listener,
            sound.position,
            sound.volume,
            &sound.spatial,
        ))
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
        if let Some(sound) = self.spatial.get_mut(&handle) {
            sound.volume = volume;
        }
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
        self.events.push(AudioEvent::Pitch { handle, rate });
        self.send(Command::SetPitch { handle, rate });
    }

    /// Stops a loop, fading out over `seconds` first (0 to stop at once).
    pub fn stop(&mut self, handle: SoundHandle, seconds: f32) {
        self.events.push(AudioEvent::Stop { handle, seconds });
        self.live.remove(&handle);
        self.spatial.remove(&handle);
        self.send(Command::Stop { handle, seconds });
    }

    /// Whether a loop has been started and not stopped.
    ///
    /// Best-effort, and deliberately answered from the record rather than the device: a sound
    /// the mixer dropped (the track ran out of room) still reads as playing, and the answer is
    /// the same with no device at all, which is what a replay needs.
    pub fn is_playing(&self, handle: SoundHandle) -> bool {
        self.live.contains(&handle)
    }

    /// Sets a bus's volume. It multiplies what is playing on it.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.bus_volumes[bus.index() as usize] = volume;
        self.events.push(AudioEvent::BusVolume { bus, volume });
        self.send(Command::BusVolume { bus, volume });
    }

    /// A bus's volume as last set (1 until it is).
    pub fn bus_volume(&self, bus: Bus) -> f32 {
        self.bus_volumes[bus.index() as usize]
    }

    /// Sounds whose files are larger than `bytes` stream (are decoded as they play) rather
    /// than being decoded whole and cached; `None` streams only sounds marked by a side-car
    /// (see [`wants_stream`]). Music and long ambience beds are what this is for.
    pub fn set_stream_over(&mut self, bytes: Option<u64>) {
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
        self.reverbs[bus.index() as usize] = reverb;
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
        self.reverbs[bus.index() as usize]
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

/// The mixer: kira's main track plus one sub-track per [`Bus`], each with its reverb.
struct Mixer {
    manager: AudioManager,
    ambience: TrackHandle,
    sfx: TrackHandle,
    music: TrackHandle,
    /// Each bus's reverb, by [`Bus::index`].
    reverbs: [ReverbControl; 4],
}

impl Mixer {
    /// The mixer, on a manager whose main track was built with `master`'s reverb.
    fn new(mut manager: AudioManager, master: ReverbControl) -> Result<Self, String> {
        let track = |manager: &mut AudioManager| {
            let mut builder = TrackBuilder::new();
            let reverb = builder.add_effect(ReverbEffectBuilder);
            manager
                .add_sub_track(builder)
                .map(|track| (track, reverb))
                .map_err(|e| e.to_string())
        };
        let (ambience, ambience_reverb) = track(&mut manager)?;
        let (sfx, sfx_reverb) = track(&mut manager)?;
        let (music, music_reverb) = track(&mut manager)?;
        Ok(Self {
            manager,
            ambience,
            sfx,
            music,
            reverbs: [master, ambience_reverb, sfx_reverb, music_reverb],
        })
    }

    fn set_reverb(&mut self, bus: Bus, reverb: ReverbSettings, seconds: f32) {
        self.reverbs[bus.index() as usize].set(reverb, seconds);
    }

    fn play_data<D: kira::sound::SoundData>(
        &mut self,
        bus: Bus,
        data: D,
    ) -> Result<D::Handle, String>
    where
        D::Error: std::fmt::Debug,
    {
        match bus {
            Bus::Master => self.manager.main_track().play(data),
            Bus::Ambience => self.ambience.play(data),
            Bus::Sfx => self.sfx.play(data),
            Bus::Music => self.music.play(data),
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

    fn set_volume(&mut self, bus: Bus, volume: Decibels) {
        let tween = tween(0.0);
        match bus {
            Bus::Master => self.manager.main_track().set_volume(volume, tween),
            Bus::Ambience => self.ambience.set_volume(volume, tween),
            Bus::Sfx => self.sfx.set_volume(volume, tween),
            Bus::Music => self.music.set_volume(volume, tween),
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

    fn mix(&mut self, listener: &Listener, now: Instant) -> SpatialMix {
        let volume = self.volume(now);
        spatial::mix(listener, self.position, volume, &self.spatial)
    }
}

/// Sets a positional voice's volume and pan from where the listener is.
fn apply_spatial(voice: &mut Voice, listener: &Listener, now: Instant) {
    let Some(state) = voice.spatial.as_mut() else {
        return;
    };
    let mix = state.mix(listener, now);
    voice
        .sound
        .set_volume(linear_to_decibels(mix.gain), tween(0.0));
    voice.sound.set_panning(Panning(mix.pan), tween(0.0));
}

fn audio_thread(
    commands: Receiver<Command>,
    ready: Sender<bool>,
    finished: Sender<SoundHandle>,
    budget: usize,
) {
    let mut settings = AudioManagerSettings::<DefaultBackend>::default();
    let master_reverb = settings.main_track_builder.add_effect(ReverbEffectBuilder);
    let manager = match AudioManager::<DefaultBackend>::new(settings) {
        Ok(manager) => manager,
        Err(error) => {
            ackee_core::log::warn!(%error, "no audio output device; sounds will be silent");
            let _ = ready.send(false);
            return;
        }
    };
    let mut mixer = match Mixer::new(manager, master_reverb) {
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
    let mut listener = Listener::default();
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
                    apply_spatial(voice, &listener, now);
                }
            }
            continue;
        };
        // A file a loop is playing is never evicted: it is in use, and a volume change would
        // have to decode it again.
        let pinned: HashSet<PathBuf> = voices.values().map(|voice| voice.path.clone()).collect();
        match command {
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
                match mixer.play(bus, data) {
                    Ok(sound) => {
                        voices.insert(
                            handle,
                            Voice {
                                sound,
                                path,
                                spatial: None,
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
                };
                let mix = state.mix(&listener, now);
                let mut data = data
                    .volume(linear_to_decibels(mix.gain))
                    .panning(Panning(mix.pan));
                if looping {
                    data = data.looped();
                }
                match mixer.play(bus, data) {
                    Ok(sound) => {
                        voices.insert(
                            handle,
                            Voice {
                                sound,
                                path,
                                spatial: Some(state),
                            },
                        );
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
                    apply_spatial(voice, &listener, now);
                }
            }
            Command::Listener(moved) => {
                listener = moved;
                for voice in voices.values_mut() {
                    apply_spatial(voice, &listener, now);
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
                        apply_spatial(voice, &listener, now);
                    } else {
                        voice
                            .sound
                            .set_volume(linear_to_decibels(volume), tween(seconds));
                    }
                }
            }
            Command::SetPitch { handle, rate } => {
                if let Some(voice) = voices.get_mut(&handle) {
                    voice
                        .sound
                        .set_playback_rate(PlaybackRate(f64::from(rate)), tween(0.0));
                }
            }
            Command::Stop { handle, seconds } => {
                if let Some(mut voice) = voices.remove(&handle) {
                    voice.sound.stop(tween(seconds));
                }
            }
            Command::BusVolume { bus, volume } => {
                mixer.set_volume(bus, linear_to_decibels(volume));
            }
            Command::StreamOver(bytes) => stream_over = bytes,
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

/// A sound to play: streamed when [`wants_stream`] says so (never cached, so it holds only
/// its file's bytes), otherwise decoded whole through the cache. `None` after logging why not.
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
            match ackee_vfs::read(path) {
                Ok(bytes) if wants_stream(path, bytes.len() as u64, stream_over) => {
                    return match StreamingSoundData::from_cursor(std::io::Cursor::new(bytes)) {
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

/// Decodes a sound from a mounted pack or the disk.
///
/// Sounds are decoded whole unless they stream (see [`wants_stream`]): a streamed sound holds
/// its file's compressed bytes, which [`ackee_vfs`] hands back whole, and decodes as it plays,
/// where a decoded one holds every sample; for a few minutes of music that is ten times the
/// memory or more.
fn load_sound(path: &Path) -> Result<StaticSoundData, String> {
    let bytes = ackee_vfs::read(path).map_err(|e| e.to_string())?;
    StaticSoundData::from_cursor(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())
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
}

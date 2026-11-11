//! Music on the beat (Phase 40e): tracks of stems at a tempo, transitions that land on the next
//! beat or bar line, stingers, and stems faded in and out by an intensity.
//!
//! # To the sample
//!
//! kira can start a sound on a clock tick, but it looks at its clocks once a buffer, so a sound
//! timed that way starts on the first buffer boundary after its tick: up to a few milliseconds
//! late, and later or earlier on a machine with another buffer size. Music cannot drift like
//! that, so the music is one sound of ours, [`MusicSoundData`], that counts samples itself and
//! drives kira's own sounds (static or streaming, so long stems still stream) inside it. A stem
//! due at sample 88,200 is started at exactly that sample, within whatever buffer it falls in,
//! by processing it into the part of the buffer from there on.
//!
//! # Time
//!
//! Each track has an origin, the sample it started on, and its own tempo: beat `n` of a track is
//! at `origin + round(n * 60 * rate / bpm)` samples, and bar `n` at beat `n * beats_per_bar`. A
//! transition asked for with [`Quantize::Bar`] starts the new track on the playing track's next
//! bar line (the one it is on, if it is exactly on one) and fades the old track out from there.
//! With nothing playing, everything starts at once.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use kira::Frame;
use kira::info::Info;
use kira::sound::{Sound, SoundData};

/// Where a musical change lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quantize {
    /// At once.
    Now,
    /// On the next beat.
    Beat,
    /// On the next bar line.
    #[default]
    Bar,
}

impl Quantize {
    /// The name a report line and an asset use.
    pub fn name(self) -> &'static str {
        match self {
            Quantize::Now => "now",
            Quantize::Beat => "beat",
            Quantize::Bar => "bar",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "now" => Some(Self::Now),
            "beat" => Some(Self::Beat),
            "bar" => Some(Self::Bar),
            _ => None,
        }
    }

    /// The ABI's number for it.
    pub fn from_index(index: u8) -> Self {
        match index {
            0 => Self::Now,
            1 => Self::Beat,
            _ => Self::Bar,
        }
    }
}

/// A track's tempo.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tempo {
    pub bpm: f64,
    pub beats_per_bar: u32,
}

impl Tempo {
    /// Samples a beat lasts at `rate`.
    pub fn samples_per_beat(&self, rate: u32) -> f64 {
        60.0 * f64::from(rate) / self.bpm.max(1.0)
    }

    /// The first `quantize` boundary at or after `position` samples into a track: the sample,
    /// counted from the track's start, a change asked for then lands on.
    pub fn next_boundary(&self, position: u64, quantize: Quantize, rate: u32) -> u64 {
        let beats = match quantize {
            Quantize::Now => return position,
            Quantize::Beat => 1,
            Quantize::Bar => self.beats_per_bar.max(1),
        };
        let length = self.samples_per_beat(rate) * f64::from(beats);
        let at = |n: u64| (n as f64 * length).round() as u64;
        // The boundary count can be a hair off after rounding either way: step to the first.
        let mut n = (position as f64 / length).floor() as u64;
        while n > 0 && at(n - 1) >= position {
            n -= 1;
        }
        while at(n) < position {
            n += 1;
        }
        at(n)
    }
}

/// A stem ready to play: one of kira's sounds, made from a file, and the intensities it fades
/// across (`None` for always at full).
pub struct StemSound {
    pub sound: Box<dyn Sound>,
    pub fade: Option<(f32, f32)>,
}

impl std::fmt::Debug for StemSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StemSound")
            .field("fade", &self.fade)
            .finish()
    }
}

impl StemSound {
    /// A stem from any of kira's sound data.
    pub fn new<D: SoundData>(
        data: D,
        fade: Option<(f32, f32)>,
    ) -> Result<(Self, D::Handle), D::Error> {
        let (sound, handle) = data.into_sound()?;
        Ok((Self { sound, fade }, handle))
    }

    /// How loud this stem is at `intensity`.
    pub fn gain(&self, intensity: f32) -> f32 {
        stem_gain(self.fade, intensity)
    }
}

/// How loud a stem that fades across `fade` is at `intensity`: 0 below the first number, 1
/// above the second, in a straight line between (the other way round when the first is
/// larger).
pub fn stem_gain(fade: Option<(f32, f32)>, intensity: f32) -> f32 {
    match fade {
        None => 1.0,
        Some((a, b)) if (b - a).abs() < 1.0e-6 => f32::from(u8::from(intensity >= a)),
        Some((a, b)) => ((intensity - a) / (b - a)).clamp(0.0, 1.0),
    }
}

/// What the music is told, from the audio thread.
pub enum MusicCommand {
    /// Play a track's stems, on `quantize` of the track playing, fading the old one out over
    /// `fade` seconds from there.
    Play {
        tempo: Tempo,
        stems: Vec<StemSound>,
        quantize: Quantize,
        fade: f32,
    },
    /// Play a one-shot on `quantize` of the track playing.
    Stinger {
        sound: Box<dyn Sound>,
        quantize: Quantize,
        volume: f32,
    },
    /// Send the intensity towards a value over a time.
    Intensity { value: f32, seconds: f32 },
    /// Fade everything out over a time, starting on `quantize`.
    Stop { quantize: Quantize, fade: f32 },
}

impl std::fmt::Debug for MusicCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Play {
                tempo,
                stems,
                quantize,
                fade,
            } => f
                .debug_struct("Play")
                .field("tempo", tempo)
                .field("stems", &stems.len())
                .field("quantize", quantize)
                .field("fade", fade)
                .finish(),
            Self::Stinger {
                quantize, volume, ..
            } => f
                .debug_struct("Stinger")
                .field("quantize", quantize)
                .field("volume", volume)
                .finish(),
            Self::Intensity { value, seconds } => f
                .debug_struct("Intensity")
                .field("value", value)
                .field("seconds", seconds)
                .finish(),
            Self::Stop { quantize, fade } => f
                .debug_struct("Stop")
                .field("quantize", quantize)
                .field("fade", fade)
                .finish(),
        }
    }
}

/// Sends the music its commands.
#[derive(Debug)]
pub struct MusicControl {
    sender: Sender<MusicCommand>,
}

impl MusicControl {
    pub fn send(&self, command: MusicCommand) {
        let _ = self.sender.send(command);
    }
}

/// Where the music is, for what follows its beat (a synth's clock, Phase 64): the track heard
/// now's tempo and how many beats into it the music is, as of the end of the last buffer the
/// audio thread mixed.
#[derive(Debug, Default)]
pub struct MusicClock {
    playing: AtomicBool,
    bpm: AtomicU64,
    beat: AtomicU64,
    /// The heard track's beats a bar (Phase 83e: sounds started on the next bar).
    beats_per_bar: AtomicU64,
}

impl MusicClock {
    /// `(beats a minute, beats since the heard track started)`, or `None` with no track heard.
    pub fn now(&self) -> Option<(f64, f64)> {
        self.playing.load(Ordering::Relaxed).then(|| {
            (
                f64::from_bits(self.bpm.load(Ordering::Relaxed)),
                f64::from_bits(self.beat.load(Ordering::Relaxed)),
            )
        })
    }

    /// [`MusicClock::now`] with the heard track's beats a bar.
    pub fn now_with_bar(&self) -> Option<(f64, f64, u32)> {
        let (bpm, beats) = self.now()?;
        let per_bar = self.beats_per_bar.load(Ordering::Relaxed) as u32;
        Some((bpm, beats, per_bar.max(1)))
    }

    /// Puts the clock somewhere, as the music's sound would, for tests of what reads it.
    #[cfg(test)]
    pub(crate) fn set_for_test(&self, bpm: f64, beats: f64, beats_per_bar: u32) {
        self.beats_per_bar
            .store(u64::from(beats_per_bar), Ordering::Relaxed);
        self.set(Some((bpm, beats)));
    }

    fn set(&self, heard: Option<(f64, f64)>) {
        match heard {
            Some((bpm, beat)) => {
                self.bpm.store(bpm.to_bits(), Ordering::Relaxed);
                self.beat.store(beat.to_bits(), Ordering::Relaxed);
                self.playing.store(true, Ordering::Relaxed);
            }
            None => self.playing.store(false, Ordering::Relaxed),
        }
    }
}

/// The music as one of kira's sounds; play it on the music bus once.
#[derive(Debug)]
pub struct MusicSoundData {
    receiver: Receiver<MusicCommand>,
    clock: Arc<MusicClock>,
}

impl MusicSoundData {
    pub fn new(clock: Arc<MusicClock>) -> (Self, MusicControl) {
        let (sender, receiver) = channel();
        (Self { receiver, clock }, MusicControl { sender })
    }
}

impl SoundData for MusicSoundData {
    type Error = ();
    type Handle = ();

    fn into_sound(self) -> Result<(Box<dyn Sound>, Self::Handle), Self::Error> {
        Ok((
            Box::new(MusicSound {
                receiver: self.receiver,
                clock: self.clock,
                rate: 0,
                position: 0,
                tracks: Vec::new(),
                stingers: Vec::new(),
                intensity: 0.0,
                intensity_target: 0.0,
                intensity_step: 0.0,
                scratch: Vec::new(),
                intensities: Vec::new(),
            }),
            (),
        ))
    }
}

/// A gain going from one value to another between two samples.
#[derive(Debug, Clone, Copy)]
struct Ramp {
    start: u64,
    length: u64,
    from: f32,
    to: f32,
}

impl Ramp {
    fn at(&self, position: u64) -> f32 {
        if position <= self.start {
            self.from
        } else if position >= self.start + self.length || self.length == 0 {
            self.to
        } else {
            let t = (position - self.start) as f32 / self.length as f32;
            self.from + (self.to - self.from) * t
        }
    }
}

struct PlayingTrack {
    tempo: Tempo,
    /// The sample it starts on (and its beats count from).
    origin: u64,
    stems: Vec<StemSound>,
    /// Its fade out, once another track has replaced it; it goes when that is over.
    fade_out: Option<Ramp>,
    /// Its fade in.
    fade_in: Ramp,
}

struct Stinger {
    sound: Box<dyn Sound>,
    start: u64,
    volume: f32,
}

struct MusicSound {
    receiver: Receiver<MusicCommand>,
    clock: Arc<MusicClock>,
    /// The device's rate, from the first buffer's `dt`.
    rate: u32,
    /// Samples since the music started.
    position: u64,
    tracks: Vec<PlayingTrack>,
    stingers: Vec<Stinger>,
    intensity: f32,
    intensity_target: f32,
    /// How far the intensity moves a sample.
    intensity_step: f32,
    /// Where each source renders before it is mixed in, and the intensity sample by sample:
    /// kept between buffers so the audio thread does not allocate.
    scratch: Vec<Frame>,
    intensities: Vec<f32>,
}

impl MusicSound {
    /// The sample a change on `quantize` lands on: a boundary of the track that can be heard
    /// now (the newest one that has started), so a stinger asked for while a transition waits
    /// for its bar lands on the beat the listener is hearing. With no track started yet, the
    /// first one waiting's start; with none at all, at once.
    fn when(&self, quantize: Quantize) -> u64 {
        let heard = self.tracks.iter().rev().find(|t| t.origin <= self.position);
        match heard {
            Some(track) => {
                track.origin
                    + track
                        .tempo
                        .next_boundary(self.position - track.origin, quantize, self.rate)
            }
            None => self
                .tracks
                .iter()
                .map(|t| t.origin)
                .min()
                .unwrap_or(self.position),
        }
    }

    fn command(&mut self, command: MusicCommand) {
        let seconds = |s: f32| (f64::from(s.max(0.0)) * f64::from(self.rate)).round() as u64;
        match command {
            MusicCommand::Play {
                tempo,
                stems,
                quantize,
                fade,
            } => {
                let start = self.when(quantize);
                let length = seconds(fade);
                for track in &mut self.tracks {
                    if track.fade_out.is_none() {
                        let from = track.fade_in.at(start);
                        track.fade_out = Some(Ramp {
                            start,
                            length,
                            from,
                            to: 0.0,
                        });
                    }
                }
                let fade_in = if self.tracks.is_empty() {
                    Ramp {
                        start,
                        length: 0,
                        from: 1.0,
                        to: 1.0,
                    }
                } else {
                    Ramp {
                        start,
                        length,
                        from: 0.0,
                        to: 1.0,
                    }
                };
                self.tracks.push(PlayingTrack {
                    tempo,
                    origin: start,
                    stems,
                    fade_out: None,
                    fade_in,
                });
            }
            MusicCommand::Stinger {
                sound,
                quantize,
                volume,
            } => {
                let start = self.when(quantize);
                self.stingers.push(Stinger {
                    sound,
                    start,
                    volume,
                });
            }
            MusicCommand::Intensity { value, seconds: s } => {
                self.intensity_target = value.clamp(0.0, 1.0);
                let samples = seconds(s);
                self.intensity_step = if samples == 0 {
                    f32::INFINITY
                } else {
                    (self.intensity_target - self.intensity).abs() / samples as f32
                };
            }
            MusicCommand::Stop { quantize, fade } => {
                let start = self.when(quantize);
                let length = seconds(fade);
                for track in &mut self.tracks {
                    if track.fade_out.is_none() {
                        let from = track.fade_in.at(start);
                        track.fade_out = Some(Ramp {
                            start,
                            length,
                            from,
                            to: 0.0,
                        });
                    }
                }
            }
        }
    }

    /// The intensity `i` samples into this buffer, moving it along.
    fn step_intensity(&mut self) -> f32 {
        if self.intensity != self.intensity_target {
            let d = self.intensity_target - self.intensity;
            self.intensity = if d.abs() <= self.intensity_step {
                self.intensity_target
            } else {
                self.intensity + self.intensity_step * d.signum()
            };
        }
        self.intensity
    }
}

/// Renders `sound` into `out` from `skip` frames in, scaled sample by sample by `gain(i)`
/// (`i` counted from the buffer's first frame), using `scratch`.
fn mix_into(
    sound: &mut dyn Sound,
    out: &mut [Frame],
    skip: usize,
    scratch: &mut Vec<Frame>,
    dt: f64,
    info: &Info,
    gain: impl Fn(usize) -> f32,
) {
    if skip >= out.len() {
        return;
    }
    let n = out.len() - skip;
    scratch.clear();
    scratch.resize(n, Frame::ZERO);
    sound.process(scratch, dt, info);
    for (i, frame) in scratch.iter().enumerate() {
        let g = gain(skip + i);
        out[skip + i] += *frame * g;
    }
}

impl Sound for MusicSound {
    fn on_start_processing(&mut self) {
        while let Ok(command) = self.receiver.try_recv() {
            self.command(command);
        }
        for track in &mut self.tracks {
            for stem in &mut track.stems {
                stem.sound.on_start_processing();
            }
        }
        for stinger in &mut self.stingers {
            stinger.sound.on_start_processing();
        }
    }

    fn process(&mut self, out: &mut [Frame], dt: f64, info: &Info) {
        if self.rate == 0 {
            self.rate = (1.0 / dt).round() as u32;
        }
        out.fill(Frame::ZERO);
        let n = out.len();
        let start = self.position;
        // The intensity, sample by sample, for the stems' fades.
        let mut intensities = std::mem::take(&mut self.intensities);
        intensities.clear();
        for _ in 0..n {
            intensities.push(self.step_intensity());
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        for track in &mut self.tracks {
            if track.origin >= start + n as u64 {
                continue;
            }
            let skip = track.origin.saturating_sub(start) as usize;
            for stem in &mut track.stems {
                let fade_in = track.fade_in;
                let fade_out = track.fade_out;
                let fade = stem.fade;
                mix_into(
                    stem.sound.as_mut(),
                    out,
                    skip,
                    &mut scratch,
                    dt,
                    info,
                    |i| {
                        let at = start + i as u64;
                        fade_in.at(at)
                            * fade_out.map_or(1.0, |r| r.at(at))
                            * stem_gain(fade, intensities[i])
                    },
                );
            }
        }
        for stinger in &mut self.stingers {
            if stinger.start >= start + n as u64 {
                continue;
            }
            let skip = stinger.start.saturating_sub(start) as usize;
            let volume = stinger.volume;
            mix_into(
                stinger.sound.as_mut(),
                out,
                skip,
                &mut scratch,
                dt,
                info,
                |_| volume,
            );
        }
        self.scratch = scratch;
        self.intensities = intensities;
        self.position += n as u64;
        let now = self.position;
        // Where the heard track is, for synth clocks.
        let heard = self.tracks.iter().rev().find(|t| t.origin <= now);
        if let Some(track) = heard {
            self.clock
                .beats_per_bar
                .store(u64::from(track.tempo.beats_per_bar), Ordering::Relaxed);
        }
        self.clock.set(heard.map(|track| {
            let beats = (now - track.origin) as f64 / track.tempo.samples_per_beat(self.rate);
            (track.tempo.bpm, beats)
        }));
        // Tracks that have faded all the way out go, and stems and stingers that finished.
        self.tracks
            .retain(|t| t.fade_out.is_none_or(|r| r.start + r.length > now));
        for track in &mut self.tracks {
            track.stems.retain(|s| !s.sound.finished());
        }
        self.stingers.retain(|s| !s.sound.finished());
    }

    fn finished(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kira::backend::mock::{MockBackend, MockBackendSettings};
    use kira::sound::static_sound::StaticSoundData;
    use kira::{AudioManager, AudioManagerSettings};

    const RATE: u32 = 1_000;

    /// A silent clip of `seconds` at the test's rate, whose handle says how far it has played.
    fn clip(seconds: f64) -> StaticSoundData {
        StaticSoundData {
            sample_rate: RATE,
            frames: vec![Frame::ZERO; (seconds * f64::from(RATE)) as usize].into(),
            settings: Default::default(),
            slice: None,
        }
    }

    #[test]
    fn boundaries_are_the_next_beat_or_bar_line_at_or_after() {
        let tempo = Tempo {
            bpm: 120.0,
            beats_per_bar: 4,
        };
        // 120 bpm at 48 kHz: 24,000 samples a beat, 96,000 a bar.
        assert_eq!(tempo.next_boundary(0, Quantize::Bar, 48_000), 0);
        assert_eq!(tempo.next_boundary(1, Quantize::Bar, 48_000), 96_000);
        assert_eq!(tempo.next_boundary(96_000, Quantize::Bar, 48_000), 96_000);
        assert_eq!(tempo.next_boundary(50_000, Quantize::Beat, 48_000), 72_000);
        assert_eq!(tempo.next_boundary(50_000, Quantize::Now, 48_000), 50_000);
        // A tempo whose beat is not a whole number of samples: bar n is at round(n * length).
        let odd = Tempo {
            bpm: 130.0,
            beats_per_bar: 4,
        };
        let bar = 4.0 * 60.0 * 44_100.0 / 130.0;
        for n in 1..200u64 {
            let line = (n as f64 * bar).round() as u64;
            assert_eq!(odd.next_boundary(line - 1, Quantize::Bar, 44_100), line);
            assert_eq!(odd.next_boundary(line, Quantize::Bar, 44_100), line);
        }
    }

    #[test]
    fn stems_fade_across_their_intensities() {
        assert_eq!(stem_gain(None, 0.0), 1.0);
        assert_eq!(stem_gain(Some((0.5, 0.9)), 0.4), 0.0);
        assert!((stem_gain(Some((0.5, 0.9)), 0.7) - 0.5).abs() < 1e-6);
        assert_eq!(stem_gain(Some((0.5, 0.9)), 1.0), 1.0);
        assert_eq!(
            stem_gain(Some((0.6, 0.2)), 0.0),
            1.0,
            "fades out as it rises"
        );
    }

    /// Runs the mock device `frames` frames on, a buffer at a time.
    fn run(manager: &mut AudioManager<MockBackend>, frames: usize, buffer: usize) {
        for _ in 0..frames / buffer {
            manager.backend_mut().on_start_processing();
            manager.backend_mut().process();
        }
    }

    #[test]
    fn a_transition_asked_for_mid_bar_starts_on_the_next_bar_line_to_the_sample() {
        // 120 bpm at 1 kHz: a beat is 500 samples, a bar 2,000. Buffers of 64 put the bar line
        // at 2,000 inside the 32nd buffer (1,984 to 2,048), not on its edge.
        let buffer = 64;
        let mut manager = AudioManager::<MockBackend>::new(AudioManagerSettings {
            backend_settings: MockBackendSettings { sample_rate: RATE },
            internal_buffer_size: buffer,
            ..Default::default()
        })
        .unwrap();
        let (music, control) = MusicSoundData::new(Arc::default());
        manager.play(music).unwrap();
        let tempo = Tempo {
            bpm: 120.0,
            beats_per_bar: 4,
        };
        let (first, first_handle) = StemSound::new(clip(10.0), None).unwrap();
        control.send(MusicCommand::Play {
            tempo,
            stems: vec![first],
            quantize: Quantize::Bar,
            fade: 0.5,
        });
        run(&mut manager, 64 * 11, buffer); // 704 samples: mid-bar
        let (second, second_handle) = StemSound::new(clip(10.0), None).unwrap();
        control.send(MusicCommand::Play {
            tempo,
            stems: vec![second],
            quantize: Quantize::Bar,
            fade: 0.5,
        });
        let (sting, sting_handle) = StaticSoundData::into_sound(clip(5.0)).unwrap();
        control.send(MusicCommand::Stinger {
            sound: sting,
            quantize: Quantize::Beat,
            volume: 1.0,
        });
        run(&mut manager, 64 * 21, buffer); // to 2,048
        // kira publishes where a sound is at the start of the next buffer.
        manager.backend_mut().on_start_processing();
        // 48 samples past the bar line at 2,000, at 1 kHz.
        assert!(
            (second_handle.position() - 0.048).abs() < 1e-9,
            "{}",
            second_handle.position()
        );
        assert!((first_handle.position() - 2.048).abs() < 1e-9);
        // The stinger, asked for at 704, landed on the beat at 1,000.
        assert!(
            (sting_handle.position() - 1.048).abs() < 1e-9,
            "{}",
            sting_handle.position()
        );
    }
}

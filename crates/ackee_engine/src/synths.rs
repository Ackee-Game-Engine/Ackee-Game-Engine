//! Synths in the engine (Phase 64): `*.synth.ron` graphs played on the audio thread,
//! controlled from gameplay by handle, and kept in the run's report to the bit.
//!
//! A synth is built once per asset ([`ackee_synth::Program`], its sample files decoded through
//! the asset root) and played as a voice of its own on kira's thread. Gameplay sets its
//! parameters and fires its triggers by name; each reaches the voice at the start of its next
//! block. Every call is also written down against the fixed tick it was made on, so the report
//! can render each synth offline from its start to the run's end and hash the samples: two runs
//! that drove a synth the same way, from C++ or from Rust, report the same hash, and that is
//! what the parity check compares. A run without an audio device plays nothing and reports the
//! same.
//!
//! A clock that follows the music (40e) is rendered against the music the record has: each
//! track from the tick it was asked for on, landing on the beat or bar the live music lands it
//! on, at its tempo ([`MusicLog`]). Live, a track starts when the audio thread gets to the
//! request, up to a buffer after the tick, so a live synth can be that much off the report's;
//! the report is what two runs compare.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use ackee_audio::music::MusicClock;
use ackee_audio::{Audio, AudioEvent, Bus, Quantize, SoundHandle, Spatial, Tempo};
use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_synth::{Event, Program, SampleData, SynthControl, SynthSoundData, TempoSource};

use crate::game::GameAssets;

/// The rate a synth is rendered at for the report.
pub const REPORT_RATE: u32 = 48_000;

/// The music's clock, as a synth's clocks follow it.
struct MusicTempo(Arc<MusicClock>);

impl TempoSource for MusicTempo {
    fn now(&self, _sample: u64, _rate: u32) -> Option<(f64, f64)> {
        self.0.now()
    }
}

/// The music gameplay asked for, by fixed tick: a track at its tempo (`None` to stop), on which
/// beat or bar of the one playing, fading over how long. What the report's renders follow.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MusicLog(pub Vec<(u64, Option<Tempo>, Quantize, f32)>);

/// Writes down a music request on this tick, for the report's renders.
pub fn note_music(world: &mut World, tempo: Option<Tempo>, quantize: Quantize, fade: f32) {
    let now = tick(world);
    if world.resource::<MusicLog>().is_none() {
        world.insert_resource(MusicLog::default());
    }
    if let Some(log) = world.resource_mut::<MusicLog>() {
        log.0.push((now, tempo, quantize, fade));
    }
}

/// One stretch of the music as the record has it: a track heard from `from` (a sample at
/// [`REPORT_RATE`], counted from tick 0) until `until`, its beats counted from `origin`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Heard {
    from: u64,
    until: Option<u64>,
    origin: u64,
    tempo: Tempo,
}

/// The music as the record has it, for a synth started at `offset` samples: what a clock that
/// follows the music reads in the report's render.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedTempo {
    heard: Vec<Heard>,
    offset: u64,
}

impl RecordedTempo {
    /// The music `log` describes, as the live music plays it (`ackee_audio::music`): a track
    /// asked for while another plays starts on that one's next beat or bar line; the track it
    /// replaces, or the one a stop ends, fades out from that line and is gone when the fade ends.
    pub fn from_log(log: &MusicLog, per_tick: f64, offset: u64) -> Self {
        let mut heard: Vec<Heard> = Vec::new();
        for &(tick, tempo, quantize, fade) in &log.0 {
            let asked = (tick as f64 * per_tick).round() as u64;
            let playing = heard
                .last()
                .filter(|h| h.until.is_none_or(|until| until > asked))
                .copied();
            let lands = playing.map_or(asked, |h| {
                h.origin
                    + h.tempo
                        .next_boundary(asked.saturating_sub(h.origin), quantize, REPORT_RATE)
            });
            // The track playing fades out from where the change lands, and is gone when the
            // fade ends, whether a new track replaces it or the music stops.
            let fade = (f64::from(fade.max(0.0)) * f64::from(REPORT_RATE)).round() as u64;
            if let Some(last) = heard.last_mut().filter(|_| playing.is_some()) {
                let ends = lands + fade;
                last.until = Some(last.until.map_or(ends, |until| until.min(ends)));
            }
            if let Some(tempo) = tempo {
                heard.push(Heard {
                    from: lands,
                    until: None,
                    origin: lands,
                    tempo,
                });
            }
        }
        Self { heard, offset }
    }
}

impl TempoSource for RecordedTempo {
    fn now(&self, sample: u64, rate: u32) -> Option<(f64, f64)> {
        // Renders for the report are at its rate; another rate is scaled to it.
        let at = self.offset
            + (sample as f64 * f64::from(REPORT_RATE) / f64::from(rate.max(1))).round() as u64;
        let heard = self
            .heard
            .iter()
            .rev()
            .find(|h| h.from <= at && h.until.is_none_or(|until| at < until))?;
        let beats = (at - heard.origin) as f64 / heard.tempo.samples_per_beat(REPORT_RATE);
        Some((heard.tempo.bpm, beats))
    }
}

/// One synth gameplay started.
#[derive(Debug)]
struct PlayingSynth {
    path: String,
    program: Arc<Program>,
    seed: u64,
    volume: f32,
    /// Where it is heard from, or `None` for everywhere at once.
    position: Option<Vec3>,
    /// The fixed tick it started on, and what was done to it since, by tick.
    start: u64,
    log: Vec<(u64, Event)>,
    stopped: bool,
    control: Option<SynthControl>,
}

/// Every synth asset built, and every synth started this run, by handle.
#[derive(Debug, Default)]
pub struct Synths {
    programs: HashMap<String, Arc<Program>>,
    playing: BTreeMap<u32, PlayingSynth>,
}

/// Builds a `*.synth.ron` (relative to `asset_root`), its samples decoded from beside it.
pub fn load_program(asset_root: &Path, path: &str) -> Result<Program, String> {
    let text = ackee_vfs::read_to_string(asset_root.join(path))
        .map_err(|e| format!("cannot read `{path}`: {e}"))?;
    let samples = |file: &str| -> Option<Arc<SampleData>> {
        ackee_audio::decode_mono(&asset_root.join(file))
            .ok()
            .map(|(rate, frames)| Arc::new(SampleData { rate, frames }))
    };
    Program::parse(&text, &asset_root.join(path), &samples).map_err(|e| format!("`{path}`: {e}"))
}

fn tick(world: &World) -> u64 {
    world.resource::<FixedTime>().map_or(0, FixedTime::tick)
}

fn step(world: &World) -> f64 {
    world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, |t| f64::from(t.step_secs()))
}

/// Starts a synth: everywhere at once, or at `position`. Its handle, or `None` (logged) for an
/// asset that does not build.
pub fn play(world: &mut World, path: &str, volume: f32, position: Option<Vec3>) -> Option<u32> {
    let root = world
        .resource::<GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    if world.resource::<Synths>().is_none() {
        world.insert_resource(Synths::default());
    }
    let program = match world
        .resource::<Synths>()
        .and_then(|s| s.programs.get(path).cloned())
    {
        Some(program) => program,
        None => match load_program(&root, path) {
            Ok(program) => {
                let program = Arc::new(program);
                if let Some(synths) = world.resource_mut::<Synths>() {
                    synths.programs.insert(path.to_owned(), program.clone());
                }
                program
            }
            Err(error) => {
                ackee_core::log::warn!(%error, "a synth does not play");
                return None;
            }
        },
    };
    let start = tick(world);
    let audio = world.resource_mut::<Audio>()?;
    let handle = audio.next_handle();
    let seed = 0x51A7_0000_u64 ^ u64::from(handle.0).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    audio.note(AudioEvent::Synth {
        handle,
        bus: Bus::Sfx,
        path: path.into(),
        volume,
    });
    let control = audio.has_output().then(|| {
        let tempo: Arc<dyn TempoSource> = Arc::new(MusicTempo(audio.music_clock()));
        let (control, data) = SynthSoundData::new(program.clone(), seed, Some(tempo));
        audio.play_custom(Bus::Sfx, data.into_boxed());
        control
    });
    let listener = audio.listener();
    let synth = PlayingSynth {
        path: path.to_owned(),
        program,
        seed,
        volume,
        position,
        start,
        log: Vec::new(),
        stopped: false,
        control,
    };
    place(&synth, &listener);
    world
        .resource_mut::<Synths>()?
        .playing
        .insert(handle.0, synth);
    Some(handle.0)
}

/// Sets where the listener hears a synth from.
fn place(synth: &PlayingSynth, listener: &ackee_audio::Listener) {
    let Some(control) = &synth.control else {
        return;
    };
    match synth.position {
        Some(position) => {
            let mix =
                ackee_audio::spatial::mix(listener, position, synth.volume, &Spatial::default());
            control.set_mix(mix.gain, mix.pan);
        }
        None => control.set_mix(synth.volume, 0.0),
    }
}

/// Does `f` to a playing synth, writing the event down and handing it to its voice.
fn with_synth(
    world: &mut World,
    handle: u32,
    event: impl FnOnce(&Program) -> Option<Event>,
) -> bool {
    let now = tick(world);
    let Some(synth) = world
        .resource_mut::<Synths>()
        .and_then(|s| s.playing.get_mut(&handle))
        .filter(|s| !s.stopped)
    else {
        return false;
    };
    let Some(event) = event(&synth.program) else {
        return false;
    };
    synth.log.push((now, event));
    if let Some(control) = &synth.control {
        control.send(event);
    }
    if let Event::Stop(_) = event {
        synth.stopped = true;
    }
    true
}

/// Sets a synth's parameter by name. False for a synth or parameter that is not there.
pub fn set(world: &mut World, handle: u32, parameter: &str, value: f32) -> bool {
    let set = with_synth(world, handle, |p| {
        p.parameter(parameter).map(|i| Event::Set(i, value))
    });
    if set && let Some(audio) = world.resource_mut::<Audio>() {
        audio.note(AudioEvent::SynthSet {
            handle: SoundHandle(handle),
            parameter: parameter.to_owned(),
            value,
        });
    }
    set
}

/// Fires a synth's trigger by name.
pub fn trigger(world: &mut World, handle: u32, name: &str) -> bool {
    let fired = with_synth(world, handle, |p| p.trigger(name).map(Event::Trigger));
    if fired && let Some(audio) = world.resource_mut::<Audio>() {
        audio.note(AudioEvent::SynthTrigger {
            handle: SoundHandle(handle),
            trigger: name.to_owned(),
        });
    }
    fired
}

/// Fades a synth out over `seconds` and ends it.
pub fn stop(world: &mut World, handle: u32, seconds: f32) -> bool {
    let stopped = with_synth(world, handle, |_| Some(Event::Stop(seconds)));
    if stopped && let Some(audio) = world.resource_mut::<Audio>() {
        audio.note(AudioEvent::Stop {
            handle: SoundHandle(handle),
            seconds,
        });
    }
    stopped
}

/// Moves a positioned synth (or places one that played everywhere).
pub fn set_position(world: &mut World, handle: u32, position: Vec3) -> bool {
    let listener = world
        .resource::<Audio>()
        .map(Audio::listener)
        .unwrap_or_default();
    match world
        .resource_mut::<Synths>()
        .and_then(|s| s.playing.get_mut(&handle))
    {
        Some(synth) => {
            synth.position = Some(position);
            place(synth, &listener);
            true
        }
        None => false,
    }
}

/// A synth's parameter as gameplay last set it (its default before that).
pub fn parameter(world: &World, handle: u32, name: &str) -> Option<f32> {
    let synth = world.resource::<Synths>()?.playing.get(&handle)?;
    let index = synth.program.parameter(name)?;
    let set = synth.log.iter().rev().find_map(|(_, event)| match event {
        Event::Set(i, value) if *i == index => Some(*value),
        _ => None,
    });
    Some(set.unwrap_or(synth.program.parameters()[index].default))
}

/// Whether a synth is playing: started, and not stopped.
pub fn is_playing(world: &World, handle: u32) -> bool {
    world
        .resource::<Synths>()
        .and_then(|s| s.playing.get(&handle))
        .is_some_and(|s| !s.stopped)
}

/// Each frame: positioned synths are heard from where the listener is now.
pub fn update_synths(world: &mut World) {
    let Some(listener) = world.resource::<Audio>().map(Audio::listener) else {
        return;
    };
    if let Some(synths) = world.resource_mut::<Synths>() {
        for synth in synths.playing.values().filter(|s| s.position.is_some()) {
            place(synth, &listener);
        }
    }
}

/// Each synth of the run rendered offline from its start to now at [`REPORT_RATE`], hashed:
/// `"<handle> <path>"` to the hash. The same calls on the same ticks give the same hashes.
pub fn synth_hashes(world: &World) -> BTreeMap<String, u64> {
    let Some(synths) = world.resource::<Synths>() else {
        return BTreeMap::new();
    };
    let now = tick(world);
    let per_tick = step(world) * f64::from(REPORT_RATE);
    let frame =
        |tick: u64, start: u64| ((tick.saturating_sub(start)) as f64 * per_tick).round() as usize;
    let music = world.resource::<MusicLog>().cloned().unwrap_or_default();
    synths
        .playing
        .iter()
        .map(|(handle, synth)| {
            let events: Vec<(usize, Event)> = synth
                .log
                .iter()
                .map(|(tick, event)| (frame(*tick, synth.start), *event))
                .collect();
            let offset = (synth.start as f64 * per_tick).round() as u64;
            let tempo: Arc<dyn TempoSource> =
                Arc::new(RecordedTempo::from_log(&music, per_tick, offset));
            let samples = ackee_synth::render_with_tempo(
                &synth.program,
                REPORT_RATE,
                synth.seed,
                frame(now, synth.start),
                &events,
                Some(tempo),
            );
            (
                format!("{handle} {}", synth.path),
                ackee_synth::hash(&samples),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPO: Tempo = Tempo {
        bpm: 120.0,
        beats_per_bar: 4,
    };

    /// The music a report's render follows lands where the live music would: a track asked
    /// for with nothing playing starts at once, the next on the playing one's bar line, and a
    /// stop is heard until its fade ends.
    #[test]
    fn the_recorded_music_lands_where_the_live_music_does() {
        // 800 samples a tick: sixty ticks a second at the report's 48 kHz.
        let per_tick = 800.0;
        let log = MusicLog(vec![
            (0, Some(TEMPO), Quantize::Bar, 0.0),
            // Asked for at 24,000 (half a second, beat 1): lands on the bar at 96,000.
            (
                30,
                Some(Tempo {
                    bpm: 90.0,
                    beats_per_bar: 4,
                }),
                Quantize::Bar,
                1.0,
            ),
            // Asked for at 160,000 at 90 bpm, a beat every 32,000 from 96,000: on the beat at
            // 160,000 itself, fading for half a second.
            (200, None, Quantize::Beat, 0.5),
        ]);
        let music = RecordedTempo::from_log(&log, per_tick, 0);
        assert_eq!(music.now(0, REPORT_RATE), Some((120.0, 0.0)));
        assert_eq!(music.now(24_000, REPORT_RATE), Some((120.0, 1.0)));
        assert_eq!(music.now(95_999, REPORT_RATE).unwrap().0, 120.0);
        assert_eq!(music.now(96_000, REPORT_RATE), Some((90.0, 0.0)));
        assert_eq!(music.now(128_000, REPORT_RATE), Some((90.0, 1.0)));
        assert_eq!(music.now(183_999, REPORT_RATE).unwrap().0, 90.0);
        assert_eq!(music.now(184_000, REPORT_RATE), None, "faded out");
        // A synth that started later reads the same music from its own first sample.
        let later = RecordedTempo::from_log(&log, per_tick, 96_000);
        assert_eq!(later.now(32_000, REPORT_RATE), Some((90.0, 1.0)));
        // With no music it has none to give, and a clock runs at its own tempo.
        let none = RecordedTempo::from_log(&MusicLog::default(), per_tick, 0);
        assert_eq!(none.now(0, REPORT_RATE), None);
    }
}

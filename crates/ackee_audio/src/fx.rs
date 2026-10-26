//! The effect every bus's track and every filtered voice's track carries (Phase 40a): the
//! [`dsp`](crate::dsp) filters, then ducking under another bus, then (on the master bus) a
//! compressor and a limiter, and last a meter that tells the ducking on other buses how loud
//! this one is.
//!
//! The meters are a shared table of levels, one per bus, written once a buffer by each bus's
//! effect and read by the effects that duck under it. A bus therefore hears its key a buffer
//! late at most, a few milliseconds, which is far inside any ducking attack.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use kira::Frame;
use kira::command::{CommandReader, CommandWriter, command_writer_and_reader};
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;

use crate::dsp::{
    Compressor, CompressorSettings, DuckSettings, Ducker, FilterSettings, Filters, Limiter, to_db,
};

/// The most buses a mixer has, the four fixed ones included.
pub const MAX_BUSES: usize = 64;

/// Each bus's level in dBFS, as the bits of an `f32`, by bus index.
#[derive(Debug)]
pub(crate) struct Levels([AtomicU32; MAX_BUSES]);

impl Levels {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(std::array::from_fn(|_| {
            AtomicU32::new((-200.0f32).to_bits())
        })))
    }

    pub(crate) fn get(&self, bus: u8) -> f32 {
        self.0.get(bus as usize).map_or(-200.0, |level| {
            f32::from_bits(level.load(Ordering::Relaxed))
        })
    }

    fn set(&self, bus: u8, db: f32) {
        if let Some(level) = self.0.get(bus as usize) {
            level.store(db.to_bits(), Ordering::Relaxed);
        }
    }
}

type FilterCommand = (FilterSettings, f32);
type DuckCommand = (Option<u8>, DuckSettings);
type DynamicsCommand = (Option<CompressorSettings>, Option<f32>);
/// Where a binaural voice is heard from: azimuth and elevation in degrees (Phase 83c).
type DirectionCommand = (f32, f32);

/// Changes a track's effect from outside the renderer. The latest change before the renderer's
/// next buffer wins.
pub(crate) struct FxControl {
    filter: CommandWriter<FilterCommand>,
    duck: CommandWriter<DuckCommand>,
    dynamics: CommandWriter<DynamicsCommand>,
    direction: CommandWriter<DirectionCommand>,
    binaural: bool,
}

impl FxControl {
    pub(crate) fn set_filter(&mut self, settings: FilterSettings, seconds: f32) {
        self.filter.write((settings, seconds));
    }

    /// Ducks under the bus `key` (none to stop).
    pub(crate) fn set_duck(&mut self, key: Option<u8>, settings: DuckSettings) {
        self.duck.write((key, settings));
    }

    pub(crate) fn set_dynamics(
        &mut self,
        compressor: Option<CompressorSettings>,
        limiter: Option<f32>,
    ) {
        self.dynamics.write((compressor, limiter));
    }

    /// Whether the track convolves its sound for headphones (Phase 83c).
    pub(crate) fn binaural(&self) -> bool {
        self.binaural
    }

    /// Where a binaural track's sound is heard from.
    pub(crate) fn set_direction(&mut self, direction: crate::hrtf::Direction) {
        self.direction
            .write((direction.azimuth, direction.elevation));
    }
}

/// Builds the effect: `bus` is the index whose meter it writes (none for a voice's track).
pub(crate) struct FxBuilder {
    bus: Option<u8>,
    levels: Arc<Levels>,
    binaural: bool,
}

impl FxBuilder {
    pub(crate) fn new(bus: Option<u8>, levels: Arc<Levels>) -> Self {
        Self {
            bus,
            levels,
            binaural: false,
        }
    }

    /// A voice's track that convolves its sound with head-related responses (Phase 83c).
    pub(crate) fn binaural(mut self) -> Self {
        self.binaural = true;
        self
    }
}

impl EffectBuilder for FxBuilder {
    type Handle = FxControl;

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        let (filter, filter_reader) = command_writer_and_reader();
        let (duck, duck_reader) = command_writer_and_reader();
        let (dynamics, dynamics_reader) = command_writer_and_reader();
        let (direction, direction_reader) = command_writer_and_reader();
        (
            Box::new(FxEffect {
                bus: self.bus,
                levels: self.levels,
                sample_rate: 48_000,
                filters: None,
                duck: None,
                compressor: None,
                limiter: None,
                meter: 0.0,
                filter_reader,
                duck_reader,
                dynamics_reader,
                binaural: self
                    .binaural
                    .then(|| crate::hrtf::Binaural::new(crate::hrtf::Direction::AHEAD)),
                direction_reader,
                mono: Vec::new(),
                stereo: Vec::new(),
            }),
            FxControl {
                filter,
                duck,
                dynamics,
                direction,
                binaural: self.binaural,
            },
        )
    }
}

struct FxEffect {
    bus: Option<u8>,
    levels: Arc<Levels>,
    sample_rate: u32,
    filters: Option<Filters>,
    duck: Option<(u8, Ducker)>,
    compressor: Option<Compressor>,
    limiter: Option<Limiter>,
    /// The meter's envelope, linear.
    meter: f32,
    filter_reader: CommandReader<FilterCommand>,
    duck_reader: CommandReader<DuckCommand>,
    dynamics_reader: CommandReader<DynamicsCommand>,
    /// A binaural voice's convolution and where it is heard from (Phase 83c), and room for a
    /// buffer of its samples.
    binaural: Option<crate::hrtf::Binaural>,
    direction_reader: CommandReader<DirectionCommand>,
    mono: Vec<f32>,
    stereo: Vec<[f32; 2]>,
}

/// How fast the meter falls: about 60 dB in a third of a second at 48 kHz.
const METER_RELEASE: f32 = 0.9995;

impl Effect for FxEffect {
    fn init(&mut self, sample_rate: u32, internal_buffer_size: usize) {
        self.sample_rate = sample_rate;
        self.filters = Some(Filters::new(sample_rate));
        if self.binaural.is_some() {
            self.mono = Vec::with_capacity(internal_buffer_size);
            self.stereo = Vec::with_capacity(internal_buffer_size);
        }
    }

    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        let target = self.filters.as_ref().map(Filters::target);
        self.sample_rate = sample_rate;
        let mut filters = Filters::new(sample_rate);
        if let Some(target) = target {
            filters.set(target, 0.0);
        }
        self.filters = Some(filters);
        if let Some((key, ducker)) = self.duck.take() {
            self.duck = Some((key, Ducker::new(ducker.settings, sample_rate)));
        }
        if let Some(compressor) = self.compressor.take() {
            self.compressor = Some(Compressor::new(compressor.settings, sample_rate));
        }
        if let Some(limiter) = self.limiter.take() {
            self.limiter = Some(Limiter::new(to_db(limiter.ceiling), 0.1, sample_rate));
        }
    }

    fn on_start_processing(&mut self) {
        if let (Some((settings, seconds)), Some(filters)) =
            (self.filter_reader.read(), &mut self.filters)
        {
            filters.set(settings, seconds);
        }
        if let Some((key, settings)) = self.duck_reader.read() {
            match (&mut self.duck, key) {
                // The same key with new settings keeps where the gain is, so it does not jump.
                (Some((old, ducker)), Some(key)) if *old == key => ducker.settings = settings,
                (_, key) => {
                    self.duck = key.map(|key| (key, Ducker::new(settings, self.sample_rate)));
                }
            }
        }
        if let (Some((azimuth, elevation)), Some(binaural)) =
            (self.direction_reader.read(), &mut self.binaural)
        {
            binaural.set_direction(crate::hrtf::Direction { azimuth, elevation });
        }
        if let Some((compressor, limiter)) = self.dynamics_reader.read() {
            self.compressor = compressor.map(|c| Compressor::new(c, self.sample_rate));
            self.limiter = limiter.map(|db| Limiter::new(db, 0.1, self.sample_rate));
        }
    }

    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        if let Some(filters) = &mut self.filters
            && !filters.is_idle()
        {
            for frame in input.iter_mut() {
                let [l, r] = filters.frame([frame.left, frame.right]);
                frame.left = l;
                frame.right = r;
            }
        }
        if let Some(binaural) = &mut self.binaural {
            // The sound was mixed in the middle; both sides are the same, so one is the mono.
            self.mono.clear();
            self.mono
                .extend(input.iter().map(|f| (f.left + f.right) * 0.5));
            self.stereo.clear();
            self.stereo.resize(input.len(), [0.0; 2]);
            binaural.process(&self.mono, &mut self.stereo);
            for (frame, [l, r]) in input.iter_mut().zip(&self.stereo) {
                frame.left = *l;
                frame.right = *r;
            }
        }
        if let Some((key, ducker)) = &mut self.duck {
            let key_db = self.levels.get(*key);
            if !(ducker.is_idle() && ducker.settings.target_db(key_db) == 0.0) {
                for frame in input.iter_mut() {
                    let gain = ducker.step(key_db);
                    frame.left *= gain;
                    frame.right *= gain;
                }
            }
        }
        if let Some(compressor) = &mut self.compressor {
            for frame in input.iter_mut() {
                let [l, r] = compressor.frame([frame.left, frame.right]);
                frame.left = l;
                frame.right = r;
            }
        }
        if let Some(limiter) = &mut self.limiter {
            for frame in input.iter_mut() {
                let [l, r] = limiter.frame([frame.left, frame.right]);
                frame.left = l;
                frame.right = r;
            }
        }
        if let Some(bus) = self.bus {
            for frame in input.iter() {
                let peak = frame.left.abs().max(frame.right.abs());
                self.meter = peak.max(self.meter * METER_RELEASE);
            }
            if self.meter < 1.0e-10 {
                self.meter = 0.0;
            }
            self.levels.set(bus, to_db(self.meter));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::EqBand;
    use kira::info::MockInfoBuilder;

    const RATE: u32 = 48_000;
    const BLOCK: usize = 512;

    /// The level in decibels of the last half of `frames`, as a sine's peak.
    fn level_db(frames: &[Frame]) -> f32 {
        let tail = &frames[frames.len() / 2..];
        let rms = (tail.iter().map(|f| f.left * f.left).sum::<f32>() / tail.len() as f32).sqrt();
        to_db(rms * std::f32::consts::SQRT_2)
    }

    fn tone(freq: f32, amplitude: f32, from: usize, n: usize) -> Vec<Frame> {
        (from..from + n)
            .map(|i| {
                let x = (std::f32::consts::TAU * freq * i as f32 / RATE as f32).sin() * amplitude;
                Frame::new(x, x)
            })
            .collect()
    }

    /// Phase 40a, the mixer's half: a bus's effect applies the EQ it is sent, and ducks under
    /// the bus whose meter is its key, through the shared meters, a buffer at a time as kira
    /// runs them.
    #[test]
    fn a_bus_effect_applies_its_eq_and_ducks_under_its_key() {
        let levels = Levels::new();
        let (mut key, _) = FxBuilder::new(Some(2), levels.clone()).build();
        let (mut bus, mut control) = FxBuilder::new(Some(1), levels.clone()).build();
        key.init(RATE, BLOCK);
        bus.init(RATE, BLOCK);
        let mut peak = FilterSettings::OFF;
        peak.eq[1] = EqBand {
            freq: 1_000.0,
            gain_db: 6.0,
            q: 1.0,
        };
        control.set_filter(peak, 0.0);
        control.set_duck(
            Some(2),
            DuckSettings {
                amount_db: -12.0,
                threshold_db: -30.0,
                attack: 0.01,
                release: 0.1,
            },
        );
        let info = MockInfoBuilder::new().build();
        let dt = 1.0 / f64::from(RATE);
        // Half a second at a time: the key silent, then loud.
        let mut run = |key_amplitude: f32, from: usize| -> Vec<Frame> {
            let n = RATE as usize / 2;
            let mut out = Vec::with_capacity(n);
            let mut keyed = tone(440.0, key_amplitude, from, n);
            let mut ducked = tone(1_000.0, 0.25, from, n);
            for (k, b) in keyed.chunks_mut(BLOCK).zip(ducked.chunks_mut(BLOCK)) {
                key.on_start_processing();
                key.process(k, dt, &info);
                bus.on_start_processing();
                bus.process(b, dt, &info);
                out.extend_from_slice(b);
            }
            out
        };
        let quiet = level_db(&run(0.0, 0));
        assert!(
            (quiet - (to_db(0.25) + 6.0)).abs() < 0.2,
            "the peak band: {quiet}"
        );
        let ducked = level_db(&run(0.5, RATE as usize / 2));
        assert!(
            (ducked - (quiet - 12.0)).abs() < 0.2,
            "ducked by 12 dB under a key at -6 dBFS: {ducked} against {quiet}"
        );
    }
}

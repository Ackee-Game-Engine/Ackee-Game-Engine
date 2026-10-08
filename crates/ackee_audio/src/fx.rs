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

    fn get(&self, bus: u8) -> f32 {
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

/// Changes a track's effect from outside the renderer. The latest change before the renderer's
/// next buffer wins.
pub(crate) struct FxControl {
    filter: CommandWriter<FilterCommand>,
    duck: CommandWriter<DuckCommand>,
    dynamics: CommandWriter<DynamicsCommand>,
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
}

/// Builds the effect: `bus` is the index whose meter it writes (none for a voice's track).
pub(crate) struct FxBuilder {
    pub(crate) bus: Option<u8>,
    pub(crate) levels: Arc<Levels>,
}

impl EffectBuilder for FxBuilder {
    type Handle = FxControl;

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        let (filter, filter_reader) = command_writer_and_reader();
        let (duck, duck_reader) = command_writer_and_reader();
        let (dynamics, dynamics_reader) = command_writer_and_reader();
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
            }),
            FxControl {
                filter,
                duck,
                dynamics,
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
}

/// How fast the meter falls: about 60 dB in a third of a second at 48 kHz.
const METER_RELEASE: f32 = 0.9995;

impl Effect for FxEffect {
    fn init(&mut self, sample_rate: u32, _internal_buffer_size: usize) {
        self.sample_rate = sample_rate;
        self.filters = Some(Filters::new(sample_rate));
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

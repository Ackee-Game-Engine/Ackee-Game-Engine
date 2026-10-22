//! What each node keeps between blocks, and how it fills its outputs.

use ackee_audio::dsp::{
    Compressor, CompressorSettings, EqBand, FilterSettings, Filters, HIGH_PASS_OFF, LOW_PASS_OFF,
};
use ackee_audio::reverb::{Reverb, ReverbSettings};

use crate::{BLOCK, Kind, NoiseColor, ParameterDef, Wave};

/// `sin(2π · phase)` for any phase, by a polynomial on a quarter of the cycle: the same bits on
/// every platform, within a few millionths of the true sine.
pub fn sine(phase: f32) -> f32 {
    let x = phase - phase.floor();
    // sin(2πx) = -sin(2π(x - 1/2)), and t = x - 1/2 is in [-1/2, 1/2).
    let t = x - 0.5;
    let t = if t > 0.25 {
        0.5 - t
    } else if t < -0.25 {
        -0.5 - t
    } else {
        t
    };
    let z = t * std::f32::consts::TAU;
    let z2 = z * z;
    let s = z
        * (1.0
            + z2 * (-1.0 / 6.0
                + z2 * (1.0 / 120.0 + z2 * (-1.0 / 5040.0 + z2 * (1.0 / 362_880.0)))));
    // The series overshoots by a few millionths at the peak: held to the sine's own range, so
    // a peak is exactly the amplitude asked for and never louder.
    -s.clamp(-1.0, 1.0)
}

/// The music's tempo and where it is, for clocks that follow it: `(beats a minute, beats
/// since the music started)` at the moment a block starts, or `None` with no music playing.
///
/// `sample` is how many samples the voice asking has played, at `rate` a second: what a source
/// that keeps no time of its own (an offline render's) works the beat out from. A source that
/// follows a clock elsewhere (the live music's) can ignore it.
pub trait TempoSource: Send + Sync {
    fn now(&self, sample: u64, rate: u32) -> Option<(f64, f64)>;
}

/// A tempo that never changes, at beat `start` when the voice starts and counting on from
/// there: music that was already playing, for an offline render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedTempo {
    pub bpm: f64,
    /// The music's beat at the voice's first sample.
    pub start: f64,
}

impl FixedTempo {
    /// `bpm`, from beat 0 as the voice starts.
    pub fn new(bpm: f64) -> Self {
        Self { bpm, start: 0.0 }
    }
}

impl TempoSource for FixedTempo {
    fn now(&self, sample: u64, rate: u32) -> Option<(f64, f64)> {
        let seconds = sample as f64 / f64::from(rate.max(1));
        Some((self.bpm, self.start + seconds * self.bpm / 60.0))
    }
}

/// What every node is given besides its inputs.
pub(crate) struct Context<'a> {
    pub rate: f32,
    pub params: &'a mut [(f32, f32)],
    pub parameter_defs: &'a [ParameterDef],
    pub fired: &'a mut [bool],
    /// The music's tempo and beat at the block's start.
    pub tempo: Option<(f64, f64)>,
}

/// A seeded generator: SplitMix64.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rng(u64);

impl Rng {
    fn new(seed: u64, stream: u64) -> Self {
        Self(seed ^ stream.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform in [-1, 1).
    fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

/// The band-limiting correction for a step at `t` (PolyBLEP), with `dt` the phase a sample.
fn blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        0.0
    } else if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

fn wave_at(wave: Wave, phase: f32, dt: f32, width: f32) -> f32 {
    match wave {
        Wave::Sine => sine(phase),
        Wave::Saw => (2.0 * phase - 1.0) - blep(phase, dt),
        Wave::Square => {
            let width = width.clamp(0.01, 0.99);
            let mut v = if phase < width { 1.0 } else { -1.0 };
            v += blep(phase, dt);
            let shifted = phase - width;
            v -= blep(shifted - shifted.floor(), dt);
            v
        }
        Wave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
    }
}

/// A grain of the granular player.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Grain {
    /// Where in the sample, in its frames.
    position: f64,
    /// Its age and length, in output samples.
    age: f32,
    length: f32,
    /// Sample frames a output sample.
    step: f64,
}

/// Each node's state.
pub(crate) enum State {
    None,
    Phase {
        phase: f32,
        last_sync: f32,
    },
    Noise {
        rng: Rng,
        pink: [f32; 7],
        brown: f32,
    },
    Sampler {
        position: f64,
        playing: bool,
        last_trigger: f32,
    },
    Granular {
        rng: Rng,
        grains: Vec<Grain>,
        countdown: f32,
    },
    Adsr {
        level: f32,
        /// 0 idle, 1 attack, 2 decay, 3 sustain, 4 release.
        stage: u8,
        last_gate: f32,
    },
    Curve {
        time: f32,
        active: bool,
        last_trigger: f32,
    },
    Filter(Box<Filters>),
    Reverb(Box<Reverb>, ReverbSettings),
    Compressor(Option<Box<Compressor>>),
    Delay {
        line: Vec<f32>,
        write: usize,
    },
    Smooth(f32),
    Clock {
        /// Beats since it started (or the music's beat), and the beat it last ticked on.
        beat: f64,
        ticked: i64,
    },
    Sequencer {
        step: usize,
        last_clock: f32,
        last_reset: f32,
        since: u32,
        interval: u32,
        started: bool,
    },
}

impl State {
    pub fn new(kind: &Kind, rate: u32, seed: u64, index: u64) -> Self {
        match kind {
            Kind::Oscillator(_) | Kind::Wavetable(_) | Kind::Lfo(_) => State::Phase {
                phase: 0.0,
                last_sync: 0.0,
            },
            Kind::Noise(_) => State::Noise {
                rng: Rng::new(seed, index),
                pink: [0.0; 7],
                brown: 0.0,
            },
            Kind::Sampler { autoplay, .. } => State::Sampler {
                position: 0.0,
                playing: *autoplay,
                last_trigger: 0.0,
            },
            Kind::Granular(_) => State::Granular {
                rng: Rng::new(seed, index),
                grains: Vec::new(),
                countdown: 0.0,
            },
            Kind::Adsr => State::Adsr {
                level: 0.0,
                stage: 0,
                last_gate: 0.0,
            },
            Kind::Curve(_) => State::Curve {
                time: 0.0,
                active: false,
                last_trigger: 0.0,
            },
            Kind::Filter { .. } | Kind::Eq => State::Filter(Box::new(Filters::new(rate))),
            Kind::Reverb => State::Reverb(Box::new(Reverb::new(rate)), ReverbSettings::OFF),
            Kind::Compressor => State::Compressor(None),
            Kind::Delay { max_seconds } => State::Delay {
                line: vec![0.0; (max_seconds * rate as f32).ceil() as usize + 2],
                write: 0,
            },
            Kind::Smooth => State::Smooth(0.0),
            Kind::Clock { .. } => State::Clock {
                beat: 0.0,
                ticked: -1,
            },
            Kind::Sequencer(_) => State::Sequencer {
                step: 0,
                last_clock: 0.0,
                last_reset: 0.0,
                since: 0,
                interval: 0,
                started: false,
            },
            _ => State::None,
        }
    }

    /// Fills the node's outputs (`outputs` from its first slot on) for one block.
    pub fn process(
        &mut self,
        kind: &Kind,
        inputs: &[[f32; BLOCK]],
        outputs: &mut [f32],
        context: Context<'_>,
    ) {
        let rate = context.rate;
        let (out, rest) = outputs.split_at_mut(BLOCK);
        match (kind, self) {
            (Kind::Oscillator(wave), State::Phase { phase, last_sync }) => {
                let [freq, amp, width, sync] = [&inputs[0], &inputs[1], &inputs[2], &inputs[3]];
                for i in 0..BLOCK {
                    if sync[i] > 0.5 && *last_sync <= 0.5 {
                        *phase = 0.0;
                    }
                    *last_sync = sync[i];
                    let dt = (freq[i] / rate).clamp(0.0, 0.5);
                    out[i] = wave_at(*wave, *phase, dt, width[i]) * amp[i];
                    *phase += dt;
                    *phase -= phase.floor();
                }
            }
            (Kind::Wavetable(table), State::Phase { phase, .. }) => {
                let n = table.len() as f32;
                for i in 0..BLOCK {
                    let at = *phase * n;
                    let a = at.floor();
                    let t = at - a;
                    let a = a as usize % table.len();
                    let b = (a + 1) % table.len();
                    out[i] = (table[a] + (table[b] - table[a]) * t) * inputs[1][i];
                    *phase += (inputs[0][i] / rate).clamp(0.0, 0.5);
                    *phase -= phase.floor();
                }
            }
            (Kind::Lfo(wave), State::Phase { phase, .. }) => {
                for i in 0..BLOCK {
                    let dt = (inputs[0][i] / rate).max(0.0);
                    out[i] = inputs[2][i] + inputs[1][i] * wave_at(*wave, *phase, 0.0, 0.5);
                    *phase += dt;
                    *phase -= phase.floor();
                }
            }
            (Kind::Noise(color), State::Noise { rng, pink, brown }) => {
                for i in 0..BLOCK {
                    let white = rng.signed();
                    let value = match color {
                        NoiseColor::White => white,
                        NoiseColor::Pink => {
                            // Paul Kellet's filter: -3 dB an octave.
                            pink[0] = 0.99886 * pink[0] + white * 0.055_517_9;
                            pink[1] = 0.99332 * pink[1] + white * 0.075_075_9;
                            pink[2] = 0.96900 * pink[2] + white * 0.153_852;
                            pink[3] = 0.86650 * pink[3] + white * 0.310_485_6;
                            pink[4] = 0.55000 * pink[4] + white * 0.532_952_2;
                            pink[5] = -0.7616 * pink[5] - white * 0.016_898;
                            let sum = pink[0]
                                + pink[1]
                                + pink[2]
                                + pink[3]
                                + pink[4]
                                + pink[5]
                                + pink[6]
                                + white * 0.5362;
                            pink[6] = white * 0.115_926;
                            sum * 0.11
                        }
                        NoiseColor::Brown => {
                            // Integrated white noise, leaking so it stays near zero.
                            *brown = (*brown + white * 0.02) * 0.998;
                            *brown * 3.5
                        }
                    };
                    out[i] = value * inputs[0][i];
                }
            }
            (
                Kind::Sampler {
                    data,
                    loop_start,
                    loop_end,
                    ..
                },
                State::Sampler {
                    position,
                    playing,
                    last_trigger,
                },
            ) => {
                let (playing_out, _) = rest.split_at_mut(BLOCK);
                let Some(data) = data else {
                    out[..BLOCK].fill(0.0);
                    playing_out.fill(0.0);
                    return;
                };
                let frames = data.frames.len() as f64;
                let scale = f64::from(data.rate) / f64::from(rate);
                let looped = loop_end > loop_start;
                let start = f64::from(*loop_start) * f64::from(data.rate);
                let end = (f64::from(*loop_end) * f64::from(data.rate)).min(frames);
                for i in 0..BLOCK {
                    if inputs[1][i] > 0.5 && *last_trigger <= 0.5 {
                        *position = 0.0;
                        *playing = true;
                    }
                    *last_trigger = inputs[1][i];
                    if *playing && frames > 1.0 {
                        let a = position.floor();
                        let t = (*position - a) as f32;
                        let a = a as usize;
                        let x0 = data.frames.get(a).copied().unwrap_or(0.0);
                        let x1 = data.frames.get(a + 1).copied().unwrap_or(0.0);
                        out[i] = (x0 + (x1 - x0) * t) * inputs[2][i];
                        *position += scale * f64::from(inputs[0][i].max(0.0));
                        if looped && *position >= end {
                            *position = start + (*position - end) % (end - start).max(1.0);
                        } else if *position >= frames - 1.0 {
                            *playing = false;
                        }
                    } else {
                        out[i] = 0.0;
                    }
                    playing_out[i] = f32::from(u8::from(*playing));
                }
            }
            (
                Kind::Granular(data),
                State::Granular {
                    rng,
                    grains,
                    countdown,
                },
            ) => {
                let Some(data) = data else {
                    out[..BLOCK].fill(0.0);
                    return;
                };
                let frames = data.frames.len() as f64;
                let scale = f64::from(data.rate) / f64::from(rate);
                for i in 0..BLOCK {
                    let [position, size, density, spread, speed, amp] =
                        [0, 1, 2, 3, 4, 5].map(|k| inputs[k][i]);
                    *countdown -= 1.0;
                    if *countdown <= 0.0 && density > 0.0 {
                        *countdown += rate / density;
                        if grains.len() < 64 {
                            let at = (position + spread * rng.signed()).clamp(0.0, 1.0);
                            grains.push(Grain {
                                position: f64::from(at) * (frames - 1.0).max(0.0),
                                age: 0.0,
                                length: (size.max(0.001) * rate).max(2.0),
                                step: scale * f64::from(speed.max(0.0)),
                            });
                        }
                    }
                    let mut sum = 0.0;
                    for grain in grains.iter_mut() {
                        // A Hann window: a grain rises and falls without a click.
                        let window = 0.5 - 0.5 * sine(grain.age / grain.length + 0.25);
                        let a = grain.position as usize;
                        let x = data.frames.get(a).copied().unwrap_or(0.0);
                        sum += x * window;
                        grain.position += grain.step;
                        grain.age += 1.0;
                    }
                    grains.retain(|g| g.age < g.length);
                    out[i] = sum * amp;
                }
            }
            (
                Kind::Adsr,
                State::Adsr {
                    level,
                    stage,
                    last_gate,
                },
            ) => {
                for i in 0..BLOCK {
                    let [gate, attack, decay, sustain, release] =
                        [0, 1, 2, 3, 4].map(|k| inputs[k][i]);
                    if gate > 0.5 && *last_gate <= 0.5 {
                        *stage = 1;
                    } else if gate <= 0.5 && *last_gate > 0.5 {
                        *stage = 4;
                    }
                    *last_gate = gate;
                    let per = |seconds: f32| 1.0 / (seconds.max(0.0005) * rate);
                    match *stage {
                        1 => {
                            *level += per(attack);
                            if *level >= 1.0 {
                                *level = 1.0;
                                *stage = 2;
                            }
                        }
                        2 => {
                            *level -= per(decay) * (1.0 - sustain);
                            if *level <= sustain {
                                *level = sustain;
                                *stage = 3;
                            }
                        }
                        3 => *level = sustain,
                        4 => {
                            *level -= per(release);
                            if *level <= 0.0 {
                                *level = 0.0;
                                *stage = 0;
                            }
                        }
                        _ => {}
                    }
                    out[i] = *level;
                }
            }
            (
                Kind::Curve(points),
                State::Curve {
                    time,
                    active,
                    last_trigger,
                },
            ) => {
                for i in 0..BLOCK {
                    if inputs[0][i] > 0.5 && *last_trigger <= 0.5 {
                        *time = 0.0;
                        *active = true;
                    }
                    *last_trigger = inputs[0][i];
                    out[i] = match (points.first(), points.last()) {
                        (Some(first), Some(last)) if *active => {
                            if *time <= first.0 {
                                first.1
                            } else if *time >= last.0 {
                                last.1
                            } else {
                                let k = points.partition_point(|p| p.0 <= *time).max(1);
                                let (a, b) = (points[k - 1], points[k]);
                                let t = (*time - a.0) / (b.0 - a.0).max(1e-9);
                                a.1 + (b.1 - a.1) * t
                            }
                        }
                        // Before its first trigger it rests where it ends.
                        (_, Some(last)) => last.1,
                        _ => 0.0,
                    };
                    if *active {
                        *time += 1.0 / rate;
                    }
                }
            }
            (Kind::Filter { high_pass }, State::Filter(filters)) => {
                // The cutoff at the block's start: Phase 40's filters recompute their
                // coefficients in steps of their own anyway.
                let cutoff = inputs[1][0].clamp(HIGH_PASS_OFF, LOW_PASS_OFF);
                let settings = if *high_pass {
                    FilterSettings::high_pass(cutoff)
                } else {
                    FilterSettings::low_pass(cutoff)
                };
                if filters.target() != settings {
                    filters.set(settings, BLOCK as f32 / rate);
                }
                for i in 0..BLOCK {
                    out[i] = filters.frame([inputs[0][i]; 2])[0];
                }
            }
            (Kind::Eq, State::Filter(filters)) => {
                let mut settings = FilterSettings::OFF;
                settings.eq[1] = EqBand {
                    freq: inputs[1][0].clamp(20.0, 20_000.0),
                    gain_db: inputs[2][0].clamp(-24.0, 24.0),
                    q: inputs[3][0].clamp(0.1, 10.0),
                };
                if filters.target() != settings {
                    filters.set(settings, BLOCK as f32 / rate);
                }
                for i in 0..BLOCK {
                    out[i] = filters.frame([inputs[0][i]; 2])[0];
                }
            }
            (Kind::Reverb, State::Reverb(reverb, current)) => {
                let settings =
                    ReverbSettings::with_decay(inputs[1][0], inputs[2][0], inputs[3][0], 0.0);
                if settings != *current {
                    reverb.set(settings, BLOCK as f32 / rate);
                    *current = settings;
                }
                for i in 0..BLOCK {
                    out[i] = reverb.frame([inputs[0][i]; 2])[0];
                }
            }
            (Kind::Compressor, State::Compressor(compressor)) => {
                // Its threshold and ratio as the voice starts.
                let compressor = compressor.get_or_insert_with(|| {
                    Box::new(Compressor::new(
                        CompressorSettings {
                            threshold_db: inputs[1][0],
                            ratio: inputs[2][0].max(1.0),
                            ..Default::default()
                        },
                        rate as u32,
                    ))
                });
                for i in 0..BLOCK {
                    out[i] = compressor.frame([inputs[0][i]; 2])[0];
                }
            }
            (Kind::Delay { .. }, State::Delay { line, write }) => {
                let len = line.len();
                for i in 0..BLOCK {
                    let [input, time, feedback, mix] = [0, 1, 2, 3].map(|k| inputs[k][i]);
                    let delay = (time.max(0.0) * rate).clamp(1.0, (len - 2) as f32);
                    let read = *write as f32 + len as f32 - delay;
                    let a = read.floor();
                    let t = read - a;
                    let a = a as usize % len;
                    let b = (a + 1) % len;
                    let echo = line[a] + (line[b] - line[a]) * t;
                    line[*write] = input + echo * feedback.clamp(0.0, 0.98);
                    *write = (*write + 1) % len;
                    out[i] = input * (1.0 - mix) + echo * mix;
                }
            }
            (Kind::Smooth, State::Smooth(value)) => {
                for i in 0..BLOCK {
                    let k = 1.0 / (inputs[1][i].max(0.0) * rate + 1.0);
                    *value += (inputs[0][i] - *value) * k;
                    out[i] = *value;
                }
            }
            (Kind::Clock { music }, State::Clock { beat, ticked }) => {
                let (beat_out, _) = rest.split_at_mut(BLOCK);
                // Following the music, it takes the music's tempo and beat at each block.
                let (bpm_now, beat_now) = match (*music, context.tempo) {
                    (true, Some((bpm, beat))) => (bpm, Some(beat)),
                    _ => (f64::from(inputs[0][0]), None),
                };
                if let Some(at) = beat_now {
                    *beat = at;
                }
                let per_sample = bpm_now.max(0.0) / 60.0 / f64::from(rate);
                for i in 0..BLOCK {
                    let division = f64::from(inputs[1][i].max(0.0001));
                    let tick = (*beat * division).floor() as i64;
                    out[i] = if tick != *ticked {
                        *ticked = tick;
                        1.0
                    } else {
                        0.0
                    };
                    beat_out[i] = *beat as f32;
                    *beat += per_sample;
                }
            }
            (
                Kind::Sequencer(steps),
                State::Sequencer {
                    step,
                    last_clock,
                    last_reset,
                    since,
                    interval,
                    started,
                },
            ) => {
                let (gate_out, _) = rest.split_at_mut(BLOCK);
                for i in 0..BLOCK {
                    if inputs[1][i] > 0.5 && *last_reset <= 0.5 {
                        *step = 0;
                        *started = false;
                    }
                    *last_reset = inputs[1][i];
                    if inputs[0][i] > 0.5 && *last_clock <= 0.5 {
                        if *started {
                            *step = (*step + 1) % steps.len();
                            *interval = *since;
                        }
                        *started = true;
                        *since = 0;
                    }
                    *last_clock = inputs[0][i];
                    let value = steps[*step];
                    out[i] = value;
                    let held = *interval == 0 || *since < (*interval).div_ceil(2);
                    gate_out[i] = f32::from(u8::from(*started && value != 0.0 && held));
                    *since = since.saturating_add(1);
                }
            }
            (Kind::Parameter(index), _) => {
                let (now, target) = &mut context.params[*index];
                let smoothing = context.parameter_defs[*index].smoothing;
                if smoothing <= 0.0 {
                    *now = *target;
                    out[..BLOCK].fill(*now);
                } else {
                    let k = 1.0 / (smoothing * rate + 1.0);
                    for value in out.iter_mut().take(BLOCK) {
                        *now += (*target - *now) * k;
                        *value = *now;
                    }
                }
            }
            (Kind::Trigger(index), _) => {
                out[..BLOCK].fill(0.0);
                if context.fired[*index] {
                    out[0] = 1.0;
                }
            }
            (Kind::Mixer, _) => {
                for i in 0..BLOCK {
                    out[i] = inputs[0][i] * inputs[1][i]
                        + inputs[2][i] * inputs[3][i]
                        + inputs[4][i] * inputs[5][i]
                        + inputs[6][i] * inputs[7][i];
                }
            }
            (Kind::Add, _) => {
                for i in 0..BLOCK {
                    out[i] = inputs[0][i] + inputs[1][i];
                }
            }
            (Kind::Multiply, _) => {
                for i in 0..BLOCK {
                    out[i] = inputs[0][i] * inputs[1][i];
                }
            }
            (Kind::MapRange, _) => {
                for i in 0..BLOCK {
                    let [x, in_low, in_high, out_low, out_high] =
                        [0, 1, 2, 3, 4].map(|k| inputs[k][i]);
                    let span = in_high - in_low;
                    let t = if span == 0.0 {
                        0.0
                    } else {
                        ((x - in_low) / span).clamp(0.0, 1.0)
                    };
                    out[i] = out_low + (out_high - out_low) * t;
                }
            }
            (Kind::Semitones, _) => {
                // `libm`'s power of two rather than the platform's, so it is the same bits
                // everywhere (see the crate's determinism notes).
                for i in 0..BLOCK {
                    out[i] = libm::exp2f(inputs[0][i] / 12.0);
                }
            }
            _ => out[..BLOCK].fill(0.0),
        }
    }
}

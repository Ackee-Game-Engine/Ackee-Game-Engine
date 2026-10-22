//! Filters, EQ and dynamics for buses and voices (Phase 40a), in plain Rust.
//!
//! Like the [`reverb`](crate::reverb), these are ours rather than kira's so they can be measured
//! without a device and give the same bytes whatever the buffer size: every parameter eases per
//! sample and the filter coefficients are worked out again every [`COEFFICIENT_BLOCK`] samples
//! counted across buffers, never once a buffer. A chain whose settings are and stay neutral
//! returns at once and leaves the signal untouched, so a bus or a voice with no filter costs
//! nothing.
//!
//! The same bytes on every platform, too: the sines, cosines, logarithms and powers here are
//! `libm`'s, written from the four operations IEEE 754 rounds the same way everywhere, rather
//! than the platform's maths library, which rounds its own way (a synth's offline render is
//! hashed for the report, Phase 64).
//!
//! # Filters
//!
//! The filters are RBJ's cookbook biquads in transposed direct form II: a 12 dB-an-octave
//! Butterworth low-pass and high-pass (3 dB down at the cutoff), and three EQ bands, a low
//! shelf, a peak and a high shelf. Cutoffs ease on a logarithmic scale, so a sweep from 20 kHz to
//! 500 Hz takes as long in each octave, and gains in decibels.
//!
//! # Dynamics
//!
//! [`Compressor`] is a feed-forward compressor on the louder channel, with a soft knee and an
//! envelope in decibels. [`Limiter`] never lets a sample past its ceiling: its gain falls at once
//! to whatever the sample needs and recovers over its release. [`Ducker`] lowers a bus while
//! another (the key) is louder than a threshold: dialogue ducking music.

use std::f64::consts::PI;

/// How many samples a set of filter coefficients is kept for while a cutoff or a gain eases.
pub const COEFFICIENT_BLOCK: usize = 32;
/// A low-pass at or above this is off.
pub const LOW_PASS_OFF: f32 = 20_000.0;
/// A high-pass at or below this is off.
pub const HIGH_PASS_OFF: f32 = 10.0;
/// Anything smaller than this left in a filter's state is made zero.
const FLUSH: f32 = 1.0e-20;

/// One band of EQ: a frequency, a gain in decibels (0 is flat) and a width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqBand {
    pub freq: f32,
    pub gain_db: f32,
    /// The band's Q: 0.707 is broad, 4 narrow. Shelves use it as their slope.
    pub q: f32,
}

impl EqBand {
    /// A flat band at `freq`.
    pub const fn flat(freq: f32) -> Self {
        Self {
            freq,
            gain_db: 0.0,
            q: std::f32::consts::FRAC_1_SQRT_2,
        }
    }
}

/// What a bus's or a voice's filters do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterSettings {
    /// The low-pass's cutoff in Hz; [`LOW_PASS_OFF`] and above is off.
    pub low_pass: f32,
    /// The high-pass's cutoff in Hz; [`HIGH_PASS_OFF`] and below is off.
    pub high_pass: f32,
    /// A low shelf, a peak and a high shelf.
    pub eq: [EqBand; 3],
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self::OFF
    }
}

impl FilterSettings {
    /// No filtering at all.
    pub const OFF: Self = Self {
        low_pass: LOW_PASS_OFF,
        high_pass: 0.0,
        eq: [
            EqBand::flat(200.0),
            EqBand::flat(1_000.0),
            EqBand::flat(5_000.0),
        ],
    };

    /// Only a low-pass at `hz`.
    pub fn low_pass(hz: f32) -> Self {
        Self {
            low_pass: hz,
            ..Self::OFF
        }
        .clamped()
    }

    /// Only a high-pass at `hz`.
    pub fn high_pass(hz: f32) -> Self {
        Self {
            high_pass: hz,
            ..Self::OFF
        }
        .clamped()
    }

    /// Every number in its range; one that is not a number reads as off (or flat).
    pub fn clamped(self) -> Self {
        let pick = |value: f32, fallback: f32, min: f32, max: f32| {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            }
        };
        let band = |band: EqBand, fallback: EqBand| EqBand {
            freq: pick(band.freq, fallback.freq, 20.0, 20_000.0),
            gain_db: pick(band.gain_db, 0.0, -24.0, 24.0),
            q: pick(band.q, fallback.q, 0.1, 10.0),
        };
        let off = Self::OFF;
        Self {
            low_pass: pick(self.low_pass, LOW_PASS_OFF, 20.0, LOW_PASS_OFF),
            high_pass: pick(self.high_pass, 0.0, 0.0, 20_000.0),
            eq: [
                band(self.eq[0], off.eq[0]),
                band(self.eq[1], off.eq[1]),
                band(self.eq[2], off.eq[2]),
            ],
        }
    }

    fn low_pass_on(&self) -> bool {
        self.low_pass < LOW_PASS_OFF
    }

    fn high_pass_on(&self) -> bool {
        self.high_pass > HIGH_PASS_OFF
    }

    /// Whether these settings leave a signal as it is.
    pub fn is_off(&self) -> bool {
        !self.low_pass_on() && !self.high_pass_on() && self.eq.iter().all(|b| b.gain_db == 0.0)
    }

    /// The settings `t` of the way from `self` to `other`: cutoffs and EQ frequencies on a
    /// logarithmic scale, gains in decibels. An off filter blends as if it sat at the edge of
    /// the audible range, so blending towards one sweeps it away rather than snapping.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        if t >= 1.0 {
            return other;
        }
        if t <= 0.0 {
            return self;
        }
        let log = |a: f32, b: f32| {
            let (a, b) = (libm::logf(a.max(1.0)), libm::logf(b.max(1.0)));
            libm::expf(a + (b - a) * t)
        };
        let lin = |a: f32, b: f32| a + (b - a) * t;
        let high = |hz: f32| hz.max(HIGH_PASS_OFF);
        let mut eq = self.eq;
        for (band, to) in eq.iter_mut().zip(other.eq) {
            *band = EqBand {
                freq: log(band.freq, to.freq),
                gain_db: lin(band.gain_db, to.gain_db),
                q: lin(band.q, to.q),
            };
        }
        let high_pass = log(high(self.high_pass), high(other.high_pass));
        let low_pass = log(self.low_pass, other.low_pass);
        Self {
            low_pass: if low_pass >= LOW_PASS_OFF * 0.9999 {
                LOW_PASS_OFF
            } else {
                low_pass
            },
            high_pass: if high_pass <= HIGH_PASS_OFF * 1.0001 {
                0.0
            } else {
                high_pass
            },
            eq,
        }
    }
}

/// The kinds of biquad.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    LowPass,
    HighPass,
    Peak(f64),
    LowShelf(f64),
    HighShelf(f64),
}

/// A stereo biquad in transposed direct form II.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    /// Per channel, the two state values.
    z: [[f32; 2]; 2],
}

impl Biquad {
    /// RBJ's coefficients for `kind` at `freq` Hz with `q`.
    fn design(&mut self, kind: Kind, freq: f32, q: f32, sample_rate: f64) {
        let nyquist = sample_rate * 0.5;
        let freq = f64::from(freq).clamp(1.0, nyquist * 0.99);
        let q = f64::from(q).max(0.05);
        let w = 2.0 * PI * freq / sample_rate;
        let (sin, cos) = (libm::sin(w), libm::cos(w));
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            Kind::LowPass => {
                let b1 = 1.0 - cos;
                (b1 / 2.0, b1, b1 / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            Kind::HighPass => {
                let b1 = -(1.0 + cos);
                (
                    -b1 / 2.0,
                    b1,
                    -b1 / 2.0,
                    1.0 + alpha,
                    -2.0 * cos,
                    1.0 - alpha,
                )
            }
            Kind::Peak(gain_db) => {
                let a = libm::pow(10.0, gain_db / 40.0);
                (
                    1.0 + alpha * a,
                    -2.0 * cos,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cos,
                    1.0 - alpha / a,
                )
            }
            Kind::LowShelf(gain_db) => {
                let a = libm::pow(10.0, gain_db / 40.0);
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - s),
                    (a + 1.0) + (a - 1.0) * cos + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - s,
                )
            }
            Kind::HighShelf(gain_db) => {
                let a = libm::pow(10.0, gain_db / 40.0);
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - s),
                    (a + 1.0) - (a - 1.0) * cos + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - s,
                )
            }
        };
        self.b = [(b0 / a0) as f32, (b1 / a0) as f32, (b2 / a0) as f32];
        self.a = [(a1 / a0) as f32, (a2 / a0) as f32];
    }

    fn sample(&mut self, channel: usize, x: f32) -> f32 {
        let z = &mut self.z[channel];
        let y = self.b[0] * x + z[0];
        z[0] = self.b[1] * x - self.a[0] * y + z[1];
        z[1] = self.b[2] * x - self.a[1] * y;
        if z[0].abs() < FLUSH {
            z[0] = 0.0;
        }
        if z[1].abs() < FLUSH {
            z[1] = 0.0;
        }
        y
    }

    fn clear(&mut self) {
        self.z = [[0.0; 2]; 2];
    }
}

/// Settings easing from where they were towards a target, a sample at a time.
#[derive(Debug, Clone, Copy)]
struct Ease<T> {
    from: T,
    to: T,
    /// Samples into the ease, and its length.
    at: u64,
    length: u64,
}

impl<T: Copy> Ease<T> {
    fn new(value: T) -> Self {
        Self {
            from: value,
            to: value,
            at: 0,
            length: 0,
        }
    }

    fn done(&self) -> bool {
        self.at >= self.length
    }

    /// How far along, 0 to 1.
    fn t(&self) -> f32 {
        if self.length == 0 {
            1.0
        } else {
            (self.at as f64 / self.length as f64).min(1.0) as f32
        }
    }

    fn step(&mut self, samples: u64) {
        self.at = (self.at + samples).min(self.length);
    }
}

/// The filter chain of a bus or a voice: a high-pass, the three EQ bands and a low-pass.
#[derive(Debug, Clone)]
pub struct Filters {
    sample_rate: f64,
    ease: Ease<FilterSettings>,
    /// The settings the coefficients were last worked out for.
    current: FilterSettings,
    high: Biquad,
    bands: [Biquad; 3],
    low: Biquad,
    /// Samples until the coefficients are worked out again while easing.
    countdown: usize,
}

impl Filters {
    pub fn new(sample_rate: u32) -> Self {
        let mut filters = Self {
            sample_rate: f64::from(sample_rate.max(1)),
            ease: Ease::new(FilterSettings::OFF),
            current: FilterSettings::OFF,
            high: Biquad::default(),
            bands: [Biquad::default(); 3],
            low: Biquad::default(),
            countdown: 0,
        };
        filters.design(FilterSettings::OFF);
        filters
    }

    /// Heads for `settings` over `seconds` (at once for 0).
    pub fn set(&mut self, settings: FilterSettings, seconds: f32) {
        let settings = settings.clamped();
        let now = self.settings_now();
        let length = if seconds.is_finite() && seconds > 0.0 {
            (f64::from(seconds) * self.sample_rate).round() as u64
        } else {
            0
        };
        self.ease = Ease {
            from: now,
            to: settings,
            at: 0,
            length,
        };
        self.countdown = 0;
        if length == 0 {
            self.design(settings);
        }
    }

    /// Where the settings are now, part way through any ease.
    pub fn settings_now(&self) -> FilterSettings {
        if self.ease.done() {
            self.ease.to
        } else {
            self.ease.from.lerp(self.ease.to, self.ease.t())
        }
    }

    /// The settings being eased towards.
    pub fn target(&self) -> FilterSettings {
        self.ease.to
    }

    /// Whether this chain leaves the signal as it is and will go on doing so.
    pub fn is_idle(&self) -> bool {
        self.ease.done() && self.ease.to.is_off()
    }

    fn design(&mut self, settings: FilterSettings) {
        let rate = self.sample_rate;
        self.high.design(
            Kind::HighPass,
            settings.high_pass.max(HIGH_PASS_OFF),
            std::f32::consts::FRAC_1_SQRT_2,
            rate,
        );
        let kinds = [Kind::LowShelf, Kind::Peak, Kind::HighShelf];
        for ((biquad, band), kind) in self.bands.iter_mut().zip(settings.eq).zip(kinds) {
            biquad.design(kind(f64::from(band.gain_db)), band.freq, band.q, rate);
        }
        self.low.design(
            Kind::LowPass,
            settings.low_pass,
            std::f32::consts::FRAC_1_SQRT_2,
            rate,
        );
        self.current = settings;
    }

    /// Filters one stereo frame.
    pub fn frame(&mut self, [mut left, mut right]: [f32; 2]) -> [f32; 2] {
        if !self.ease.done() {
            if self.countdown == 0 {
                self.design(self.settings_now());
                self.countdown = COEFFICIENT_BLOCK;
            }
            self.countdown -= 1;
            self.ease.step(1);
            if self.ease.done() {
                self.design(self.ease.to);
            }
        }
        let settings = self.current;
        if settings.high_pass_on() {
            left = self.high.sample(0, left);
            right = self.high.sample(1, right);
        }
        for (biquad, band) in self.bands.iter_mut().zip(settings.eq) {
            if band.gain_db != 0.0 {
                left = biquad.sample(0, left);
                right = biquad.sample(1, right);
            }
        }
        if settings.low_pass_on() {
            left = self.low.sample(0, left);
            right = self.low.sample(1, right);
        }
        [left, right]
    }

    /// Filters frames in place. An idle chain returns at once.
    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        if self.is_idle() {
            self.settle();
            return;
        }
        for frame in frames {
            *frame = self.frame(*frame);
        }
    }

    /// Forgets the state of filters that are off, so turning one on again starts from silence.
    pub fn settle(&mut self) {
        self.high.clear();
        self.low.clear();
        for band in &mut self.bands {
            band.clear();
        }
    }
}

/// Decibels from a linear gain, with silence at -200 dB.
pub fn to_db(gain: f32) -> f32 {
    if gain <= 1.0e-10 {
        -200.0
    } else {
        20.0 * libm::log10f(gain)
    }
}

/// A linear gain from decibels.
pub fn from_db(db: f32) -> f32 {
    libm::powf(10.0, db / 20.0)
}

/// The one-pole coefficient that gets 63% of the way in `seconds`.
fn coefficient(seconds: f32, sample_rate: f64) -> f32 {
    if seconds <= 0.0 {
        0.0
    } else {
        libm::exp(-1.0 / (f64::from(seconds) * sample_rate)) as f32
    }
}

/// A compressor's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompressorSettings {
    /// Where it starts compressing, in dBFS.
    pub threshold_db: f32,
    /// How many decibels in for one out above the threshold.
    pub ratio: f32,
    /// The width of the soft knee in decibels (0 is a hard knee).
    pub knee_db: f32,
    /// Seconds to clamp down and to let go.
    pub attack: f32,
    pub release: f32,
    /// Gain added after compressing, in decibels.
    pub makeup_db: f32,
}

impl Default for CompressorSettings {
    fn default() -> Self {
        Self {
            threshold_db: -18.0,
            ratio: 4.0,
            knee_db: 6.0,
            attack: 0.01,
            release: 0.2,
            makeup_db: 0.0,
        }
    }
}

impl CompressorSettings {
    /// The gain change in decibels (0 or less) for an input level in decibels.
    pub fn gain_db(&self, level_db: f32) -> f32 {
        let ratio = self.ratio.max(1.0);
        let over = level_db - self.threshold_db;
        let knee = self.knee_db.max(0.0);
        let out = if 2.0 * over < -knee {
            level_db
        } else if knee > 0.0 && 2.0 * over.abs() <= knee {
            let into = over + knee / 2.0;
            level_db + (1.0 / ratio - 1.0) * (into * into) / (2.0 * knee)
        } else {
            self.threshold_db + over / ratio
        };
        out - level_db
    }
}

/// A feed-forward compressor on the louder of two channels.
#[derive(Debug, Clone)]
pub struct Compressor {
    pub settings: CompressorSettings,
    sample_rate: f64,
    /// The gain reduction now, in decibels (0 or less).
    reduction_db: f32,
}

impl Compressor {
    pub fn new(settings: CompressorSettings, sample_rate: u32) -> Self {
        Self {
            settings,
            sample_rate: f64::from(sample_rate.max(1)),
            reduction_db: 0.0,
        }
    }

    /// The gain reduction now, in decibels.
    pub fn reduction_db(&self) -> f32 {
        self.reduction_db
    }

    pub fn frame(&mut self, [left, right]: [f32; 2]) -> [f32; 2] {
        let level = to_db(left.abs().max(right.abs()));
        let target = self.settings.gain_db(level);
        let k = if target < self.reduction_db {
            coefficient(self.settings.attack, self.sample_rate)
        } else {
            coefficient(self.settings.release, self.sample_rate)
        };
        self.reduction_db = target + (self.reduction_db - target) * k;
        let gain = from_db(self.reduction_db + self.settings.makeup_db);
        [left * gain, right * gain]
    }
}

/// A peak limiter: no sample leaves louder than the ceiling.
#[derive(Debug, Clone)]
pub struct Limiter {
    /// The loudest a sample may be, linear.
    pub ceiling: f32,
    release: f32,
    gain: f32,
}

impl Limiter {
    /// A limiter at `ceiling_db` dBFS that recovers over `release` seconds.
    pub fn new(ceiling_db: f32, release: f32, sample_rate: u32) -> Self {
        Self {
            ceiling: from_db(ceiling_db.min(0.0)),
            release: coefficient(release, f64::from(sample_rate.max(1))),
            gain: 1.0,
        }
    }

    pub fn frame(&mut self, [left, right]: [f32; 2]) -> [f32; 2] {
        // Recover towards unity, then fall at once to whatever this sample needs.
        self.gain = 1.0 + (self.gain - 1.0) * self.release;
        let peak = left.abs().max(right.abs());
        if peak * self.gain > self.ceiling {
            self.gain = self.ceiling / peak;
        }
        let clamp = |x: f32| (x * self.gain).clamp(-self.ceiling, self.ceiling);
        [clamp(left), clamp(right)]
    }

    /// The gain now, linear.
    pub fn gain(&self) -> f32 {
        self.gain
    }
}

/// How one bus ducks under another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DuckSettings {
    /// How far the bus goes down when the key is loud, in decibels (negative).
    pub amount_db: f32,
    /// The key's level, in dBFS, above which ducking starts; it is full 6 dB above.
    pub threshold_db: f32,
    /// Seconds to go down and to come back.
    pub attack: f32,
    pub release: f32,
}

impl Default for DuckSettings {
    fn default() -> Self {
        Self {
            amount_db: -12.0,
            threshold_db: -40.0,
            attack: 0.05,
            release: 0.6,
        }
    }
}

impl DuckSettings {
    /// How far down (decibels, 0 or less) a key at `key_db` asks for.
    pub fn target_db(&self, key_db: f32) -> f32 {
        let over = ((key_db - self.threshold_db) / 6.0).clamp(0.0, 1.0);
        self.amount_db.min(0.0) * over
    }
}

/// Sidechain ducking: a gain that follows a key's level.
#[derive(Debug, Clone)]
pub struct Ducker {
    pub settings: DuckSettings,
    sample_rate: f64,
    gain_db: f32,
}

impl Ducker {
    pub fn new(settings: DuckSettings, sample_rate: u32) -> Self {
        Self {
            settings,
            sample_rate: f64::from(sample_rate.max(1)),
            gain_db: 0.0,
        }
    }

    /// The gain now, in decibels (0 or less).
    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// Moves one sample towards what a key at `key_db` asks for, and gives the gain (linear).
    pub fn step(&mut self, key_db: f32) -> f32 {
        let target = self.settings.target_db(key_db);
        let k = if target < self.gain_db {
            coefficient(self.settings.attack, self.sample_rate)
        } else {
            coefficient(self.settings.release, self.sample_rate)
        };
        self.gain_db = target + (self.gain_db - target) * k;
        if self.gain_db > -1.0e-4 {
            self.gain_db = 0.0;
        }
        from_db(self.gain_db)
    }

    /// Whether it is at unity and a quiet key keeps it there.
    pub fn is_idle(&self) -> bool {
        self.gain_db == 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// The level in decibels of a sine at `freq` after `filters`, measured after it settles.
    fn response_db(settings: FilterSettings, freq: f32) -> f32 {
        let mut filters = Filters::new(RATE);
        filters.set(settings, 0.0);
        let n = RATE as usize / 2;
        let mut frames: Vec<[f32; 2]> = (0..n)
            .map(|i| {
                let x = (2.0 * std::f32::consts::PI * freq * i as f32 / RATE as f32).sin();
                [x, x]
            })
            .collect();
        filters.process(&mut frames);
        let tail = &frames[n / 2..];
        let rms = (tail.iter().map(|f| f[0] * f[0]).sum::<f32>() / tail.len() as f32).sqrt();
        to_db(rms * std::f32::consts::SQRT_2)
    }

    #[test]
    fn a_low_pass_measures_its_attenuation_above_the_cutoff() {
        let lp = FilterSettings::low_pass(1_000.0);
        assert!(response_db(lp, 100.0).abs() < 0.1, "the passband is flat");
        let at_cutoff = response_db(lp, 1_000.0);
        assert!(
            (at_cutoff + 3.0).abs() < 0.2,
            "3 dB down at the cutoff: {at_cutoff}"
        );
        // A second-order Butterworth through the bilinear transform:
        // |H|^2 = 1 / (1 + (tan(pi f / fs) / tan(pi fc / fs))^4), about 12 dB an octave.
        let warp = |f: f32| (std::f32::consts::PI * f / RATE as f32).tan();
        for octave in [1.0f32, 2.0, 3.0] {
            let f = 1_000.0 * 2f32.powf(octave);
            let expected = -10.0 * (1.0 + (warp(f) / warp(1_000.0)).powi(4)).log10();
            let measured = response_db(lp, f);
            assert!(
                (measured - expected).abs() < 0.6,
                "{f} Hz: {measured} dB, expected {expected}"
            );
        }
    }

    #[test]
    fn a_high_pass_and_eq_do_what_they_say() {
        let hp = FilterSettings::high_pass(500.0);
        assert!(response_db(hp, 5_000.0).abs() < 0.1);
        assert!(response_db(hp, 125.0) < -23.0);
        let mut peak = FilterSettings::OFF;
        peak.eq[1] = EqBand {
            freq: 2_000.0,
            gain_db: 6.0,
            q: 1.0,
        };
        let at = response_db(peak, 2_000.0);
        assert!((at - 6.0).abs() < 0.1, "{at}");
        assert!(response_db(peak, 100.0).abs() < 0.2);
    }

    #[test]
    fn off_filters_leave_the_signal_alone_and_cost_nothing() {
        let mut filters = Filters::new(RATE);
        assert!(filters.is_idle());
        let mut frames = vec![[0.25f32, -0.5]; 64];
        filters.process(&mut frames);
        assert!(frames.iter().all(|f| *f == [0.25, -0.5]));
    }

    #[test]
    fn an_eased_sweep_gives_the_same_bytes_in_blocks_of_any_size() {
        let input: Vec<[f32; 2]> = (0..9_000)
            .map(|i| {
                let x = ((i * 7919) % 2000) as f32 / 1000.0 - 1.0;
                [x, -x]
            })
            .collect();
        let run = |block: usize| {
            let mut filters = Filters::new(RATE);
            filters.set(FilterSettings::low_pass(400.0), 0.1);
            let mut frames = input.clone();
            for chunk in frames.chunks_mut(block) {
                filters.process(chunk);
            }
            frames
        };
        let whole = run(9_000);
        for block in [1, 64, 441, 512] {
            assert_eq!(run(block), whole, "block {block}");
        }
    }

    #[test]
    fn the_limiter_holds_its_ceiling_and_the_compressor_its_ratio() {
        let mut limiter = Limiter::new(-1.0, 0.05, RATE);
        let ceiling = from_db(-1.0);
        for i in 0..4_800 {
            let x = 2.0 * (i as f32 * 0.05).sin();
            let [l, r] = limiter.frame([x, x * 0.5]);
            assert!(l.abs() <= ceiling + 1e-6 && r.abs() <= ceiling + 1e-6);
        }
        let settings = CompressorSettings {
            threshold_db: -20.0,
            ratio: 4.0,
            knee_db: 0.0,
            ..Default::default()
        };
        assert_eq!(settings.gain_db(-30.0), 0.0);
        assert!(
            (settings.gain_db(-8.0) + 9.0).abs() < 1e-4,
            "12 over -> 3 over"
        );
        let mut compressor = Compressor::new(settings, RATE);
        for _ in 0..RATE {
            compressor.frame([from_db(-8.0), 0.0]);
        }
        assert!((compressor.reduction_db() + 9.0).abs() < 0.01);
    }

    #[test]
    fn a_loud_key_ducks_and_a_quiet_one_lets_go() {
        let settings = DuckSettings {
            amount_db: -12.0,
            threshold_db: -30.0,
            attack: 0.01,
            release: 0.1,
        };
        let mut ducker = Ducker::new(settings, RATE);
        for _ in 0..RATE / 5 {
            ducker.step(-10.0);
        }
        assert!((ducker.gain_db() + 12.0).abs() < 0.01);
        for _ in 0..RATE * 2 {
            ducker.step(-60.0);
        }
        assert!(ducker.is_idle());
    }

    #[test]
    fn filter_settings_blend_on_a_log_scale() {
        let half = FilterSettings::OFF.lerp(FilterSettings::low_pass(200.0), 0.5);
        let expected = (LOW_PASS_OFF * 200.0).sqrt();
        assert!((half.low_pass - expected).abs() < 1.0, "{}", half.low_pass);
        let back = FilterSettings::high_pass(400.0).lerp(FilterSettings::OFF, 1.0);
        assert!(back.is_off());
    }
}

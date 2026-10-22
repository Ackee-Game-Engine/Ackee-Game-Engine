//! Reverb on a bus: a Freeverb in plain Rust, the presets a map asks for, and the effect that
//! puts one on each of kira's tracks.
//!
//! # The algorithm
//!
//! Jezar's Freeverb, as kira's own reverb is: the input summed to mono, delayed by the
//! pre-delay, fed to eight parallel comb filters per channel (each with a one-pole low-pass in
//! its feedback, which is the damping) and then through four all-pass filters in series. The
//! right channel's delays are the left's plus 23 samples, which is where the width comes from.
//! The delays are Freeverb's at 44.1 kHz, scaled to the device's rate.
//!
//! The parameters mean what kira's do, so a number written for kira's reverb sounds the same
//! here: `mix` crossfades dry and wet at equal power, `feedback` is the combs' gain (the decay)
//! and `damping` the low-pass's coefficient (how fast the highs die). `pre_delay` is ours.
//!
//! # Why not kira's
//!
//! Three things kira's reverb does not do: it cannot be tested apart from a running mixer, it
//! eases its parameters once per buffer (so the output depends on the device's buffer size),
//! and it costs its full price with the mix at zero. This one eases per sample, so the same
//! input gives the same bytes in blocks of any size; it is plain arithmetic in a fixed order,
//! so the same bytes on every run; and a reverb whose mix is and stays at zero returns at once
//! and leaves the dry signal untouched, so four buses with no reverb cost nothing.
//!
//! # Denormals
//!
//! A decaying tail passes through the subnormal range on its way to zero, and on most CPUs a
//! subnormal is a hundred times slower to multiply. Every value written back into a delay line
//! is flushed to zero below [`FLUSH`], so a tail ends in zeros rather than in a slow crawl.

use kira::Frame;
use kira::command::{CommandReader, CommandWriter, command_writer_and_reader};
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;

/// The rate Freeverb's delays were tuned at.
const REFERENCE_RATE: f32 = 44_100.0;
/// The comb delays at [`REFERENCE_RATE`], in samples.
const COMB_TUNING: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
/// The all-pass delays at [`REFERENCE_RATE`], in samples.
const ALLPASS_TUNING: [usize; 4] = [556, 441, 341, 225];
/// How much longer the right channel's delays are, in samples at the reference rate.
const STEREO_SPREAD: usize = 23;
/// The input gain into the combs (Freeverb's `fixedgain`, kira's `GAIN`).
const INPUT_GAIN: f32 = 0.015;
/// The all-pass filters' feedback.
const ALLPASS_FEEDBACK: f32 = 0.5;
/// Anything smaller than this written into a delay line is written as zero.
pub const FLUSH: f32 = 1.0e-15;
/// The most feedback a comb is given: at 1.0 a tail never ends and above it grows.
pub const MAX_FEEDBACK: f32 = 0.98;
/// The longest pre-delay, in seconds.
pub const MAX_PRE_DELAY: f32 = 0.25;

/// The mean comb delay in seconds, which the decay time is worked out from.
fn mean_comb_seconds() -> f32 {
    COMB_TUNING.iter().sum::<usize>() as f32 / COMB_TUNING.len() as f32 / REFERENCE_RATE
}

/// A bus's reverb: how much of it, how long it rings, how dull its tail is and how late it
/// starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbSettings {
    /// Dry to wet, 0 to 1, crossfaded at equal power: 0 is no reverb at all, 0.5 is as much
    /// wet as dry, 1 is the wet signal alone.
    pub mix: f32,
    /// The combs' gain, 0 to [`MAX_FEEDBACK`]: the decay. 0.55 is a short drift (about 0.35 s),
    /// 0.88 a cavern (about 1.7 s); see [`ReverbSettings::decay_seconds`].
    pub feedback: f32,
    /// 0 to 1: how much faster the high frequencies die than the low. 0 rings bright, 0.6 is
    /// rock and timber.
    pub damping: f32,
    /// Seconds between the sound and its reverb, 0 to [`MAX_PRE_DELAY`]: how far away the
    /// walls are.
    pub pre_delay: f32,
}

impl ReverbSettings {
    /// No reverb.
    pub const OFF: Self = Self {
        mix: 0.0,
        feedback: 0.5,
        damping: 0.5,
        pre_delay: 0.0,
    };

    /// Settings from a decay time instead of a feedback: the feedback whose low-frequency tail
    /// falls 60 dB in `seconds`.
    pub fn with_decay(mix: f32, decay_seconds: f32, damping: f32, pre_delay: f32) -> Self {
        let feedback = if decay_seconds <= 0.0 {
            0.0
        } else {
            libm::powf(10.0, -3.0 * mean_comb_seconds() / decay_seconds)
        };
        Self {
            mix,
            feedback,
            damping,
            pre_delay,
        }
        .clamped()
    }

    /// The low-frequency decay time, in seconds: how long the tail takes to fall 60 dB with no
    /// damping. Damping makes the highs die sooner; the lows keep this.
    pub fn decay_seconds(self) -> f32 {
        let feedback = self.clamped().feedback;
        if feedback <= 0.0 {
            return 0.0;
        }
        -3.0 * mean_comb_seconds() / libm::log10f(feedback)
    }

    /// Every parameter in its range, and a number that is not one read as the [`OFF`] value.
    ///
    /// [`OFF`]: ReverbSettings::OFF
    pub fn clamped(self) -> Self {
        let pick = |value: f32, fallback: f32, max: f32| {
            if value.is_finite() {
                value.clamp(0.0, max)
            } else {
                fallback
            }
        };
        Self {
            mix: pick(self.mix, 0.0, 1.0),
            feedback: pick(self.feedback, Self::OFF.feedback, MAX_FEEDBACK),
            damping: pick(self.damping, Self::OFF.damping, 1.0),
            pre_delay: pick(self.pre_delay, 0.0, MAX_PRE_DELAY),
        }
    }

    /// Whether this is no reverb at all.
    pub fn is_off(self) -> bool {
        self.clamped().mix <= 0.0
    }

    /// The settings `t` of the way from `self` to `other`.
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            mix: mix(self.mix, other.mix),
            feedback: mix(self.feedback, other.feedback),
            damping: mix(self.damping, other.damping),
            pre_delay: mix(self.pre_delay, other.pre_delay),
        }
    }

    /// The largest difference between any two of the parameters.
    pub fn distance(self, other: Self) -> f32 {
        (self.mix - other.mix)
            .abs()
            .max((self.feedback - other.feedback).abs())
            .max((self.damping - other.damping).abs())
            .max((self.pre_delay - other.pre_delay).abs())
    }
}

impl Default for ReverbSettings {
    fn default() -> Self {
        Self::OFF
    }
}

/// The spaces a map is made of, with the settings each sounds like.
///
/// The first five are Shaft Nine's, in the order its `ReverbZone { preset }` numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReverbPreset {
    /// A drift or a drive: close rock walls, short and dull.
    Tunnel,
    /// A lift station or a landing: a timbered room.
    Station,
    /// A stope or a hall: a big room of rock.
    Stope,
    /// A small stone room with a high roof.
    Chapel,
    /// A cavern: far walls, a long bright tail.
    Cavern,
}

impl ReverbPreset {
    /// Every preset, in the order of their indices.
    pub const ALL: [ReverbPreset; 5] = [
        ReverbPreset::Tunnel,
        ReverbPreset::Station,
        ReverbPreset::Stope,
        ReverbPreset::Chapel,
        ReverbPreset::Cavern,
    ];

    /// The name a scene file and a report use.
    pub fn name(self) -> &'static str {
        match self {
            ReverbPreset::Tunnel => "tunnel",
            ReverbPreset::Station => "station",
            ReverbPreset::Stope => "stope",
            ReverbPreset::Chapel => "chapel",
            ReverbPreset::Cavern => "cavern",
        }
    }

    /// The preset a name means, or `None`.
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    /// The preset's place in [`ReverbPreset::ALL`].
    pub fn index(self) -> u8 {
        Self::ALL.iter().position(|p| *p == self).unwrap_or(0) as u8
    }

    /// The preset at an index, or `None`.
    pub fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    /// What the preset sounds like. The mix, feedback and damping are Fogbound's design
    /// contract's (§7); the pre-delays follow the size of the space.
    pub fn settings(self) -> ReverbSettings {
        let (mix, feedback, damping, pre_delay) = match self {
            ReverbPreset::Tunnel => (0.25, 0.55, 0.6, 0.008),
            ReverbPreset::Station => (0.2, 0.45, 0.5, 0.012),
            ReverbPreset::Stope => (0.35, 0.75, 0.4, 0.025),
            ReverbPreset::Chapel => (0.4, 0.85, 0.5, 0.02),
            ReverbPreset::Cavern => (0.45, 0.88, 0.3, 0.045),
        };
        ReverbSettings {
            mix,
            feedback,
            damping,
            pre_delay,
        }
    }
}

impl std::fmt::Display for ReverbPreset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[inline]
fn flush(value: f32) -> f32 {
    if value.abs() < FLUSH { 0.0 } else { value }
}

/// A delay line with a low-pass in its feedback.
#[derive(Debug, Clone)]
struct Comb {
    buffer: Vec<f32>,
    index: usize,
    store: f32,
}

impl Comb {
    fn new(length: usize) -> Self {
        Self {
            buffer: vec![0.0; length.max(1)],
            index: 0,
            store: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32, feedback: f32, damping: f32) -> f32 {
        let output = self.buffer[self.index];
        self.store = flush(output * (1.0 - damping) + self.store * damping);
        self.buffer[self.index] = flush(input + self.store * feedback);
        self.index += 1;
        if self.index == self.buffer.len() {
            self.index = 0;
        }
        output
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.store = 0.0;
        self.index = 0;
    }
}

/// Freeverb's all-pass: a diffuser that smears the combs' echoes into a wash.
#[derive(Debug, Clone)]
struct AllPass {
    buffer: Vec<f32>,
    index: usize,
}

impl AllPass {
    fn new(length: usize) -> Self {
        Self {
            buffer: vec![0.0; length.max(1)],
            index: 0,
        }
    }

    #[inline]
    fn process(&mut self, input: f32) -> f32 {
        let delayed = self.buffer[self.index];
        self.buffer[self.index] = flush(input + delayed * ALLPASS_FEEDBACK);
        self.index += 1;
        if self.index == self.buffer.len() {
            self.index = 0;
        }
        delayed - input
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
        self.index = 0;
    }
}

/// A parameter change under way: from where, to where, and how far along, in samples.
#[derive(Debug, Clone, Copy)]
struct Ramp {
    from: ReverbSettings,
    to: ReverbSettings,
    length: u32,
    done: u32,
}

/// The reverb itself: one stereo Freeverb with a pre-delay, eased per sample.
///
/// Feed it stereo frames with [`Reverb::process`]; change it with [`Reverb::set`].
#[derive(Debug, Clone)]
pub struct Reverb {
    sample_rate: u32,
    combs: [[Comb; 2]; COMB_TUNING.len()],
    allpasses: [[AllPass; 2]; ALLPASS_TUNING.len()],
    pre_delay: Vec<f32>,
    pre_index: usize,
    current: ReverbSettings,
    ramp: Option<Ramp>,
    /// The equal-power gains of the current mix, (dry, wet).
    gains: (f32, f32),
    /// Whether the delay lines hold anything. A reverb that is off and settled has them
    /// cleared once, so a tail from before it was turned off never comes back.
    dirty: bool,
}

impl Reverb {
    /// A reverb at a sample rate, off.
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(1) as f32;
        let scale = |length: usize| ((length as f32) * rate / REFERENCE_RATE).round() as usize;
        let pre_length = (MAX_PRE_DELAY * rate).ceil() as usize + 1;
        let mut reverb = Self {
            sample_rate: sample_rate.max(1),
            combs: COMB_TUNING.map(|l| [Comb::new(scale(l)), Comb::new(scale(l + STEREO_SPREAD))]),
            allpasses: ALLPASS_TUNING.map(|l| {
                [
                    AllPass::new(scale(l)),
                    AllPass::new(scale(l + STEREO_SPREAD)),
                ]
            }),
            pre_delay: vec![0.0; pre_length],
            pre_index: 0,
            current: ReverbSettings::OFF,
            ramp: None,
            gains: (1.0, 0.0),
            dirty: false,
        };
        reverb.update_gains();
        reverb
    }

    /// The sample rate it was made for.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The settings it is at now, part way through a change or not.
    pub fn current(&self) -> ReverbSettings {
        self.current
    }

    /// The settings it is heading for.
    pub fn target(&self) -> ReverbSettings {
        self.ramp.map_or(self.current, |ramp| ramp.to)
    }

    /// Whether it is off and will stay off: the frames it is given go through untouched and
    /// cost nothing.
    pub fn is_idle(&self) -> bool {
        self.ramp.is_none() && self.current.mix <= 0.0
    }

    /// Heads for `settings`, linearly over `seconds` (at once for 0 or less).
    ///
    /// A change made part way through another starts from wherever that one had got to.
    pub fn set(&mut self, settings: ReverbSettings, seconds: f32) {
        let settings = settings.clamped();
        let length = if seconds.is_finite() && seconds > 0.0 {
            (seconds * self.sample_rate as f32).round() as u32
        } else {
            0
        };
        if length == 0 {
            self.current = settings;
            self.ramp = None;
        } else {
            self.ramp = Some(Ramp {
                from: self.current,
                to: settings,
                length,
                done: 0,
            });
        }
        self.update_gains();
    }

    fn update_gains(&mut self) {
        let mix = self.current.mix.clamp(0.0, 1.0);
        self.gains = ((1.0 - mix).sqrt(), mix.sqrt());
    }

    /// Empties every delay line: the tail stops dead.
    pub fn clear(&mut self) {
        for pair in &mut self.combs {
            for comb in pair {
                comb.clear();
            }
        }
        for pair in &mut self.allpasses {
            for allpass in pair {
                allpass.clear();
            }
        }
        self.pre_delay.fill(0.0);
        self.pre_index = 0;
        self.dirty = false;
    }

    /// Reverberates stereo frames in place.
    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        if self.is_idle() {
            self.settle();
            return;
        }
        for frame in frames {
            *frame = self.frame(*frame);
        }
    }

    /// Settled at off: nothing to add, and nothing to keep, so the delay lines are emptied
    /// the first time and left alone after.
    fn settle(&mut self) {
        if self.dirty {
            self.clear();
        }
    }

    /// One stereo frame.
    #[inline]
    pub fn frame(&mut self, [left, right]: [f32; 2]) -> [f32; 2] {
        if let Some(mut ramp) = self.ramp {
            ramp.done += 1;
            let t = ramp.done as f32 / ramp.length as f32;
            if ramp.done >= ramp.length {
                self.current = ramp.to;
                self.ramp = None;
            } else {
                self.current = ramp.from.lerp(ramp.to, t);
                self.ramp = Some(ramp);
            }
            self.update_gains();
        } else if self.current.mix <= 0.0 {
            self.settle();
            return [left, right];
        }
        self.dirty = true;
        let settings = self.current;
        let input = (left + right) * INPUT_GAIN;
        // The pre-delay: the input written at the head, read `delay` samples behind it.
        let length = self.pre_delay.len();
        let delay =
            ((settings.pre_delay * self.sample_rate as f32).round() as usize).min(length - 1);
        self.pre_delay[self.pre_index] = input;
        let read = (self.pre_index + length - delay) % length;
        let input = self.pre_delay[read];
        self.pre_index = (self.pre_index + 1) % length;

        let (feedback, damping) = (settings.feedback, settings.damping);
        let (mut wet_left, mut wet_right) = (0.0f32, 0.0f32);
        for [comb_left, comb_right] in &mut self.combs {
            wet_left += comb_left.process(input, feedback, damping);
            wet_right += comb_right.process(input, feedback, damping);
        }
        for [pass_left, pass_right] in &mut self.allpasses {
            wet_left = pass_left.process(wet_left);
            wet_right = pass_right.process(wet_right);
        }
        let (dry, wet) = self.gains;
        [left * dry + wet_left * wet, right * dry + wet_right * wet]
    }

    /// Every sample held in the delay lines, for tests that look for denormals.
    pub fn state(&self) -> impl Iterator<Item = f32> + '_ {
        let combs = self
            .combs
            .iter()
            .flatten()
            .flat_map(|comb| comb.buffer.iter().copied().chain([comb.store]));
        let allpasses = self
            .allpasses
            .iter()
            .flatten()
            .flat_map(|pass| pass.buffer.iter().copied());
        combs.chain(allpasses).chain(self.pre_delay.iter().copied())
    }
}

// ----- kira -----------------------------------------------------------------------------------

/// A change of settings on its way to the audio renderer: the settings and the seconds to ease
/// over.
type ReverbCommand = (ReverbSettings, f32);

/// Builds the reverb effect a bus's track carries. It starts off.
pub(crate) struct ReverbEffectBuilder;

/// Changes a track's reverb from outside the renderer.
pub(crate) struct ReverbControl {
    writer: CommandWriter<ReverbCommand>,
}

impl ReverbControl {
    /// Heads the reverb for `settings` over `seconds`. The latest change before the renderer's
    /// next buffer wins; earlier ones in the same buffer are never heard, which is what a
    /// change that replaces the one before means.
    pub(crate) fn set(&mut self, settings: ReverbSettings, seconds: f32) {
        self.writer.write((settings, seconds));
    }
}

impl EffectBuilder for ReverbEffectBuilder {
    type Handle = ReverbControl;

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        let (writer, reader) = command_writer_and_reader();
        (
            Box::new(ReverbEffect {
                reverb: None,
                reader,
            }),
            ReverbControl { writer },
        )
    }
}

struct ReverbEffect {
    /// Made in `init`, when the renderer's sample rate is known.
    reverb: Option<Reverb>,
    reader: CommandReader<ReverbCommand>,
}

impl Effect for ReverbEffect {
    fn init(&mut self, sample_rate: u32, _internal_buffer_size: usize) {
        self.reverb = Some(Reverb::new(sample_rate));
    }

    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        // The delay lines are sized for the rate, so they are made again, heading for where
        // the old ones were.
        let target = self.reverb.as_ref().map(Reverb::target);
        let mut reverb = Reverb::new(sample_rate);
        if let Some(target) = target {
            reverb.set(target, 0.0);
        }
        self.reverb = Some(reverb);
    }

    fn on_start_processing(&mut self) {
        if let (Some((settings, seconds)), Some(reverb)) = (self.reader.read(), &mut self.reverb) {
            reverb.set(settings, seconds);
        }
    }

    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        let Some(reverb) = &mut self.reverb else {
            return;
        };
        if reverb.is_idle() {
            reverb.settle();
            return;
        }
        for frame in input {
            let [left, right] = reverb.frame([frame.left, frame.right]);
            frame.left = left;
            frame.right = right;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn impulse_response(settings: ReverbSettings, seconds: f32) -> Vec<[f32; 2]> {
        let mut reverb = Reverb::new(RATE);
        reverb.set(settings, 0.0);
        let mut frames = vec![[0.0f32; 2]; (seconds * RATE as f32) as usize];
        frames[0] = [1.0, 1.0];
        reverb.process(&mut frames);
        frames
    }

    /// The decay time of a response, by the T30 method: the Schroeder backward integral of its
    /// energy, the slope of its fall from -5 to -35 dB, extended to 60 dB.
    fn measured_rt60(frames: &[[f32; 2]]) -> f32 {
        let energy: Vec<f64> = frames
            .iter()
            .map(|[l, r]| f64::from(*l).powi(2) + f64::from(*r).powi(2))
            .collect();
        let mut remaining = vec![0.0f64; energy.len()];
        let mut sum = 0.0;
        for i in (0..energy.len()).rev() {
            sum += energy[i];
            remaining[i] = sum;
        }
        let total = remaining[0];
        let db = |i: usize| 10.0 * (remaining[i] / total).log10();
        let first = (0..remaining.len()).find(|&i| db(i) <= -5.0).unwrap();
        let last = (0..remaining.len()).find(|&i| db(i) <= -35.0).unwrap();
        let seconds = (last - first) as f64 / f64::from(RATE);
        (seconds * 2.0) as f32
    }

    #[test]
    fn the_impulse_response_decays_in_the_time_the_feedback_says() {
        for feedback in [0.55f32, 0.75, 0.88] {
            let settings = ReverbSettings {
                mix: 1.0,
                feedback,
                damping: 0.0,
                pre_delay: 0.0,
            };
            let predicted = settings.decay_seconds();
            let measured = measured_rt60(&impulse_response(settings, predicted * 3.0 + 0.5));
            let error = (measured - predicted).abs() / predicted;
            assert!(
                error < 0.2,
                "feedback {feedback}: predicted {predicted:.3} s, measured {measured:.3} s"
            );
        }
    }

    #[test]
    fn damping_shortens_the_tail_and_decay_round_trips() {
        let bright = ReverbSettings {
            mix: 1.0,
            feedback: 0.8,
            damping: 0.0,
            pre_delay: 0.0,
        };
        let dull = ReverbSettings {
            damping: 0.7,
            ..bright
        };
        let bright_rt = measured_rt60(&impulse_response(bright, 4.0));
        let dull_rt = measured_rt60(&impulse_response(dull, 4.0));
        assert!(dull_rt < bright_rt, "{dull_rt} against {bright_rt}");

        let from_decay = ReverbSettings::with_decay(0.3, 1.2, 0.5, 0.01);
        assert!((from_decay.decay_seconds() - 1.2).abs() < 1e-3);
        assert_eq!(ReverbSettings::with_decay(0.3, 0.0, 0.5, 0.0).feedback, 0.0);
    }

    #[test]
    fn full_scale_noise_at_the_most_feedback_stays_bounded() {
        let mut reverb = Reverb::new(RATE);
        reverb.set(
            ReverbSettings {
                mix: 1.0,
                feedback: 5.0, // clamped to MAX_FEEDBACK
                damping: 0.0,
                pre_delay: 0.0,
            },
            0.0,
        );
        assert_eq!(reverb.current().feedback, MAX_FEEDBACK);
        let mut seed = 0x1234_5678u32;
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        let mut peak = 0.0f32;
        for _ in 0..60 {
            let mut block: Vec<[f32; 2]> = (0..RATE).map(|_| [noise(), noise()]).collect();
            reverb.process(&mut block);
            for [l, r] in block {
                assert!(l.is_finite() && r.is_finite());
                peak = peak.max(l.abs()).max(r.abs());
            }
        }
        // Noise at full scale through the loudest the combs can ring: loud, and bounded.
        assert!(peak < 8.0, "peak {peak}");
    }

    #[test]
    fn a_tail_ends_in_zeros_not_denormals() {
        let mut reverb = Reverb::new(RATE);
        reverb.set(ReverbPreset::Cavern.settings(), 0.0);
        let mut frames = vec![[0.0f32; 2]; RATE as usize * 40];
        frames[0] = [1.0, -1.0];
        reverb.process(&mut frames);
        for [l, r] in &frames {
            assert!(!l.is_subnormal() && !r.is_subnormal());
        }
        assert!(reverb.state().all(|v| !v.is_subnormal()));
        assert!(
            reverb.state().all(|v| v == 0.0),
            "forty seconds of silence after a cavern leaves nothing ringing"
        );
        assert_eq!(frames.last(), Some(&[0.0, 0.0]));
    }

    #[test]
    fn the_same_input_gives_the_same_bytes_in_blocks_of_any_size() {
        let input: Vec<[f32; 2]> = (0..RATE as usize)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                [
                    (t * 440.0 * std::f32::consts::TAU).sin() * 0.5,
                    (t * 3.0).sin() * 0.25,
                ]
            })
            .collect();
        let run = |block: usize| {
            let mut reverb = Reverb::new(RATE);
            reverb.set(ReverbPreset::Stope.settings(), 0.25);
            let mut output = input.clone();
            for chunk in output.chunks_mut(block) {
                reverb.process(chunk);
            }
            output
                .iter()
                .flat_map(|[l, r]| [l.to_bits(), r.to_bits()])
                .collect::<Vec<u32>>()
        };
        let whole = run(input.len());
        assert_eq!(run(1), whole);
        assert_eq!(run(64), whole);
        assert_eq!(run(441), whole);
        assert_eq!(run(input.len()), whole, "and on a second run");
    }

    #[test]
    fn off_passes_the_dry_signal_through_untouched() {
        let mut reverb = Reverb::new(RATE);
        let input: Vec<[f32; 2]> = (0..1000).map(|i| [i as f32 * 0.001, -0.3]).collect();
        let mut output = input.clone();
        reverb.process(&mut output);
        assert!(reverb.is_idle());
        assert_eq!(output, input);
    }

    #[test]
    fn a_change_eases_per_sample_and_a_tail_turned_off_never_returns() {
        let mut reverb = Reverb::new(RATE);
        reverb.set(ReverbPreset::Chapel.settings(), 0.5);
        let mut frames = vec![[0.0f32; 2]; RATE as usize / 4];
        frames[0] = [1.0, 1.0];
        reverb.process(&mut frames);
        let halfway = ReverbSettings::OFF.lerp(ReverbPreset::Chapel.settings(), 0.5);
        assert!(
            reverb.current().distance(halfway) < 1e-4,
            "{:?}",
            reverb.current()
        );
        assert_eq!(reverb.target(), ReverbPreset::Chapel.settings());

        // Off at once, while the chapel is still ringing: then back on over silence, and what
        // comes out is silence, not the old tail.
        reverb.set(ReverbSettings::OFF, 0.0);
        reverb.process(&mut [[0.0; 2]; 16]);
        assert!(reverb.is_idle());
        reverb.set(ReverbPreset::Chapel.settings(), 0.0);
        let mut silence = vec![[0.0f32; 2]; 4800];
        reverb.process(&mut silence);
        assert!(silence.iter().all(|f| *f == [0.0, 0.0]));
    }

    #[test]
    fn presets_round_trip_and_keep_the_contract_s_numbers() {
        for preset in ReverbPreset::ALL {
            assert_eq!(ReverbPreset::parse(preset.name()), Some(preset));
            assert_eq!(ReverbPreset::from_index(preset.index()), Some(preset));
            assert_eq!(preset.settings(), preset.settings().clamped());
        }
        let tunnel = ReverbPreset::Tunnel.settings();
        assert_eq!(
            (tunnel.mix, tunnel.feedback, tunnel.damping),
            (0.25, 0.55, 0.6)
        );
        let cavern = ReverbPreset::Cavern.settings();
        assert_eq!(
            (cavern.mix, cavern.feedback, cavern.damping),
            (0.45, 0.88, 0.3)
        );
        assert!(cavern.decay_seconds() > 1.5 && tunnel.decay_seconds() < 0.5);
    }

    #[test]
    fn nonsense_settings_read_as_off() {
        let nonsense = ReverbSettings {
            mix: f32::NAN,
            feedback: f32::INFINITY,
            damping: -3.0,
            pre_delay: 9.0,
        }
        .clamped();
        assert_eq!(nonsense.mix, 0.0);
        assert_eq!(nonsense.feedback, ReverbSettings::OFF.feedback);
        assert_eq!(nonsense.damping, 0.0);
        assert_eq!(nonsense.pre_delay, MAX_PRE_DELAY);
    }

    #[test]
    fn the_pre_delay_holds_the_reverb_back() {
        let early = impulse_response(
            ReverbSettings {
                pre_delay: 0.0,
                ..ReverbPreset::Stope.settings()
            },
            0.2,
        );
        let late = impulse_response(
            ReverbSettings {
                pre_delay: 0.05,
                ..ReverbPreset::Stope.settings()
            },
            0.2,
        );
        let onset = |frames: &[[f32; 2]]| {
            // The first wet sample after the dry impulse at frame 0.
            frames[1..]
                .iter()
                .position(|[l, r]| *l != 0.0 || *r != 0.0)
                .unwrap()
                + 1
        };
        assert_eq!(onset(&late) - onset(&early), 2400);
    }

    /// The reverb's cost per second of stereo audio at 48 kHz, for docs/perf.md. Run with
    /// `cargo test -p ackee_audio --release -- --ignored --nocapture reverb_cost`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn reverb_cost() {
        let seconds = 60usize;
        let mut input: Vec<[f32; 2]> = (0..RATE as usize * seconds)
            .map(|i| [((i * 7919) % 2000) as f32 / 1000.0 - 1.0, 0.1])
            .collect();
        let mut reverb = Reverb::new(RATE);
        reverb.set(ReverbPreset::Cavern.settings(), 0.0);
        let start = std::time::Instant::now();
        for block in input.chunks_mut(512) {
            reverb.process(block);
        }
        let on = start.elapsed().as_secs_f64() / seconds as f64;
        let mut idle = Reverb::new(RATE);
        let start = std::time::Instant::now();
        for block in input.chunks_mut(512) {
            idle.process(block);
        }
        let off = start.elapsed().as_secs_f64() / seconds as f64;
        println!(
            "reverb: {:.1} us per second of stereo 48 kHz audio on, {:.3} us off ({:.3} % of a core on)",
            on * 1e6,
            off * 1e6,
            on * 100.0
        );
        std::hint::black_box(&input);
    }
}

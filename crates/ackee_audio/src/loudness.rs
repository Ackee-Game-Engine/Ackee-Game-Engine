//! Loudness as EBU R128 measures it (Phase 83b): ITU-R BS.1770-4's K-weighted, gated mean.
//!
//! The cook measures every sound it encodes and stores what it found, so a mix can be balanced
//! by numbers and a project can bring its sounds to one loudness at cook time.
//!
//! - **K-weighting**: a high shelf (the head's effect, +4 dB above about 1.7 kHz) and a
//!   high-pass at about 38 Hz (the RLB curve), both worked out for the file's own rate with the
//!   bilinear formulas libebur128 uses, so 44.1 kHz and 48 kHz files are measured alike.
//! - **Blocks**: 400 ms long, every 100 ms (75% overlap). A block's loudness is
//!   `-0.691 + 10 log10(Σ G_i z_i)`, `z_i` the channel's mean square and `G_i` its weight
//!   (1 for left, right and centre, 1.41 for the surrounds).
//! - **Gating**: blocks under -70 LUFS are dropped (the absolute gate); of the rest, those more
//!   than 10 LU under their own mean (the relative gate); the integrated loudness is the
//!   mean of what is left.
//!
//! All the arithmetic is `f64` with `libm`'s maths, so a measurement is the same number on
//! every machine. Tested against EBU Tech 3341's first four cases (a 1 kHz sine at -23 and -33
//! dBFS, and the two gating cases), which must read within 0.1 LU.

/// What [`measure`] found in a sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loudness {
    /// The integrated (programme) loudness in LUFS; `None` when every block is under the
    /// absolute gate (silence, or a sound shorter than one 400 ms block).
    pub integrated: Option<f64>,
    /// The loudest 400 ms block (the maximum momentary loudness) in LUFS.
    pub momentary_max: Option<f64>,
    /// The largest sample, in dBFS (not the true peak: no oversampling).
    pub sample_peak_db: f64,
}

impl Loudness {
    /// The gain in decibels that brings the sound to `target` LUFS, kept from pushing its
    /// sample peak over `ceiling_db` dBFS. `None` for a sound with no integrated loudness.
    pub fn gain_to(&self, target: f64, ceiling_db: f64) -> Option<f64> {
        let integrated = self.integrated?;
        Some((target - integrated).min(ceiling_db - self.sample_peak_db))
    }
}

/// One biquad, direct form I, in `f64`.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self {
            b,
            a,
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// The two stages of BS.1770's K-weighting at `rate` Hz.
fn k_weighting(rate: u32) -> [Biquad; 2] {
    let rate = f64::from(rate.max(1));
    let pi = std::f64::consts::PI;
    // Stage 1: the high shelf.
    let f0 = 1_681.974_450_955_533;
    let g = 3.999_843_853_973_347;
    let q = 0.707_175_236_955_419_6;
    let k = libm::tan(pi * f0 / rate);
    let vh = libm::pow(10.0, g / 20.0);
    let vb = libm::pow(vh, 0.499_666_774_154_541_6);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad::new(
        [
            (vh + vb * k / q + k * k) / a0,
            2.0 * (k * k - vh) / a0,
            (vh - vb * k / q + k * k) / a0,
        ],
        [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
    );
    // Stage 2: the RLB high-pass.
    let f0 = 38.135_470_876_024_44;
    let q = 0.500_327_037_323_877_3;
    let k = libm::tan(pi * f0 / rate);
    let a0 = 1.0 + k / q + k * k;
    let high_pass = Biquad::new(
        [1.0, -2.0, 1.0],
        [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
    );
    [shelf, high_pass]
}

/// A channel's weight in the sum: the surrounds (the fourth and fifth of five, or of 5.1
/// without its LFE counted) are 1.41, the rest 1. The LFE of 5.1 (the fourth of six) is left
/// out.
fn channel_weight(channel: usize, channels: usize) -> f64 {
    match (channels, channel) {
        (5, 3 | 4) | (6, 4 | 5) => 1.41,
        (6, 3) => 0.0,
        _ => 1.0,
    }
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * libm::log10(power)
}

/// Measures interleaved samples of `channels` channels at `rate` Hz.
pub fn measure(interleaved: &[f32], channels: usize, rate: u32) -> Loudness {
    let channels = channels.max(1);
    let frames = interleaved.len() / channels;
    let peak = interleaved
        .iter()
        .fold(0.0f64, |peak, &s| peak.max(f64::from(s).abs()));
    let sample_peak_db = if peak > 0.0 {
        20.0 * libm::log10(peak)
    } else {
        f64::NEG_INFINITY
    };
    // The K-weighted square of every sample, summed per 100 ms step per channel.
    let step = (f64::from(rate) * 0.1).round() as usize;
    if step == 0 || frames < step * 4 {
        return Loudness {
            integrated: None,
            momentary_max: None,
            sample_peak_db,
        };
    }
    let steps = frames / step;
    let mut sums = vec![0.0f64; steps * channels];
    for channel in 0..channels {
        let [mut shelf, mut high_pass] = k_weighting(rate);
        for frame in 0..steps * step {
            let x = f64::from(interleaved[frame * channels + channel]);
            let y = high_pass.run(shelf.run(x));
            sums[(frame / step) * channels + channel] += y * y;
        }
    }
    // A block is four steps; its power is the weighted sum of its channels' mean squares.
    let block_frames = (step * 4) as f64;
    let blocks: Vec<f64> = (0..=steps - 4)
        .map(|first| {
            (0..channels)
                .map(|channel| {
                    let sum: f64 = (first..first + 4)
                        .map(|s| sums[s * channels + channel])
                        .sum();
                    channel_weight(channel, channels) * sum / block_frames
                })
                .sum()
        })
        .collect();
    let momentary_max = blocks
        .iter()
        .copied()
        .filter(|&power| power > 0.0)
        .map(lufs)
        .fold(None, |max: Option<f64>, l| {
            Some(max.map_or(l, |m| m.max(l)))
        });
    let absolute: Vec<f64> = blocks
        .iter()
        .copied()
        .filter(|&power| power > 0.0 && lufs(power) > -70.0)
        .collect();
    let integrated = if absolute.is_empty() {
        None
    } else {
        let mean = absolute.iter().sum::<f64>() / absolute.len() as f64;
        let relative = lufs(mean) - 10.0;
        let gated: Vec<f64> = absolute
            .iter()
            .copied()
            .filter(|&power| lufs(power) > relative)
            .collect();
        (!gated.is_empty()).then(|| lufs(gated.iter().sum::<f64>() / gated.len() as f64))
    };
    Loudness {
        integrated,
        momentary_max,
        sample_peak_db,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stereo 1 kHz sine at `dbfs` (its peak) for `seconds`, both channels.
    fn sine(rate: u32, dbfs: f64, seconds: f64) -> Vec<f32> {
        let amplitude = libm::pow(10.0, dbfs / 20.0);
        let frames = (f64::from(rate) * seconds).round() as usize;
        (0..frames)
            .flat_map(|i| {
                let s = amplitude
                    * libm::sin(2.0 * std::f64::consts::PI * 1_000.0 * i as f64 / f64::from(rate));
                [s as f32, s as f32]
            })
            .collect()
    }

    fn integrated(samples: &[f32], rate: u32) -> f64 {
        measure(samples, 2, rate).integrated.expect("loud enough")
    }

    /// EBU Tech 3341, cases 1 and 2: a stereo 1 kHz sine at -23 and -33 dBFS reads -23.0 and
    /// -33.0 LUFS, within 0.1 LU. (Tech 3341's tolerance is ±0.1 LU.)
    #[test]
    fn a_1khz_sine_reads_what_tech_3341_says() {
        for rate in [48_000, 44_100] {
            let at_23 = integrated(&sine(rate, -23.0, 20.0), rate);
            assert!((at_23 + 23.0).abs() < 0.1, "{rate}: {at_23}");
            let at_33 = integrated(&sine(rate, -33.0, 20.0), rate);
            assert!((at_33 + 33.0).abs() < 0.1, "{rate}: {at_33}");
        }
    }

    /// Cases 3 and 4: quieter passages before and after are gated out (relatively and
    /// absolutely), so the programme still reads -23.0.
    #[test]
    fn the_gates_leave_out_the_quiet_passages() {
        let rate = 48_000;
        let mut case3 = sine(rate, -36.0, 10.0);
        case3.extend(sine(rate, -23.0, 60.0));
        case3.extend(sine(rate, -36.0, 10.0));
        let l3 = integrated(&case3, rate);
        assert!((l3 + 23.0).abs() < 0.1, "{l3}");

        let mut case4 = sine(rate, -72.0, 10.0);
        case4.extend(sine(rate, -36.0, 10.0));
        case4.extend(sine(rate, -23.0, 60.0));
        case4.extend(sine(rate, -36.0, 10.0));
        case4.extend(sine(rate, -72.0, 10.0));
        let l4 = integrated(&case4, rate);
        assert!((l4 + 23.0).abs() < 0.1, "{l4}");
    }

    #[test]
    fn silence_and_short_sounds_have_no_integrated_loudness() {
        assert_eq!(measure(&vec![0.0; 96_000], 2, 48_000).integrated, None);
        let short = sine(48_000, -10.0, 0.2);
        assert_eq!(measure(&short, 2, 48_000).integrated, None);
        assert!((measure(&short, 2, 48_000).sample_peak_db + 10.0).abs() < 0.01);
    }

    #[test]
    fn the_gain_to_a_target_stops_at_the_ceiling() {
        let loud = measure(&sine(48_000, -23.0, 5.0), 2, 48_000);
        let gain = loud.gain_to(-16.0, -1.0).unwrap();
        assert!((gain - 7.0).abs() < 0.1, "{gain}");
        // -23 dBFS peak, a ceiling of -20: only 3 dB.
        let held = loud.gain_to(-16.0, -20.0).unwrap();
        assert!((held - 3.0).abs() < 1e-4, "{held}");
    }

    #[test]
    fn a_measurement_is_the_same_number_every_time() {
        let samples = sine(44_100, -18.0, 3.0);
        let a = measure(&samples, 2, 44_100);
        let b = measure(&samples, 2, 44_100);
        assert_eq!(
            a.integrated.unwrap().to_bits(),
            b.integrated.unwrap().to_bits()
        );
    }
}
